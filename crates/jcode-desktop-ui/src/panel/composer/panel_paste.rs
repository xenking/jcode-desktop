use super::{Item, Panel, items::UserPaste, markdown};
use crate::theme::Theme;
use gpui::{AnyElement, Context, IntoElement, Rgba, Window, div, prelude::*, px};

impl Panel {
    pub(super) fn render_attached_prompt(
        &self,
        row: usize,
        text: &str,
        background: Rgba,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let prompt = match self.items.get(row)? {
            Item::User(prompt)
            | Item::AgentMessage {
                message: prompt,
                is_prompt: true,
                ..
            } => prompt,
            _ => return None,
        };
        if prompt.pastes().is_empty() {
            return None;
        }
        let mut located: Vec<_> = prompt
            .pastes()
            .iter()
            .enumerate()
            .map(|(slot, paste)| {
                let range = paste.anchor.and_then(|anchor| {
                    let marker = jcode_session_types::paste_marker(anchor);
                    text.find(&marker).map(|start| start..start + marker.len())
                });
                (range, slot, paste)
            })
            .collect();
        located.sort_by_key(|(range, ..)| range.as_ref().map_or(usize::MAX, |range| range.start));
        let prose = |start: usize, end: usize| {
            markdown::render_prompt_with_prefix(
                &text[start..end],
                row,
                &format!("{row}-paste-prose-{start}"),
                &self.transcript_selection,
                window,
                cx,
                self.media_preview_handler(cx),
                background,
            )
        };
        let mut contents = div().flex().flex_col().items_start().min_w_0().gap_1();
        let mut cursor = 0;
        for (range, slot, paste) in located.into_iter().filter(|(range, ..)| range.is_some()) {
            let range = range.expect("positioned attachment");
            if range.start < cursor {
                continue;
            }
            if cursor < range.start {
                contents = contents.child(prose(cursor, range.start));
            }
            contents = contents.child(self.render_paste_pill(row, slot, paste, cx));
            cursor = range.end;
        }
        if cursor < text.len() {
            contents = contents.child(prose(cursor, text.len()));
        }
        for (slot, paste) in prompt.pastes().iter().enumerate() {
            if paste
                .anchor
                .is_none_or(|anchor| !text.contains(&jcode_session_types::paste_marker(anchor)))
            {
                contents = contents.child(self.render_paste_pill(row, slot, paste, cx));
            }
        }
        Some(contents.into_any_element())
    }

    fn sent_prompt_mut(&mut self, row: usize) -> Option<&mut super::items::UserPrompt> {
        match self.items.get_mut(row)? {
            Item::User(prompt)
            | Item::AgentMessage {
                message: prompt,
                is_prompt: true,
                ..
            } => Some(prompt),
            _ => None,
        }
    }

    /// Opens or closes one sent paste and remeasures its row, so the
    /// disclosure takes space instead of drawing over the next message.
    pub(super) fn toggle_sent_paste(&mut self, row: usize, slot: usize) {
        let Some(paste) = self
            .sent_prompt_mut(row)
            .and_then(|prompt| prompt.paste_mut(slot))
        else {
            return;
        };
        paste.expanded = !paste.expanded;
        self.transcript_measurements.note_changed_tool(row);
    }

    /// The first open paste as `(row, slot)`, for fixture control readouts.
    pub(super) fn expanded_paste(&self) -> Option<(usize, usize)> {
        self.items
            .iter()
            .enumerate()
            .filter_map(|(row, item)| match item {
                Item::User(prompt)
                | Item::AgentMessage {
                    message: prompt,
                    is_prompt: true,
                    ..
                } => Some((row, prompt)),
                _ => None,
            })
            .flat_map(|(row, prompt)| {
                prompt
                    .pastes()
                    .iter()
                    .enumerate()
                    .filter(|(_, paste)| paste.expanded)
                    .map(move |(slot, _)| (row, slot))
            })
            .next()
    }

    fn render_paste_pill(
        &self,
        row: usize,
        slot: usize,
        paste: &UserPaste,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = Theme::global();
        let expanded = paste.expanded;
        let label = jcode_session_types::paste_label(
            paste.anchor.unwrap_or((slot + 1) as u32),
            &paste.text,
        );
        let button = crate::keyboard::button(div().id(("sent-paste", row * 100 + slot)))
            .debug_selector(move || format!("sent-paste-{row}-{slot}"))
            .relative()
            .children(crate::fixture_control_targets::marker(
                || format!("sent-paste-{row}-{slot}"),
                || Some(self.session_id.clone()),
            ))
            .rounded_full()
            .px_3()
            .py_1()
            .bg(theme.QUOTE_BG)
            .text_sm()
            .cursor_pointer()
            .child(label)
            .on_click(cx.listener(move |panel, _, _, cx| {
                panel.toggle_sent_paste(row, slot);
                cx.notify();
            }));
        div()
            .flex()
            .flex_col()
            .items_start()
            .min_w_0()
            .max_w_full()
            .gap_1()
            .child(button)
            .when(expanded, |el| {
                el.child(crate::transcript_scroll::vertical(
                    div()
                        .id(("sent-paste-content", row * 100 + slot))
                        .debug_selector(move || format!("sent-paste-content-{row}-{slot}"))
                        .max_h(px(240.))
                        .max_w_full()
                        .rounded_xl()
                        .bg(theme.QUOTE_BG)
                        .p_2()
                        .font_family(theme.FONT_MONO)
                        .text_sm()
                        .child(paste.text.clone()),
                ))
            })
            .into_any_element()
    }
}
