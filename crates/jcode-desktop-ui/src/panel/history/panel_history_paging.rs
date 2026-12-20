//! Lazy expansion of the daemon's compacted transcript window.
use super::*;
use crate::harness::BoundedHistoryPage;

/// Rewind is a mode of walking history: it selects an earlier prompt and
/// pages older history in when the target lies beyond the loaded window.
#[path = "panel_rewind.rs"]
pub(super) mod rewind;

#[path = "panel_rail_jump.rs"]
pub(super) mod rail_jump;

const PAGE_SIZE: usize = 128;
const INITIAL_WINDOW: usize = 64;

#[derive(Clone, Debug, PartialEq, Default)]
struct HistoryRecovery {
    items: Vec<Item>,
    times: std::collections::HashMap<usize, i64>,
    requested_cursor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct HistoryPaging {
    visible: usize,
    remaining: usize,
    anchor: Vec<Item>,
    #[serde(default)]
    bounded: bool,
    #[serde(default)]
    view: Option<HistoryView>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    prompt_offset: Option<usize>,
    #[serde(skip)]
    pub(super) in_flight: bool,
    #[serde(skip)]
    recovery: Option<HistoryRecovery>,
    /// Session-wide ordinal of the rail turn a jump is paging toward. It
    /// lives with the cursor, so a reload or another session drops it.
    #[serde(skip)]
    rail_jump: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
enum Transition {
    #[default]
    Ready,
    Loading(Option<String>),
    Failed(&'static str),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct HistoryView {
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
    fn new(clean: bool, messages: &[jcode_sdk::HistoryMessage]) -> Self {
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
    fn clean(&self) -> bool {
        self.view.as_ref().is_some_and(|view| view.clean)
    }

    fn reconnected(&mut self, clean: Option<bool>) {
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

    pub(super) fn record_loaded(&mut self, items: &[Item]) {
        if let Some(view) = &mut self.view {
            view.loaded(items.len());
        } else if !self.bounded {
            self.set_anchor(items);
        }
    }

    fn prepending(&mut self, count: usize) {
        if let Some(view) = &mut self.view {
            view.prepend(count);
        }
    }
    pub(super) fn from_history(messages: &[jcode_sdk::HistoryMessage]) -> Option<Self> {
        // Older daemons expose this metadata as a system row. It is not a user
        // prompt and must not itself become a divider in the transcript.
        let marker = messages.iter().find(|m| {
            m.role == "system"
                && m.content.starts_with("Earlier conversation compacted - ")
                && m.content.contains("historical messages hidden")
        })?;
        let text = marker
            .content
            .trim_start_matches("Earlier conversation compacted - ");
        let remaining = text.split_whitespace().next()?.parse().ok()?;
        (remaining > 0).then_some(Self {
            visible: INITIAL_WINDOW,
            remaining,
            anchor: Vec::new(),
            bounded: false,
            view: None,
            cursor: None,
            prompt_offset: marker
                .content
                .split("Hidden user prompts: ")
                .nth(1)
                .and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next())
                .and_then(|s| s.parse().ok()),
            in_flight: false,
            recovery: None,
            rail_jump: None,
        })
    }

    pub(super) fn set_anchor(&mut self, items: &[Item]) {
        self.anchor = items.iter().take(3).cloned().collect();
    }

    pub(super) fn prompt_offset(&self) -> Option<usize> {
        self.prompt_offset.or_else(|| {
            ((self.bounded && self.cursor.is_none()) || (!self.bounded && self.remaining == 0))
                .then_some(0)
        })
    }

    /// Whether the daemon holds history before the loaded window.
    pub(super) fn has_older(&self) -> bool {
        if self.bounded {
            self.cursor.is_some()
        } else {
            self.remaining > 0 && !self.anchor.is_empty()
        }
    }

    fn next_request(&mut self, session_id: &str) -> Option<Command> {
        if self.in_flight || !self.has_older() {
            return None;
        }
        self.in_flight = true;
        Some(if self.bounded {
            Command::GetHistoryPage {
                clean_chat: self.clean(),
                session_id: session_id.to_owned(),
                before: self.cursor.clone(),
            }
        } else {
            Command::GetCompactedHistory {
                session_id: session_id.to_owned(),
                visible_messages: self.visible.saturating_add(PAGE_SIZE),
            }
        })
    }

    fn prefix_len(&self, items: &[Item]) -> Option<usize> {
        if self.anchor.is_empty() {
            return None;
        }
        // Prefer the last match when prompts repeat. A window is cumulative,
        // and only the part preceding its unchanged old prefix is new.
        items.windows(self.anchor.len()).rposition(|window| {
            window
                .iter()
                .zip(&self.anchor)
                .all(|(left, right)| anchors_match(left, right))
        })
    }
}

/// Whether two items can stand for the same history anchor. A coalesced
/// interruption-notice run grows when older pages load, so its counts are not
/// part of its identity.
fn anchors_match(left: &Item, right: &Item) -> bool {
    match (left, right) {
        (Item::Image(left), Item::Image(right))
            if matches!(
                left.anchor,
                Some(jcode_sdk::RenderedImageAnchor::UserPrompt { .. })
            ) && matches!(
                right.anchor,
                Some(jcode_sdk::RenderedImageAnchor::UserPrompt { .. })
            ) =>
        {
            left.media_type == right.media_type
                && left.data == right.data
                && left.label == right.label
                && left.source == right.source
        }
        (Item::Compaction(left), Item::Compaction(right)) => left.content == right.content,
        (Item::Memory(left), Item::Memory(right)) => left.row.content == right.row.content,
        (Item::Wake(left), Item::Wake(right)) => {
            left.kinds == right.kinds && left.divider.detail() == right.divider.detail()
        }
        (Item::InterruptionNotice { .. }, Item::InterruptionNotice { .. }) => true,
        _ => left == right,
    }
}

impl Panel {
    fn history_view_mut(&mut self) -> Option<&mut HistoryView> {
        self.history_paging.as_mut()?.view.as_mut()
    }

    pub(super) fn resume_history_view(&mut self, cx: &mut Context<Self>) {
        if let Some(ordinal) = self.history_view_mut().and_then(HistoryView::resume) {
            self.jump_to_rail_turn(ordinal, cx);
        }
    }

    pub(super) fn history_view_loading(&self) -> Option<&'static str> {
        let paging = self.history_paging.as_ref()?;
        if let Some(notice) = paging.view.as_ref().and_then(HistoryView::notice) {
            Some(notice)
        } else if paging.in_flight && self.items.is_empty() {
            Some("Loading earlier messages…")
        } else {
            None
        }
    }

    pub(super) fn sync_history_view(&mut self) {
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
        if let Some(view) = self.history_view_mut() {
            view.remember_position(bookmarks, active);
        }
        self.restore_history_bookmarks();
        cx.notify();
    }

    fn restore_history_bookmarks(&mut self) {
        let Some(mut deferred) = self
            .history_view_mut()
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
        if let Some(view) = self.history_view_mut() {
            view.restore_deferred(deferred);
        }
    }
    pub(super) fn request_older_history(&mut self) {
        let Some(paging) = &mut self.history_paging else {
            return;
        };
        if let Some(command) = paging.next_request(&self.session_id) {
            self.bridge.send(command);
        }
    }

    pub(crate) fn load_older_history(
        &mut self,
        result: Result<jcode_sdk::ApiEvent, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(paging) = &mut self.history_paging else {
            return;
        };
        paging.in_flight = false;
        let Ok(jcode_sdk::ApiEvent::CompactedHistory {
            messages,
            images,
            compacted_visible,
            compacted_remaining,
            ..
        }) = result
        else {
            // Leave the cursor unchanged so a later scroll can retry.
            paging.rail_jump = None;
            return;
        };
        for (id, (start, finish, duration)) in super::history_tool_times(&messages) {
            self.tool_wall_times.insert(id.clone(), (start, finish));
            if let Some(duration) = duration {
                self.tool_durations.insert(id, duration);
            }
        }
        self.codemode_summaries
            .extend(super::codemode_card::history_summaries(&messages));
        self.memory_displays
            .extend(super::memory_card::history_displays(&messages));
        let (mut expanded, new_times) = crate::panel::history_items::build(messages, images);
        let Some(prefix_len) = paging.prefix_len(&expanded) else {
            // A rewind, clear, or changed snapshot must never duplicate or
            // overwrite the live suffix. A later reconnect can resynchronise.
            return;
        };
        if compacted_visible <= paging.visible && compacted_remaining > 0 {
            return;
        }
        paging.visible = compacted_visible;
        paging.remaining = compacted_remaining;
        // The retained suffix starts at the anchor. If that anchor is a
        // coalesced notice run, paging revealed more notices than the first
        // window counted, so carry the expanded totals into the retained row.
        if let (
            Some(Item::InterruptionNotice {
                notices,
                skipped_tools,
            }),
            Some(Item::InterruptionNotice {
                notices: grown,
                skipped_tools: grown_skipped,
            }),
        ) = (self.items.first_mut(), expanded.get(prefix_len))
        {
            *notices = *grown;
            *skipped_tools = *grown_skipped;
        }
        if prefix_len == 0 {
            return;
        }
        expanded.truncate(prefix_len);
        if let Some(offset) = paging.prompt_offset.as_mut() {
            *offset = offset.saturating_sub(
                expanded
                    .iter()
                    .filter(|item| super::classify::is_user_turn(item))
                    .count(),
            );
        }
        if paging.remaining == 0 {
            paging.prompt_offset = Some(0);
        }
        paging.set_anchor(&expanded);
        self.prepend_history_items(expanded, new_times, cx);
    }

    pub(crate) fn load_bounded_history(
        &mut self,
        page: BoundedHistoryPage,
        cx: &mut Context<Self>,
    ) {
        self.load_history_view(page, None, cx);
    }

    pub(crate) fn load_history_view(
        &mut self,
        page: BoundedHistoryPage,
        clean_chat: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        // A reconnect supplies only the newest tail. Already loaded older rows
        // remain in the transcript, so their cursor and offset still describe
        // the beginning of the visible history, not this newer tail.
        let previous = self
            .history_loaded
            .then(|| self.history_paging.clone())
            .flatten();
        let prompt_offset = page
            .prompt_offset
            .or_else(|| page.before.is_none().then_some(0));
        let has_older_pages = page.before.is_some();
        if has_older_pages && !self.clean_chat_enabled() {
            self.request_session_image_gallery();
        }
        if let Some(mut previous) = previous.filter(|paging| paging.bounded) {
            self.load_history(page.messages, page.images, cx);
            previous.reconnected(clean_chat);
            previous.in_flight = false;
            previous.recovery = None;
            self.history_paging = Some(previous);
            self.sync_history_view();
            return;
        }
        // A fresh window: ordinals below its prompt offset are only markers.
        self.reset_rail_prompts();
        self.preload_rail_prompts(prompt_offset.unwrap_or(0));
        self.history_paging = Some(HistoryPaging {
            visible: 0,
            remaining: 0,
            anchor: Vec::new(),
            bounded: true,
            view: clean_chat.map(|clean| HistoryView::new(clean, &page.messages)),
            cursor: page.before,
            prompt_offset,
            in_flight: false,
            recovery: None,
            rail_jump: None,
        });
        self.load_history(page.messages, page.images, cx);
        self.sync_history_view();
        if has_older_pages
            && self.clean_chat_enabled()
            && self
                .items
                .iter()
                .filter(|item| clean_chat::conversation_item(item))
                .take(3)
                .count()
                < 3
        {
            self.request_older_history();
        }
    }

    pub(crate) fn load_bounded_history_page(
        &mut self,
        result: Result<BoundedHistoryPage, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(paging) = &mut self.history_paging else {
            return;
        };
        if !paging.bounded {
            return;
        }
        paging.in_flight = false;
        let page = match result {
            Ok(page) => page,
            Err(error) => {
                eprintln!("jcode desktop: older history page failed: {error}");
                paging.rail_jump = None;
                if error.contains("stale cursor") && paging.recovery.is_none() {
                    paging.set_anchor(&self.items);
                    if !paging.anchor.is_empty() {
                        paging.recovery = Some(HistoryRecovery::default());
                        paging.in_flight = true;
                        self.bridge.send(Command::GetHistoryPage {
                            clean_chat: paging.clean(),
                            session_id: self.session_id.clone(),
                            before: None,
                        });
                    }
                } else {
                    paging.recovery = None;
                }
                return;
            }
        };
        for (id, (start, finish, duration)) in super::history_tool_times(&page.messages) {
            self.tool_wall_times.insert(id.clone(), (start, finish));
            if let Some(duration) = duration {
                self.tool_durations.insert(id, duration);
            }
        }
        self.codemode_summaries
            .extend(super::codemode_card::history_summaries(&page.messages));
        self.memory_displays
            .extend(super::memory_card::history_displays(&page.messages));
        if let Some(mut recovery) = paging.recovery.take() {
            let (mut items, mut times) =
                crate::panel::history_items::build(page.messages, page.images);
            let added = items.len();
            times.extend(
                recovery
                    .times
                    .drain()
                    .map(|(index, time)| (index + added, time)),
            );
            items.append(&mut recovery.items);
            if let Some(prefix) = paging.prefix_len(&items) {
                paging.cursor = page.before;
                if prefix > 0 {
                    items.truncate(prefix);
                    paging.prompt_offset = page
                        .prompt_offset
                        .or_else(|| paging.cursor.is_none().then_some(0));
                    paging.set_anchor(&items);
                    self.prepend_history_items(items, times, cx);
                } else if paging.cursor.is_some() {
                    self.request_older_history();
                }
            } else if let Some(before) = page.before {
                if recovery.requested_cursor.as_ref() == Some(&before) {
                    eprintln!("jcode desktop: older history recovery made no progress");
                    return;
                }
                recovery.requested_cursor = Some(before.clone());
                recovery.items = items;
                recovery.times = times;
                paging.recovery = Some(recovery);
                paging.in_flight = true;
                self.bridge.send(Command::GetHistoryPage {
                    clean_chat: paging.clean(),
                    session_id: self.session_id.clone(),
                    before: Some(before),
                });
            } else {
                eprintln!("jcode desktop: older history anchor no longer exists");
            }
            return;
        }
        let previous_cursor = paging.cursor.clone();
        paging.prompt_offset = page
            .prompt_offset
            .or_else(|| page.before.is_none().then_some(0));
        paging.cursor = page.before;
        let (items, times) = crate::panel::history_items::build(page.messages, page.images);
        if items.is_empty() {
            if paging.cursor.is_some() && paging.cursor != previous_cursor {
                self.request_older_history();
            } else {
                paging.rail_jump = None;
            }
            return;
        }
        let progressed = paging.cursor.is_some() && paging.cursor != previous_cursor;
        let before = self
            .clean_chat_enabled()
            .then(|| self.transcript_derived(cx).rows.len());
        self.prepend_history_items(items, times, cx);
        if progressed
            && before
                .is_some_and(|previous| self.transcript_derived(cx).rows.len() <= previous.max(2))
        {
            self.request_older_history();
        }
    }

    fn prepend_history_items(
        &mut self,
        mut expanded: Vec<Item>,
        new_times: std::collections::HashMap<usize, i64>,
        cx: &mut Context<Self>,
    ) {
        let prefix_len = expanded.len();
        if prefix_len == 0 {
            return;
        }
        let added_prompts = expanded
            .iter()
            .filter(|item| matches!(item, Item::User(_)))
            .count();
        for item in &mut self.items {
            if let Item::Image(image) = item
                && let Some(jcode_sdk::RenderedImageAnchor::UserPrompt { ordinal }) =
                    &mut image.anchor
            {
                *ordinal += added_prompts;
            }
        }
        if let Some(paging) = &mut self.history_paging {
            paging.prepending(prefix_len);
        }
        let old_rows = self.transcript_derived(cx).rows.len();
        self.shift_user_times(prefix_len, 0);
        self.user_times
            .extend(new_times.into_iter().filter(|(i, _)| *i < prefix_len));
        for index in &mut self.pending_users {
            *index += prefix_len;
        }
        self.accepted_users = std::mem::take(&mut self.accepted_users)
            .into_iter()
            .map(|(i, at)| (i + prefix_len, at))
            .collect();
        self.offscreen_prompt = self.offscreen_prompt.map(|i| i + prefix_len);
        self.expanded_pinned_prompt = self.expanded_pinned_prompt.map(|i| i + prefix_len);
        self.rail_bookmarks.insert_items(0, prefix_len);
        if let Some(index) = &mut self.image_pane_selected {
            *index += prefix_len;
        }
        for index in self.applet_positions.values_mut() {
            *index += prefix_len;
        }
        for (index, _) in &mut self.applet_rows {
            *index += prefix_len;
        }
        self.applet_rows_version = self.applet_rows_version.wrapping_add(1);
        expanded.append(&mut self.items);
        *self.items = expanded;
        self.transcript_measurements.invalidate();
        let new_rows = self.transcript_derived(cx).rows.len();
        let added_rows = new_rows.saturating_sub(old_rows);
        self.shift_rewind_selection(prefix_len, added_rows);
        // Inserting into ListState, rather than appending the count during
        // render, keeps the previously visible row at the same pixel offset.
        if self.transcript_row_count == old_rows + usize::from(self.shows_transcript_activity()) {
            self.transcript_list.splice(0..0, added_rows);
            self.transcript_row_count += added_rows;
        }
        self.restore_history_bookmarks();
        self.continue_rail_jump(cx);
        cx.notify();
    }
}

#[cfg(test)]
#[path = "panel_history_view_tests.rs"]
mod view_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rows(values: &[(&str, &str)]) -> Vec<jcode_sdk::HistoryMessage> {
        values
            .iter()
            .map(|(role, content)| jcode_sdk::HistoryMessage {
                id: None,
                author: None,
                memory: None,
                attachments: Vec::new(),
                role: (*role).into(),
                content: (*content).into(),
                tool: None,
                timestamp_ms: None,
                response_stats: None,
                ask: None,
            })
            .collect()
    }

    fn marker() -> &'static str {
        "Earlier conversation compacted - 2305 older historical messages hidden. Showing 68 of 2373 compacted messages. Scroll to the top to load more. Hidden user prompts: 145."
    }

    #[gpui::test]
    fn paged_history_numbers_use_absolute_prompt_offset(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            Panel::new(
                "paging".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            )
        });
        panel.update(vcx, |panel, cx| {
            panel.load_history(rows(&[("system", marker()), ("user", "new")]), vec![], cx)
        });
        vcx.run_until_parked();
        assert!(
            vcx.debug_bounds("prompt-number-0-146").is_some(),
            "initial tail has its absolute number"
        );
        let page: jcode_sdk::ApiEvent = serde_json::from_value(json!({"ev":"compacted_history", "session_id":"paging", "compacted_total":2373, "compacted_visible":192, "compacted_remaining":2304, "messages":[{"role":"user","content":"old"},{"role":"user","content":"new"}]})).unwrap();
        panel.update(vcx, |panel, cx| panel.load_older_history(Ok(page), cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("prompt-number-0-145").is_some());
        assert!(vcx.debug_bounds("prompt-number-1-146").is_some());
    }

    #[gpui::test]
    fn restored_and_paged_prompts_render_in_full_in_clean_chat(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            Panel::new(
                "full-history-prompts".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            )
        });
        let window = vcx.window_handle();
        vcx.simulate_window_resize(window, gpui::size(px(600.), px(700.)));
        let text = "A restored line\n".repeat(17);
        let page = |before: Option<&str>| crate::harness::BoundedHistoryPage {
            messages: rows(&[("user", &text)]),
            images: vec![],
            before: before.map(str::to_owned),
            prompt_offset: Some(usize::from(before.is_some())),
        };
        panel.update(vcx, |panel, cx| {
            panel.set_clean_chat(Some(true), cx);
            panel.load_bounded_history(page(Some("earlier")), cx);
        });
        vcx.run_until_parked();
        let restored = vcx.debug_bounds("prompt-content-0").unwrap();
        assert!(restored.size.height > px(300.));
        assert!(vcx.debug_bounds("prompt-expand-0").is_none());
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history_page(Ok(page(None)), cx)
        });
        vcx.run_until_parked();
        let position = vcx.debug_bounds("transcript").unwrap().center();
        vcx.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(1000.))),
            touch_phase: gpui::TouchPhase::Moved,
            ..Default::default()
        });
        vcx.run_until_parked();
        super::super::scroll_momentum_tests::settle(vcx);
        assert_eq!(
            vcx.debug_bounds("prompt-content-0").unwrap().size,
            restored.size
        );
        assert!(vcx.debug_bounds("prompt-expand-0").is_none());
        assert!(vcx.debug_bounds("pinned-latest-prompt").is_none());
    }

    #[gpui::test]
    fn paged_decision_number_is_absolute(cx: &mut gpui::TestAppContext) {
        let ask: jcode_sdk::HistoryMessage = serde_json::from_value(json!({
            "role": "tool", "content": "User answers:\n1. Which? -> B\n",
            "tool": {"id": "ask-1", "name": "ask", "input": {"questions": [{"question": "Which?", "options": [{"label": "A"}, {"label": "B"}]}]}}
        })).unwrap();
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            Panel::new(
                "paging".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            )
        });
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history(
                crate::harness::BoundedHistoryPage {
                    messages: vec![ask],
                    images: vec![],
                    before: Some("cursor".into()),
                    prompt_offset: Some(5),
                },
                cx,
            )
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("decision-number-6").is_some());
    }

    #[gpui::test]
    fn bounded_prompt_numbers_survive_prepend_and_reload(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            Panel::new(
                "paging".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            )
        });
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history(
                crate::harness::BoundedHistoryPage {
                    messages: rows(&[("user", "third")]),
                    images: vec![],
                    before: Some("cursor".into()),
                    prompt_offset: Some(2),
                },
                cx,
            )
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("prompt-number-0-3").is_some());
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history_page(
                Ok(crate::harness::BoundedHistoryPage {
                    messages: rows(&[("user", "second")]),
                    images: vec![],
                    before: Some("earlier".into()),
                    prompt_offset: Some(1),
                }),
                cx,
            )
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("prompt-number-0-2").is_some());
        assert!(vcx.debug_bounds("prompt-number-1-3").is_some());
        panel.update(vcx, |panel, _| {
            let snapshot = panel.transcript_snapshot();
            panel.restore_transcript(snapshot);
        });
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history(
                crate::harness::BoundedHistoryPage {
                    messages: rows(&[("user", "third")]),
                    images: vec![],
                    before: Some("cursor".into()),
                    prompt_offset: Some(2),
                },
                cx,
            )
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("prompt-number-1-3").is_some());
    }

    #[gpui::test]
    fn old_bounded_server_does_not_display_wrong_numbers(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            Panel::new(
                "paging".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            )
        });
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history(
                crate::harness::BoundedHistoryPage {
                    messages: rows(&[("user", "new")]),
                    images: vec![],
                    before: Some("cursor".into()),
                    prompt_offset: None,
                },
                cx,
            );
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("prompt-number-0-1").is_none());
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history_page(
                Ok(crate::harness::BoundedHistoryPage {
                    messages: rows(&[("user", "old")]),
                    images: vec![],
                    before: None,
                    prompt_offset: None,
                }),
                cx,
            );
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("prompt-number-0-1").is_some());
        assert!(vcx.debug_bounds("prompt-number-1-2").is_some());
    }

    #[gpui::test]
    fn repeated_bounded_page_failures_do_not_spam_transcript(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            Panel::new(
                "paging".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            )
        });
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history(
                crate::harness::BoundedHistoryPage {
                    messages: rows(&[("user", "new")]),
                    images: vec![],
                    before: Some("cursor".into()),
                    prompt_offset: Some(1),
                },
                cx,
            );
            for _ in 0..3 {
                panel.load_bounded_history_page(Err("network unavailable".into()), cx);
            }
            assert!(
                panel
                    .items
                    .iter()
                    .filter(|item| matches!(item, Item::Error(_)))
                    .count()
                    <= 1
            );
        });
    }

    #[gpui::test]
    fn stale_cursor_reanchors_without_duplicate_items(cx: &mut gpui::TestAppContext) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("paging".into(), None, None, bridge, cx));
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history(
                crate::harness::BoundedHistoryPage {
                    messages: rows(&[("user", "middle"), ("assistant", "answer"), ("user", "new")]),
                    images: vec![],
                    before: Some("stale".into()),
                    prompt_offset: Some(1),
                },
                cx,
            );
            panel.request_older_history();
        });
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::ListSessionImages { .. })
        ));
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::GetPromptPreviews { from: 0, .. })
        ));
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::GetHistoryPage {
                before: Some(_),
                ..
            })
        ));
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history_page(Err("internal: stale cursor".into()), cx)
        });
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::GetHistoryPage { before: None, .. })
        ));
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history_page(
                Ok(crate::harness::BoundedHistoryPage {
                    messages: rows(&[
                        ("user", "old"),
                        ("user", "middle"),
                        ("assistant", "answer"),
                        ("user", "new"),
                    ]),
                    images: vec![],
                    before: None,
                    prompt_offset: Some(0),
                }),
                cx,
            );
            assert_eq!(
                panel
                    .items
                    .iter()
                    .filter(|item| matches!(item, Item::User(text) if text == "middle"))
                    .count(),
                1
            );
            assert!(matches!(&panel.items[0], Item::User(text) if text == "old"));
        });
    }

    #[gpui::test]
    fn stale_cursor_reanchors_across_page_boundary(cx: &mut gpui::TestAppContext) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("paging".into(), None, None, bridge, cx));
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history(
                crate::harness::BoundedHistoryPage {
                    messages: rows(&[("user", "middle"), ("assistant", "answer"), ("user", "new")]),
                    images: vec![],
                    before: Some("stale".into()),
                    prompt_offset: Some(1),
                },
                cx,
            );
            panel.request_older_history();
            panel.load_bounded_history_page(Err("stale cursor".into()), cx);
        });
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::ListSessionImages { .. })
        ));
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::GetPromptPreviews { from: 0, .. })
        ));
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::GetHistoryPage {
                before: Some(_),
                ..
            })
        ));
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::GetHistoryPage { before: None, .. })
        ));
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history_page(
                Ok(crate::harness::BoundedHistoryPage {
                    messages: rows(&[("assistant", "answer"), ("user", "new")]),
                    images: vec![],
                    before: Some("next".into()),
                    prompt_offset: Some(2),
                }),
                cx,
            );
        });
        assert!(
            matches!(commands.try_recv(), Ok(Command::GetHistoryPage { before: Some(before), .. }) if before == "next")
        );
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history_page(
                Ok(crate::harness::BoundedHistoryPage {
                    messages: rows(&[("user", "old"), ("user", "middle")]),
                    images: vec![],
                    before: None,
                    prompt_offset: Some(0),
                }),
                cx,
            );
            assert_eq!(
                panel
                    .items
                    .iter()
                    .filter(|item| matches!(item, Item::User(text) if text == "middle"))
                    .count(),
                1
            );
            assert!(matches!(&panel.items[0], Item::User(text) if text == "old"));
        });
    }

    #[gpui::test]
    fn bounded_pages_prepend_and_continue_from_server_cursor(cx: &mut gpui::TestAppContext) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("paging".into(), None, None, bridge, cx));
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history(
                crate::harness::BoundedHistoryPage {
                    messages: rows(&[("user", "new")]),
                    images: vec![],
                    before: Some("cursor1".into()),
                    prompt_offset: Some(2),
                },
                cx,
            );
            panel.request_older_history();
            panel.request_older_history();
        });
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::ListSessionImages { .. })
        ));
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::GetPromptPreviews { from: 0, .. })
        ));
        assert!(
            matches!(commands.try_recv(), Ok(Command::GetHistoryPage { before, .. }) if before.as_deref() == Some("cursor1"))
        );
        assert!(commands.try_recv().is_err());
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history_page(
                Ok(crate::harness::BoundedHistoryPage {
                    messages: rows(&[("user", "old")]),
                    images: vec![],
                    before: Some("cursor2".into()),
                    prompt_offset: Some(1),
                }),
                cx,
            );
            assert!(matches!(&panel.items[0], Item::User(text) if text == "old"));
            assert!(matches!(&panel.items[1], Item::User(text) if text == "new"));
            panel.request_older_history();
        });
        assert!(
            matches!(commands.try_recv(), Ok(Command::GetHistoryPage { before, .. }) if before.as_deref() == Some("cursor2"))
        );
    }

    #[gpui::test]
    fn clearing_the_view_drops_rail_bookmarks(cx: &mut gpui::TestAppContext) {
        let (bridge, _commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("clear-view".into(), None, None, bridge, cx));
        panel.update(vcx, |panel, cx| {
            panel.items.push(Item::User("first".into()));
            panel.items.push(Item::Assistant("answer".into()));
            assert!(panel.rail_bookmarks.toggle(0));
            assert!(panel.handle_slash_command("/cls", cx));
            assert!(panel.items.is_empty());
            // A new prompt lands on the index the bookmark used to hold.
            panel.items.push(Item::User("second".into()));
            assert!(
                !panel.rail_bookmarks.contains(0),
                "the new prompt inherited the cleared turn's bookmark"
            );
        });
    }

    #[gpui::test]
    fn rail_bookmark_stays_on_its_prompt_when_older_history_is_prepended(
        cx: &mut gpui::TestAppContext,
    ) {
        let (bridge, _commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("paging".into(), None, None, bridge, cx));
        let prompt_at = |panel: &Panel, text: &str| {
            panel
                .items
                .iter()
                .position(|item| matches!(item, Item::User(prompt) if prompt == text))
                .unwrap_or_else(|| panic!("prompt {text}"))
        };
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history(
                crate::harness::BoundedHistoryPage {
                    messages: rows(&[
                        ("user", "recent one"),
                        ("assistant", "answer one"),
                        ("user", "recent two"),
                        ("assistant", "answer two"),
                    ]),
                    images: vec![],
                    before: Some("cursor1".into()),
                    prompt_offset: Some(2),
                },
                cx,
            );
            let bookmarked = prompt_at(panel, "recent two");
            assert!(panel.rail_bookmarks.toggle(bookmarked));
            panel.load_bounded_history_page(
                Ok(crate::harness::BoundedHistoryPage {
                    messages: rows(&[
                        ("user", "old one"),
                        ("assistant", "old answer"),
                        ("user", "old two"),
                    ]),
                    images: vec![],
                    before: None,
                    prompt_offset: Some(0),
                }),
                cx,
            );
            assert_eq!(prompt_at(panel, "old one"), 0);
            let moved = prompt_at(panel, "recent two");
            assert_ne!(moved, bookmarked, "older history was prepended");
            assert!(panel.rail_bookmarks.contains(moved));
            // The index the bookmark used to have now holds an older prompt,
            // which must not inherit it.
            assert!(!panel.rail_bookmarks.contains(bookmarked));
            let rows = panel.transcript_render_rows();
            let bookmarked_prompts: Vec<_> = rail_jump::turn_anchors(&rows, &panel.items)
                .into_iter()
                .filter(|turn| panel.rail_bookmarks.contains(turn.item()))
                .map(|turn| turn.item())
                .collect();
            assert_eq!(bookmarked_prompts, vec![moved]);
        });
    }

    #[gpui::test]
    fn rail_jump_pages_through_middle_to_first_turn_and_counts_live_turns_once(
        cx: &mut gpui::TestAppContext,
    ) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("rail-pages".into(), None, None, bridge, cx));
        let handle = vcx.update(|window, _| window.window_handle());
        vcx.simulate_window_resize(handle, gpui::size(px(600.), px(500.)));
        // Long replies make every turn taller than the viewport, so a jump
        // really moves the list instead of clamping to its top.
        let answer = "answer line\n\n".repeat(40);
        let page = |prompts: &[&str], before: Option<&str>, offset: usize| {
            let mut values = Vec::new();
            for prompt in prompts {
                values.push(("user", *prompt));
                values.push(("assistant", answer.as_str()));
            }
            crate::harness::BoundedHistoryPage {
                messages: rows(&values),
                images: vec![],
                before: before.map(Into::into),
                prompt_offset: Some(offset),
            }
        };
        let requested = |commands: &std::sync::mpsc::Receiver<Command>| {
            std::iter::from_fn(|| commands.try_recv().ok())
                .filter_map(|command| match command {
                    Command::GetHistoryPage { before, .. } => Some(before),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let row_of = |panel: &Panel, text: &str| {
            let rows = panel.transcript_render_rows();
            let index = panel.rail_index(&rows);
            (0..index.len())
                .filter_map(|ordinal| index.turn(ordinal))
                .find(|turn| matches!(&panel.items[turn.item()], Item::User(p) if p == text))
                .map(|turn| turn.row())
                .unwrap_or_else(|| panic!("turn {text}"))
        };
        let top = |panel: &Panel| panel.transcript_list.logical_scroll_top().item_ix;

        // Latest page: two prompts plus a background notice, which is not an
        // owner turn and must not take a dash.
        panel.update(vcx, |panel, cx| {
            let mut latest = page(&["p4", "p5"], Some("c2"), 4);
            latest
                .messages
                .push(rows(&[("user", "**Background task** `x` done")]).remove(0));
            panel.load_bounded_history(latest, cx);
        });
        vcx.run_until_parked();
        panel.update(vcx, |panel, cx| {
            let rows = panel.transcript_render_rows();
            let index = panel.rail_index(&rows);
            assert_eq!((index.unloaded(), index.len()), (4, 6));
            // Latest: already loaded, no page request.
            panel.jump_to_rail_turn(5, cx);
        });
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| assert_eq!(top(panel), row_of(panel, "p5")));
        assert!(requested(&commands).is_empty());

        // First: pages through the middle page, then lands on the oldest turn.
        panel.update(vcx, |panel, cx| panel.jump_to_rail_turn(0, cx));
        assert_eq!(requested(&commands), vec![Some("c2".to_owned())]);
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history_page(Ok(page(&["p2", "p3"], Some("c1"), 2)), cx)
        });
        vcx.run_until_parked();
        assert_eq!(requested(&commands), vec![Some("c1".to_owned())]);
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history_page(Ok(page(&["p0", "p1"], None, 0)), cx)
        });
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            assert_eq!(top(panel), row_of(panel, "p0"));
            assert_eq!(top(panel), 0);
            assert_eq!(panel.history_paging.as_ref().unwrap().rail_jump, None);
            let rows = panel.transcript_render_rows();
            assert_eq!(panel.rail_index(&rows).len(), 6, "pages never double count");
        });

        // Middle: loaded now, a direct scroll.
        panel.update(vcx, |panel, cx| panel.jump_to_rail_turn(3, cx));
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| assert_eq!(top(panel), row_of(panel, "p3")));
        assert!(requested(&commands).is_empty());

        // A live prompt is one more turn, after every paged one.
        panel.update(vcx, |panel, _| panel.items.push(Item::User("live".into())));
        panel.read_with(vcx, |panel, _| {
            let rows = panel.transcript_render_rows();
            let index = panel.rail_index(&rows);
            assert_eq!(index.len(), 7);
            let last = index.turn(6).unwrap();
            assert!(matches!(&panel.items[last.item()], Item::User(p) if p == "live"));
        });
    }

    #[gpui::test]
    fn rail_jump_is_dropped_when_the_page_fails_or_history_ends(cx: &mut gpui::TestAppContext) {
        let (bridge, _commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("rail-drop".into(), None, None, bridge, cx));
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history(
                crate::harness::BoundedHistoryPage {
                    messages: rows(&[("user", "p3"), ("assistant", "a")]),
                    images: vec![],
                    before: Some("c".into()),
                    prompt_offset: Some(3),
                },
                cx,
            );
            panel.jump_to_rail_turn(0, cx);
            assert_eq!(panel.history_paging.as_ref().unwrap().rail_jump, Some(0));
            panel.load_bounded_history_page(Err("boom".into()), cx);
            assert_eq!(panel.history_paging.as_ref().unwrap().rail_jump, None);
            // A count the page contradicts (fewer turns than promised) ends
            // the jump instead of paging forever.
            panel.jump_to_rail_turn(0, cx);
            panel.load_bounded_history_page(
                Ok(crate::harness::BoundedHistoryPage {
                    messages: rows(&[("user", "p2")]),
                    images: vec![],
                    before: None,
                    prompt_offset: Some(0),
                }),
                cx,
            );
            assert_eq!(panel.history_paging.as_ref().unwrap().rail_jump, None);
        });
    }

    #[gpui::test]
    fn bounded_history_requests_cursor_on_scroll_up(cx: &mut gpui::TestAppContext) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("paging".into(), None, None, bridge, cx));
        let handle = vcx.update(|window, _| window.window_handle());
        vcx.simulate_window_resize(handle, gpui::size(px(600.), px(500.)));
        let messages = (0..50)
            .map(|i| jcode_sdk::HistoryMessage {
                id: None,
                author: None,
                memory: None,
                attachments: Vec::new(),
                role: "user".into(),
                content: format!("recent {i}"),
                timestamp_ms: None,
                response_stats: None,
                tool: None,
                ask: None,
            })
            .collect();
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history(
                crate::harness::BoundedHistoryPage {
                    messages,
                    images: vec![],
                    before: Some("cursor".into()),
                    prompt_offset: Some(0),
                },
                cx,
            )
        });
        vcx.run_until_parked();
        panel.update(vcx, |panel, cx| {
            panel.stick_to_bottom = false;
            panel.transcript_list.scroll_to(gpui::ListOffset {
                item_ix: 1,
                offset_in_item: px(0.),
            });
            cx.notify();
        });
        vcx.run_until_parked();
        let transcript = vcx
            .debug_bounds("transcript-with-response")
            .or_else(|| vcx.debug_bounds("transcript"))
            .unwrap();
        vcx.simulate_event(gpui::ScrollEvent {
            source: gpui::ScrollSource::Pointer,
            position: transcript.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(300.))),
            modifiers: Default::default(),
            touch_phase: gpui::TouchPhase::Moved,
        });
        vcx.run_until_parked();
        // Request before the first frame, while we are still a row from the seam.
        let top = |panel: &Panel, _: &App| panel.transcript_list.logical_scroll_top().item_ix;
        assert_eq!(panel.read_with(vcx, top), 1);
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::ListSessionImages { .. })
        ));
        assert!(
            matches!(commands.try_recv(), Ok(Command::GetHistoryPage { before, .. }) if before.as_deref() == Some("cursor"))
        );

        for _ in 0..4 {
            vcx.executor().advance_clock(Duration::from_millis(16));
            vcx.update(|window, cx| window.simulate_next_frame(cx));
            vcx.run_until_parked();
        }
        assert_eq!(panel.read_with(vcx, top), 0);
        assert!(commands.try_recv().is_err(), "only one request per cursor");
        panel.update(vcx, |panel, cx| {
            panel.load_bounded_history_page(
                Ok(crate::harness::BoundedHistoryPage {
                    messages: rows(&[
                        ("user", "older 1"),
                        ("user", "older 2"),
                        ("user", "older 3"),
                    ]),
                    images: vec![],
                    before: None,
                    prompt_offset: Some(0),
                }),
                cx,
            )
        });
        vcx.run_until_parked();
        scroll_momentum_tests::settle(vcx);
        assert!(
            panel.read_with(vcx, top) < 3,
            "scroll continued into older rows"
        );
    }

    #[gpui::test]
    fn lazy_image_is_fetched_only_when_clicked(cx: &mut gpui::TestAppContext) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("paging".into(), None, None, bridge, cx));
        let image = TranscriptImage::new("image/png".into(), "jcode-lazy:abc".into(), None);
        panel.update(vcx, |panel, _| {
            *panel.items = vec![Item::Image(image.clone())];
        });
        assert!(commands.try_recv().is_err());
        vcx.update(|window, cx| {
            panel.update(cx, |panel, cx| panel.open_image_preview(image, window, cx))
        });
        assert!(
            matches!(commands.try_recv(), Ok(Command::GetHistoryImage { key, .. }) if key == "abc")
        );
        let data = image_preview::fixture_image().data;
        panel.update(vcx, |panel, cx| {
            panel.load_history_image("abc".into(), Ok(data), cx);
            assert!(panel.image_preview.is_some());
            assert!(matches!(&panel.items[0], Item::Image(image) if image.preview.is_some()));
        });
    }

    #[gpui::test]
    #[ignore = "requires isolated JCODE_HISTORY_API and generated session_bounded_fixture"]
    fn large_generated_session_through_sdk_and_panel(cx: &mut gpui::TestAppContext) {
        let socket = std::env::var("JCODE_HISTORY_API").unwrap();
        let id = "session_bounded_fixture";
        let client = jcode_sdk::JcodeClient::connect(jcode_sdk::ConnectOptions {
            socket_path: Some(socket.into()),
            client_name: "jcode-desktop-bounded-test".into(),
            request_timeout: Some(std::time::Duration::from_secs(120)),
            ensure_runtime: false,
            ..Default::default()
        })
        .unwrap();
        assert!(client.supports("bounded_history_v1"));
        client.attach_session(id).unwrap();
        let first = client.get_history_page(id, None).unwrap();
        let image = first
            .images
            .iter()
            .find(|image| image.data.starts_with("jcode-lazy:"))
            .unwrap();
        let key = image.data.strip_prefix("jcode-lazy:").unwrap();
        assert!(
            client
                .get_history_image(id, key)
                .unwrap()
                .starts_with("iVBORw0KGgo")
        );
        let cursor = first.before.clone().unwrap();
        let (bridge, commands) = crate::harness::spawn_recording();
        let panel = cx.new(|cx| Panel::new(id.into(), None, None, bridge, cx));
        panel.update(cx, |panel, cx| {
            panel.load_bounded_history(first, cx);
            assert!(panel.items.iter().any(
                |item| matches!(item, Item::User(text) if text == "synthetic user prompt 99")
            ));
            assert!(
                panel.items.iter().any(
                    |item| matches!(item, Item::Tool { name, .. } if name == "functions.swarm")
                )
            );
            panel.request_older_history();
        });
        assert!(
            matches!(commands.try_recv(), Ok(Command::GetHistoryPage { before, .. }) if before.as_deref() == Some(cursor.as_str()))
        );
        let second = client.get_history_page(id, Some(cursor)).unwrap();
        assert!(second.before.is_some());
        let old_image = second
            .images
            .iter()
            .find(|image| image.data.starts_with("jcode-lazy:"))
            .expect("older page image must remain lazy");
        assert!(
            client
                .get_history_image(id, old_image.data.strip_prefix("jcode-lazy:").unwrap())
                .unwrap()
                .starts_with("iVBORw0KGgo")
        );
        panel.update(cx, |panel, cx| {
            panel.load_bounded_history_page(Ok(second), cx);
            assert!(panel.items.iter().any(
                |item| matches!(item, Item::User(text) if text == "synthetic user prompt 30")
            ));
            assert!(panel.items.iter().any(
                |item| matches!(item, Item::User(text) if text == "synthetic user prompt 99")
            ));
        });
    }

    #[gpui::test]
    #[ignore = "requires JCODE_HISTORY_API for an isolated daemon with copied session"]
    fn copied_session_through_daemon_sdk_and_panel(cx: &mut gpui::TestAppContext) {
        let socket = std::env::var("JCODE_HISTORY_API").expect("set isolated JCODE_HISTORY_API");
        let id = "session_microbe_1794670947943_2648f3bbec7c7e5e";
        let client = jcode_sdk::JcodeClient::connect(jcode_sdk::ConnectOptions {
            socket_path: Some(socket.into()),
            request_timeout: Some(std::time::Duration::from_secs(120)),
            ensure_runtime: false,
            ..Default::default()
        })
        .unwrap();
        client.attach_session(id).unwrap();
        let (messages, images) = client.get_history_with_images(id).unwrap();
        let panel =
            cx.new(|cx| Panel::new(id.into(), None, None, crate::harness::spawn_inert(), cx));
        panel.update(cx, |panel, cx| panel.load_history(messages, images, cx));
        let full = client.get_compacted_history(id, usize::MAX).unwrap();
        let ApiEvent::CompactedHistory {
            messages,
            images,
            compacted_remaining,
            ..
        } = &full
        else {
            panic!("expected page")
        };
        assert_eq!(*compacted_remaining, 0);
        let (expected, _) = crate::panel::history_items::build(messages.clone(), images.clone());
        panel.update(cx, |panel, cx| panel.load_older_history(Ok(full), cx));
        panel.read_with(cx, |panel, _| {
            assert!(
                panel.items.to_vec() == expected,
                "SDK history and panel differ"
            );
            assert!(
                panel
                    .items
                    .iter()
                    .filter(|item| matches!(item, Item::User(_)))
                    .count()
                    > 100
            );
        });
    }

    #[gpui::test]
    #[ignore = "requires JCODE_HISTORY_SCRATCH pointing at a copied session"]
    fn copied_session_windows_join_without_losing_prompts(cx: &mut gpui::TestAppContext) {
        let path = std::env::var("JCODE_HISTORY_SCRATCH")
            .expect("set JCODE_HISTORY_SCRATCH to a copied session");
        let session: jcode_base::session::Session =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let render = |window| {
            let (messages, images, info) =
                jcode_base::session::render_messages_and_images_with_compacted_history(
                    &session, window,
                );
            let messages: Vec<jcode_sdk::HistoryMessage> = messages
                .into_iter()
                .map(|m| {
                    serde_json::from_value(json!({
                        "role":m.role, "content":m.content, "timestamp_ms":m.timestamp_ms,
                        "response_stats":m.response_stats, "tool":m.tool_data
                    }))
                    .unwrap()
                })
                .collect();
            let images = serde_json::from_value(serde_json::to_value(images).unwrap()).unwrap();
            (messages, images, info.unwrap())
        };
        let panel = cx.new(|cx| {
            Panel::new(
                "copied".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            )
        });
        let (messages, images, _) = render(64);
        panel.update(cx, |panel, cx| panel.load_history(messages, images, cx));
        let (full_messages, full_images, full_info) = render(usize::MAX);
        let (expected, _) =
            crate::panel::history_items::build(full_messages.clone(), full_images.clone());
        for window in [192, usize::MAX] {
            let (messages, images, info) = if window == usize::MAX {
                (
                    full_messages.clone(),
                    full_images.clone(),
                    full_info.clone(),
                )
            } else {
                render(window)
            };
            panel.update(cx, |panel, cx| {
                panel.load_older_history(
                    Ok(ApiEvent::CompactedHistory {
                        session_id: "copied".into(),
                        messages,
                        images,
                        compacted_total: info.total_messages,
                        compacted_visible: info.visible_messages,
                        compacted_remaining: info.remaining_messages,
                        compacted_hidden_prompts: info.hidden_user_prompts,
                    }),
                    cx,
                )
            });
        }
        panel.read_with(cx, |panel, _| {
            assert_eq!(panel.history_paging.as_ref().unwrap().remaining, 0);
            assert!(
                panel.items.to_vec() == expected,
                "paged and full transcripts differ"
            );
        });
    }

    #[gpui::test]
    fn scrolling_to_top_requests_page_and_keeps_anchor(cx: &mut gpui::TestAppContext) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("paging".into(), None, None, bridge, cx));
        let handle = vcx.update(|window, _| window.window_handle());
        vcx.simulate_window_resize(handle, gpui::size(px(600.), px(500.)));
        let mut initial = rows(&[("system", marker())]);
        initial.extend((0..50).map(|i| jcode_sdk::HistoryMessage {
            id: None,
            author: None,
            memory: None,
            attachments: Vec::new(),
            role: "user".into(),
            content: format!("recent {i}"),
            timestamp_ms: None,
            response_stats: None,
            tool: None,
            ask: None,
        }));
        panel.update(vcx, |panel, cx| {
            panel.load_history(initial.clone(), vec![], cx)
        });
        vcx.run_until_parked();
        panel.update(vcx, |panel, cx| {
            panel.stick_to_bottom = false;
            panel.transcript_list.scroll_to(gpui::ListOffset {
                item_ix: 1,
                offset_in_item: px(0.),
            });
            cx.notify();
        });
        vcx.run_until_parked();
        let transcript = vcx
            .debug_bounds("transcript-with-response")
            .or_else(|| vcx.debug_bounds("transcript"))
            .unwrap();
        vcx.simulate_event(gpui::ScrollEvent {
            source: gpui::ScrollSource::Pointer,
            position: transcript.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(300.))),
            modifiers: Default::default(),
            touch_phase: gpui::TouchPhase::Moved,
        });
        vcx.run_until_parked();
        scroll_momentum_tests::settle(vcx);
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::GetCompactedHistory {
                visible_messages: 192,
                ..
            })
        ));
        let before = panel.read_with(vcx, |panel, _| panel.transcript_list.logical_scroll_top());
        let mut expanded = rows(&[("system", marker()), ("user", "old 1"), ("user", "old 2")]);
        expanded.extend(initial.into_iter().skip(1));
        panel.update(vcx, |panel, cx| {
            panel.load_older_history(
                Ok(ApiEvent::CompactedHistory {
                    session_id: "paging".into(),
                    messages: expanded,
                    images: vec![],
                    compacted_total: 2373,
                    compacted_visible: 192,
                    compacted_remaining: 2181,
                    compacted_hidden_prompts: 100,
                }),
                cx,
            )
        });
        let after = panel.read_with(vcx, |panel, _| panel.transcript_list.logical_scroll_top());
        assert_eq!(after.item_ix, before.item_ix + 2);
        assert_eq!(after.offset_in_item, before.offset_in_item);
    }

    #[gpui::test]
    fn page_prepends_old_turns_without_replacing_live_suffix(cx: &mut gpui::TestAppContext) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let panel = cx.new(|cx| Panel::new("paging".into(), None, None, bridge, cx));
        panel.update(cx, |panel, cx| {
            panel.load_history(
                rows(&[
                    ("system", marker()),
                    ("user", "recent"),
                    ("assistant", "answer"),
                    ("compaction", "compacted"),
                    ("user", "current"),
                ]),
                vec![],
                cx,
            );
            panel.items.push(Item::User("live steer".into()));
            panel.request_older_history();
            panel.request_older_history();
        });
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::GetCompactedHistory {
                visible_messages: 192,
                ..
            })
        ));
        assert!(
            commands.try_recv().is_err(),
            "only one page may be in flight"
        );
        let page: ApiEvent = serde_json::from_value(json!({
            "ev":"compacted_history", "session_id":"paging", "compacted_total":2373,
            "compacted_visible":192, "compacted_remaining":2181,
            "messages":[{"role":"system","content":marker()},
                {"role":"user","content":"old"}, {"role":"assistant","content":"older answer"},
                {"role":"user","content":"recent"}, {"role":"assistant","content":"answer"},
                {"role":"compaction","content":"compacted"}, {"role":"user","content":"current"}]
        }))
        .unwrap();
        panel.update(cx, |panel, cx| panel.load_older_history(Ok(page), cx));
        panel.read_with(cx, |panel, _| {
            assert!(matches!(&panel.items[0], Item::User(text) if text == "old"));
            assert!(matches!(panel.items.last(), Some(Item::User(text)) if text == "live steer"));
            assert_eq!(
                panel
                    .items
                    .iter()
                    .filter(|item| matches!(item, Item::User(text) if text == "recent"))
                    .count(),
                1
            );
            assert!(
                panel
                    .items
                    .iter()
                    .position(|item| matches!(item, Item::User(text) if text == "old"))
                    < panel
                        .items
                        .iter()
                        .position(|item| matches!(item, Item::Compaction(_)))
            );
        });
        panel.update(cx, |panel, _| panel.request_older_history());
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::GetCompactedHistory {
                visible_messages: 320,
                ..
            })
        ));
    }

    #[gpui::test]
    fn stale_page_never_splices_unrelated_conversation(cx: &mut gpui::TestAppContext) {
        let panel = cx.new(|cx| {
            Panel::new(
                "paging".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            )
        });
        panel.update(cx, |panel, cx| {
            panel.load_history(rows(&[("system",marker()),("user","recent")]), vec![], cx);
            let page: ApiEvent = serde_json::from_value(json!({"ev":"compacted_history", "session_id":"paging", "compacted_total":2373, "compacted_visible":192, "compacted_remaining":2181, "messages":[{"role":"user","content":"unrelated"}]})).unwrap();
            panel.load_older_history(Ok(page), cx);
            assert_eq!(panel.items.to_vec(), vec![Item::User("recent".into())]);
            assert_eq!(panel.history_paging.as_ref().unwrap().visible, INITIAL_WINDOW);
        });
    }

    #[test]
    fn coalesced_notice_counts_do_not_break_paging_anchors() {
        let anchor = Item::InterruptionNotice {
            notices: 1,
            skipped_tools: 1,
        };
        let grown = Item::InterruptionNotice {
            notices: 4,
            skipped_tools: 4,
        };
        assert!(anchors_match(&anchor, &grown));
    }
}
