//! Rendering for transcript divider rows.
//!
//! Kept next to [`super::compaction`] rather than in `render_item` so the divider
//! can be reused by the preview, the snapshot and the live transcript without
//! three copies of the rule geometry. Compactions and wake rows share it.

use gpui::prelude::*;

use super::compaction::CompactionRow;
use super::{Context, FontWeight, Item, Theme, Window, div, px, text_selection};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Divider {
    /// `─── compacted · snapcompact · 180k→26k ───`
    Compaction,
    Wake,
    /// `─── switching to gpt-6.2-astra · after this turn ───`
    ModelSwitch,
}

impl Divider {
    fn selector(self) -> &'static str {
        match self {
            Self::Compaction => "compaction-divider",
            Self::Wake => "wake-divider",
            Self::ModelSwitch => "model-switch-divider",
        }
    }

    fn detail_key(self, index: usize) -> String {
        match self {
            Self::Compaction => format!("{index}-compaction-detail"),
            Self::Wake => format!("{index}-wake-detail"),
            Self::ModelSwitch => format!("{index}-model-switch-detail"),
        }
    }
}

struct DividerLine<'a> {
    kind: Divider,
    label: &'a str,
    time: Option<&'a str>,
}

impl super::Panel {
    /// One compaction divider: `─── label ───`, expanded on click.
    pub(super) fn render_compaction_divider(
        &self,
        index: usize,
        row: &CompactionRow,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        self.render_transcript_divider(
            index,
            row,
            DividerLine {
                kind: Divider::Compaction,
                label: row.label(),
                time: None,
            },
            false,
            window,
            cx,
        )
    }

    pub(super) fn render_wake_divider(
        &self,
        index: usize,
        row: &super::compaction::WakeRow,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        self.render_transcript_divider(
            index,
            &row.divider,
            DividerLine {
                kind: Divider::Wake,
                label: row.label(),
                time: row.time.as_deref(),
            },
            false,
            window,
            cx,
        )
    }

    pub(super) fn render_model_switch_divider(
        &self,
        index: usize,
        row: &CompactionRow,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        self.render_transcript_divider(
            index,
            row,
            DividerLine {
                kind: Divider::ModelSwitch,
                label: row.label(),
                time: None,
            },
            false,
            window,
            cx,
        )
    }

    fn render_transcript_divider(
        &self,
        index: usize,
        row: &CompactionRow,
        line: DividerLine<'_>,
        screenshot_mode: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let DividerLine { kind, label, time } = line;
        let theme = Theme::global();
        let running = row.state.is_running();
        let expanded = row.state.is_expanded(screenshot_mode);
        let tone = match kind {
            Divider::Compaction | Divider::ModelSwitch if running => theme.WARN,
            Divider::Compaction | Divider::Wake | Divider::ModelSwitch => theme.TEXT_DIM,
        };
        let rule = div().flex_1().h(px(1.)).bg(theme.PANEL_BORDER);

        let selector = kind.selector();
        let label = label.to_owned();
        let mut line = div()
            .relative()
            .children(crate::fixture_control_targets::marker(
                // Wake rows repeat, so the control addresses each one by index.
                || match kind {
                    Divider::Wake => format!("{selector}:{index}"),
                    _ => selector.into(),
                },
                || Some(self.session_id.clone()),
            ))
            .debug_selector(move || selector.into())
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .py_1()
            .child(rule)
            .child(
                div()
                    .when(kind == Divider::Wake, |label| {
                        label.min_w_0().max_w_full().whitespace_nowrap().truncate()
                    })
                    .when(kind != Divider::Wake, |label| label.flex_none())
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tone)
                    .child(label),
            )
            .when_some(time, |line, time| {
                line.child(
                    div()
                        .flex_none()
                        .text_size(px(10.))
                        .text_color(tone)
                        .child(time.to_owned()),
                )
            });
        if row.has_detail() {
            line = line.child(
                div()
                    .flex_none()
                    .text_size(px(10.))
                    .text_color(theme.TEXT_DIM)
                    .child(if expanded { "▾" } else { "▸" }),
            );
        }
        line = line.child(div().flex_1().h(px(1.)).bg(theme.PANEL_BORDER));

        // Only a divider with a body is clickable, and `id`/`on_click` turn the
        // element stateful, so erase it before wrapping it in the column.
        let line = if row.has_detail() {
            let entity = cx.entity().downgrade();
            crate::keyboard::button(line.id((selector, index)))
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    let _ = entity.update(cx, |panel, cx| {
                        panel.toggle_transcript_divider(index, kind, screenshot_mode);
                        cx.notify();
                    });
                })
                .into_any_element()
        } else {
            line.into_any_element()
        };

        let mut column = div().w_full().flex().flex_col().child(line);
        if expanded && let Some(detail) = row.detail() {
            // Rendered as selectable plain text so the recalled memories can be
            // copied out of the transcript instead of only read.
            column = column.child(div().w_full().px_2().pb_1().child(text_selection::plain(
                self.transcript_selection.clone(),
                kind.detail_key(index),
                detail,
                window,
                cx,
            )));
        }
        column.into_any_element()
    }

    /// Flip a divider between collapsed and expanded.
    pub(crate) fn toggle_compaction_divider(&mut self, index: usize) -> bool {
        self.toggle_transcript_divider(index, Divider::Compaction, false)
    }

    fn toggle_transcript_divider(
        &mut self,
        index: usize,
        kind: Divider,
        screenshot_mode: bool,
    ) -> bool {
        // `items` derefs mutably, which bumps the transcript revision, so the
        // cached transcript documents are rebuilt after a toggle.
        let row = match kind {
            Divider::Wake => {
                let Some(Item::Wake(row)) = self.items.get_mut(index) else {
                    return false;
                };
                &mut row.divider
            }
            Divider::Compaction => {
                let Some(Item::Compaction(row)) = self.items.get_mut(index) else {
                    return false;
                };
                row
            }
            Divider::ModelSwitch => {
                let Some(Item::ModelSwitch(row)) = self.items.get_mut(index) else {
                    return false;
                };
                row
            }
        };
        row.toggle(screenshot_mode)
    }

    /// Insert or refresh the running divider.
    ///
    /// Only one compaction can run at a time, so a repeated start updates the
    /// existing row instead of stacking dividers.
    pub(crate) fn show_compaction_running(&mut self, content: impl Into<String>) {
        let content = content.into();
        let running = CompactionRow::running(content);
        if let Some(existing) = self.items.iter_mut().rev().find_map(|item| match item {
            Item::Compaction(row) if row.state.is_running() => Some(row),
            _ => None,
        }) {
            existing.content = running.content;
            return;
        }
        self.items.push(Item::Compaction(running));
    }

    /// Replace the running divider with the completed one.
    pub(crate) fn finish_compaction_divider(&mut self, content: impl Into<String>) {
        let completed = CompactionRow::complete(content);
        if let Some(existing) = self.items.iter_mut().rev().find_map(|item| match item {
            Item::Compaction(row) if row.state.is_running() => Some(row),
            _ => None,
        }) {
            *existing = completed;
            return;
        }
        // No running row (the compaction started before this client attached):
        // append the finished divider so it is not lost.
        self.items.push(Item::Compaction(completed));
    }

    pub(super) fn fail_compaction(&mut self, message: &str) {
        let error = Item::error(message.into());
        if let Some(running) = self
            .items
            .iter_mut()
            .rev()
            .find(|item| matches!(item, Item::Compaction(row) if row.state.is_running()))
        {
            *running = error;
        } else {
            self.items.push(error);
        }
    }
}
