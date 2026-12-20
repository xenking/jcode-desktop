use super::*;
use crate::harness::BoundedHistoryPage;

#[derive(Clone, Debug, Default, PartialEq)]
enum Transition {
    #[default]
    Ready,
    Loading(Option<String>),
    Failed(&'static str),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct HistoryView {
    clean: bool,
    persisted: usize,
    boundary: Option<String>,
    #[serde(skip)]
    transition: Transition,
    #[serde(skip)]
    resume_turn: Option<usize>,
    #[serde(skip)]
    deferred_bookmarks: Vec<usize>,
}

impl HistoryView {
    pub(super) fn new(clean: bool, messages: &[jcode_sdk::HistoryMessage]) -> Self {
        Self {
            clean,
            persisted: 0,
            boundary: messages.iter().rev().find_map(|m| m.id.clone()),
            transition: Transition::Ready,
            resume_turn: None,
            deferred_bookmarks: Vec::new(),
        }
    }

    fn start(&mut self, clean: bool, has_cursor: bool, live: bool) -> bool {
        if self.clean == clean {
            self.transition = Transition::Ready;
            return false;
        }
        if self.transition != Transition::Ready
            || (!self.clean && !has_cursor)
            || (live && self.persisted == 0 && self.boundary.is_none() && !has_cursor)
        {
            return false;
        }
        self.transition = Transition::Loading(None);
        true
    }

    fn notice(&self) -> Option<&'static str> {
        match self.transition {
            Transition::Ready => None,
            Transition::Failed(reason) => Some(reason),
            Transition::Loading(_) if self.clean => Some("Loading full transcript…"),
            Transition::Loading(_) => Some("Loading conversation…"),
        }
    }

    fn finish(
        &mut self,
        result: Result<BoundedHistoryPage, String>,
        wanted: bool,
        item_count: usize,
    ) -> Option<(BoundedHistoryPage, usize, Vec<usize>)> {
        let Transition::Loading(previous) = std::mem::take(&mut self.transition) else {
            return None;
        };
        if !wanted {
            return None;
        }
        let Ok(mut page) = result else {
            self.transition =
                Transition::Failed("Could not load transcript. Switch views to retry.");
            return None;
        };
        let persisted = self.persisted.min(item_count);
        if persisted < item_count && !self.keep_persisted(&mut page) {
            self.transition =
                if self.boundary.is_some() && page.before.is_some() && page.before != previous {
                    Transition::Loading(page.before)
                } else {
                    Transition::Failed("Transcript changed. Switch views to retry.")
                };
            return None;
        }
        Some((page, persisted, self.take_bookmarks()))
    }

    fn remember_position(&mut self, bookmarks: Vec<usize>, turn: Option<usize>) {
        self.deferred_bookmarks = bookmarks;
        self.resume_turn = turn;
    }

    fn restore_deferred(&mut self, bookmarks: Vec<usize>) {
        self.deferred_bookmarks = bookmarks;
    }

    fn loading(&self) -> bool {
        matches!(self.transition, Transition::Loading(_))
    }

    fn continuation(&self) -> Option<String> {
        match &self.transition {
            Transition::Loading(before) => before.clone(),
            _ => None,
        }
    }

    fn take_bookmarks(&mut self) -> Vec<usize> {
        std::mem::take(&mut self.deferred_bookmarks)
    }

    fn resume(&mut self) -> Option<usize> {
        self.resume_turn.take()
    }

    fn reconnect(&mut self) {
        self.transition = Transition::Ready;
    }

    fn loaded(&mut self, count: usize) {
        self.persisted = count;
    }

    fn prepend(&mut self, count: usize) {
        self.persisted += count;
    }

    fn keep_persisted(&self, page: &mut BoundedHistoryPage) -> bool {
        let Some(end) = self
            .boundary
            .as_ref()
            .and_then(|id| page.messages.iter().position(|m| m.id.as_ref() == Some(id)))
        else {
            return false;
        };
        page.messages.truncate(end + 1);
        let prompts = page.messages.iter().filter(|m| m.role == "user").count();
        page.images.retain(|image| match &image.anchor {
            Some(jcode_sdk::RenderedImageAnchor::UserPrompt { ordinal }) => *ordinal < prompts,
            Some(jcode_sdk::RenderedImageAnchor::ToolCall { id }) => page
                .messages
                .iter()
                .any(|m| m.tool.as_ref().is_some_and(|tool| tool.id == *id)),
            None => image
                .history_message_index
                .is_some_and(|index| index <= end + 1),
        });
        true
    }
}

impl HistoryPaging {
    pub(super) fn clean(&self) -> bool {
        self.view.as_ref().is_some_and(|view| view.clean)
    }

    pub(super) fn reconnected(&mut self, clean: Option<bool>) {
        if let Some(view) = self.view.as_mut() {
            view.reconnect();
            if clean.is_none() {
                if view.clean {
                    self.cursor = None;
                }
                self.view = None;
            }
        }
    }

    pub(in crate::panel) fn record_loaded(&mut self, items: &[Item]) {
        if let Some(view) = &mut self.view {
            view.loaded(items.len());
        } else if !self.bounded {
            self.set_anchor(items);
        }
    }

    pub(super) fn prepending(&mut self, count: usize) {
        if let Some(view) = &mut self.view {
            view.prepend(count);
        }
    }
}

impl Panel {
    pub(in crate::panel) fn resume_history_view(&mut self, cx: &mut Context<Self>) {
        if let Some(ordinal) = self
            .history_paging
            .as_mut()
            .and_then(|paging| paging.view.as_mut())
            .and_then(HistoryView::resume)
        {
            self.jump_to_rail_turn(ordinal, cx);
        }
    }

    pub(in crate::panel) fn history_view_loading(&self) -> Option<&'static str> {
        let paging = self.history_paging.as_ref()?;
        if let Some(notice) = paging.view.as_ref().and_then(HistoryView::notice) {
            Some(notice)
        } else if paging.in_flight && self.items.is_empty() {
            Some("Loading earlier messages…")
        } else {
            None
        }
    }

    pub(in crate::panel) fn sync_history_view(&mut self) {
        let clean = self.clean_chat_enabled();
        let Some(paging) = self.history_paging.as_mut() else {
            return;
        };
        let Some(view) = paging.view.as_mut() else {
            return;
        };
        if paging.in_flight
            || self.rewind_selection.is_some()
            || !view.start(clean, paging.cursor.is_some(), !self.items.is_empty())
        {
            return;
        }
        paging.in_flight = true;
        self.bridge.send(Command::GetHistoryPage {
            session_id: self.session_id.clone(),
            before: None,
            clean_chat: clean,
        });
    }

    pub(crate) fn receive_history_page(
        &mut self,
        result: Result<BoundedHistoryPage, String>,
        clean: bool,
        cx: &mut Context<Self>,
    ) {
        let current_clean = self.clean_chat_enabled();
        let Some(paging) = self.history_paging.as_mut() else {
            return;
        };
        if !paging.in_flight {
            return;
        }
        if paging.clean() == clean {
            self.load_bounded_history_page(result, cx);
            self.sync_history_view();
            return;
        }
        let Some(view) = paging.view.as_mut().filter(|view| view.loading()) else {
            return;
        };
        paging.in_flight = false;
        let Some((page, persisted, mut bookmarks)) =
            view.finish(result, current_clean == clean, self.items.len())
        else {
            if let Some(before) = view.continuation() {
                paging.in_flight = true;
                self.bridge.send(Command::GetHistoryPage {
                    session_id: self.session_id.clone(),
                    before: Some(before),
                    clean_chat: clean,
                });
            }
            cx.notify();
            return;
        };
        let rows = self.transcript_render_rows();
        let rail = self.rail_index(&rows);
        bookmarks.extend(
            rail.loaded()
                .iter()
                .enumerate()
                .filter_map(|(ordinal, turn)| {
                    self.rail_bookmarks
                        .contains(turn.item())
                        .then_some(rail.unloaded() + ordinal)
                }),
        );
        let active = (!self.stick_to_bottom)
            .then(|| rail.active(self.transcript_list.logical_scroll_top().item_ix, false))
            .flatten();
        self.rail_bookmarks.clear();
        self.items.drain(..persisted);
        self.shift_user_times(0, persisted);
        for index in &mut self.pending_users {
            *index = index.saturating_sub(persisted);
        }
        self.accepted_users = std::mem::take(&mut self.accepted_users)
            .into_iter()
            .filter_map(|(index, time)| Some((index.checked_sub(persisted)?, time)))
            .collect();
        self.history_loaded = false;
        self.history_paging = None;
        self.transcript_derived = None;
        self.clear_pinned_prompt();
        self.load_history_view(page, Some(clean), cx);
        if let Some(view) = self
            .history_paging
            .as_mut()
            .and_then(|paging| paging.view.as_mut())
        {
            view.remember_position(bookmarks, active);
        }
        self.restore_history_bookmarks();
        cx.notify();
    }

    pub(super) fn restore_history_bookmarks(&mut self) {
        let Some(mut deferred) = self
            .history_paging
            .as_mut()
            .and_then(|paging| paging.view.as_mut())
            .map(HistoryView::take_bookmarks)
            .filter(|bookmarks| !bookmarks.is_empty())
        else {
            return;
        };
        let rail = self.rail_index(&self.transcript_render_rows());
        deferred.retain(|ordinal| {
            if let Some(turn) = rail.turn(*ordinal) {
                if !self.rail_bookmarks.contains(turn.item()) {
                    self.rail_bookmarks.toggle(turn.item());
                }
                false
            } else {
                *ordinal < rail.unloaded()
            }
        });
        if let Some(view) = self
            .history_paging
            .as_mut()
            .and_then(|paging| paging.view.as_mut())
        {
            view.restore_deferred(deferred);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn page(
        messages: serde_json::Value,
        before: Option<&str>,
        offset: usize,
    ) -> BoundedHistoryPage {
        BoundedHistoryPage {
            messages: serde_json::from_value(messages).unwrap(),
            images: vec![],
            before: before.map(str::to_owned),
            prompt_offset: Some(offset),
        }
    }

    #[gpui::test]
    fn clean_tail_with_no_visible_rows_continues_without_another_gesture(
        cx: &mut gpui::TestAppContext,
    ) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let panel = cx.new(|cx| Panel::new("hidden-tail".into(), None, None, bridge, cx));
        panel.update(cx, |panel, cx| {
            panel.set_clean_chat(Some(true), cx);
            let gap = |cursor: &str| {
                let tool = json!({"name":"read","id":cursor,"input":{}});
                page(
                    json!([{"role":"tool","content":"large","tool":tool}]),
                    Some(cursor),
                    48,
                )
            };
            panel.load_bounded_history(gap("first"), cx);
            assert_eq!(panel.rail_index(&panel.transcript_render_rows()).len(), 48);
            panel.receive_history_page(Ok(gap("second")), false, cx);
            let earlier = page(json!([{"role":"user","content":"earlier"}]), None, 0);
            panel.receive_history_page(Ok(earlier), false, cx);
            assert_eq!(panel.transcript_render_rows().len(), 1);
            assert!(!panel.history_paging.as_ref().unwrap().in_flight);
        });
        let cursors: Vec<_> = commands
            .try_iter()
            .filter_map(|cmd| match cmd {
                Command::GetHistoryPage { before, .. } => before,
                _ => None,
            })
            .collect();
        assert_eq!(cursors, ["first", "second"]);
    }

    #[gpui::test]
    fn clean_to_full_only_fetches_once_and_keeps_live_suffix(cx: &mut gpui::TestAppContext) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let panel = cx.new(|cx| Panel::new("hydrate-view".into(), None, None, bridge, cx));
        panel.update(cx, |panel, cx| {
            panel.set_clean_chat(Some(true), cx);
            let prompt = json!({"id":"u","role":"user","content":"prompt"});
            let reply = json!({"id":"a","role":"assistant","content":"answer"});
            panel.load_history_view(page(json!([prompt, reply]), None, 0), Some(true), cx);
            assert!(panel.rail_bookmarks.toggle(0));
            panel.set_clean_chat(Some(false), cx);
            panel.sync_history_view();
            assert_eq!(
                panel.history_view_loading(),
                Some("Loading full transcript…")
            );
            panel.items.push(Item::User("new".into()));
            let tool = json!({"name":"read","id":"t","input":{}});
            let result = json!({"role":"tool","content":"result","tool":tool});
            let live = json!({"role":"user","content":"new"});
            let full = page(json!([prompt, result, reply, live]), None, 0);
            panel.receive_history_page(Ok(full), false, cx);
            assert!(panel.history_view_loading().is_none());
            assert!(panel.rail_bookmarks.contains(0));
            assert_eq!(panel.items.len(), 4);
            assert!(matches!(&panel.items[1],Item::Tool {name,..} if name=="read"));
            assert!(matches!(&panel.items[3],Item::User(text) if text=="new"));
            panel.set_clean_chat(Some(true), cx);
            assert_eq!(panel.transcript_render_rows().len(), 3);
        });
        assert_eq!(
            commands
                .try_iter()
                .filter(|cmd| matches!(
                    cmd,
                    Command::GetHistoryPage {
                        before: None,
                        clean_chat: false,
                        ..
                    }
                ))
                .count(),
            1
        );
    }

    #[test]
    fn switching_finds_the_anchor_before_a_long_live_turn_and_stops_on_stalled_cursors() {
        let anchor = json!({"id":"a","role":"assistant","content":"ok"});
        let live = json!({"id":"b","role":"user","content":"new"});
        let chat = page(json!([anchor]), None, 0);
        let mut view = HistoryView::new(true, &chat.messages);
        view.loaded(1);
        assert!(view.start(false, false, true));
        let latest = || Ok(page(json!([live]), Some("earlier"), 1));
        assert!(view.finish(latest(), true, 2).is_none());
        assert_eq!(view.continuation().as_deref(), Some("earlier"));
        assert!(view.finish(latest(), true, 2).is_none());
        assert!(view.continuation().is_none());
        assert!(!view.start(false, false, true));
        assert!(!view.start(true, false, true));
        assert!(view.start(false, false, true));
        assert!(view.finish(latest(), true, 2).is_none());
        let (loaded, n, _) = view.finish(Ok(chat), true, 2).unwrap();
        assert_eq!(n, 1);
        assert_eq!(loaded.messages[0].id.as_deref(), Some("a"));
        assert!(view.notice().is_none());
        assert!(!HistoryView::new(true, &[]).start(false, false, true));
    }

    #[gpui::test]
    fn clean_chat_skips_only_tool_attachments(cx: &mut gpui::TestAppContext) {
        let panel = cx.new(|cx| {
            Panel::new(
                "media".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            )
        });
        panel.update(cx, |panel, cx| {
            let mut image =
                TranscriptImage::new("image/png".into(), "jcode-lazy:img_user".into(), None);
            image.source = jcode_sdk::RenderedImageSource::UserInput;
            image.anchor = Some(jcode_sdk::RenderedImageAnchor::UserPrompt { ordinal: 0 });
            let mut tool = image.clone();
            tool.source = jcode_sdk::RenderedImageSource::ToolResult {
                tool_name: "read".into(),
            };
            tool.anchor = Some(jcode_sdk::RenderedImageAnchor::ToolCall {
                id: "read-result".into(),
            });
            *panel.items = vec![
                Item::User("prompt".into()),
                Item::Image(image),
                Item::Image(tool),
            ];
            panel.set_clean_chat(Some(true), cx);
            let indices = |panel: &Panel| {
                panel
                    .transcript_render_rows()
                    .into_iter()
                    .map(|row| row.index)
                    .collect::<Vec<_>>()
            };
            assert_eq!(indices(panel), [0, 1]);
            panel.set_clean_chat(Some(false), cx);
            assert_eq!(indices(panel), [0, 1, 2]);
        });
    }
}
