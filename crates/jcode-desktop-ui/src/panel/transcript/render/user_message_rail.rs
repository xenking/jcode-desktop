//! Delta-style User Message Rail anchored to the right edge of the transcript.
//!
//! Renders one compact horizontal tick per user turn, supports click-to-jump,
//! Cmd/Ctrl+Click bookmarking, Alt/Option+Scroll marker stepping, and a hover
//! preview `Popover` with prompt/response snippets, turn metadata, and hints.

use std::collections::{HashMap, HashSet};

use gpui::{Anchor, ClickEvent, FontWeight, Modifiers, ScrollWheelEvent, div, px};

use crate::components::styles::TextSize;
use crate::components::{Divider, KeybindingBadge, Popover, anchored_popover};

use super::*;

const RAIL_RIGHT_INSET: f32 = 8.0;
const RAIL_TICK_GAP: f32 = 6.0;
const TICK_IDLE_WIDTH: f32 = 10.0;
const TICK_ACTIVE_WIDTH: f32 = 16.0;
const TICK_HEIGHT: f32 = 2.0;
const PREVIEW_CARD_WIDTH: f32 = 300.0;
const PROMPT_PREVIEW_MAX_LINES: usize = 2;
const PROMPT_PREVIEW_MAX_CHARS: usize = 160;
const ASSISTANT_PREVIEW_MAX_LINES: usize = 4;
const ASSISTANT_PREVIEW_MAX_CHARS: usize = 300;

/// Per-panel transient state for the right-edge user message rail.
#[derive(Debug, Default)]
pub(super) struct RailState {
    hovered_item: Option<usize>,
    bookmarked_items: HashSet<usize>,
}

impl RailState {
    pub(super) fn toggle_bookmark(&mut self, item_index: usize) -> bool {
        if self.bookmarked_items.remove(&item_index) {
            false
        } else {
            self.bookmarked_items.insert(item_index);
            true
        }
    }

    pub(super) fn is_bookmarked(&self, item_index: usize) -> bool {
        self.bookmarked_items.contains(&item_index)
    }

    pub(super) fn hovered(&self) -> Option<usize> {
        self.hovered_item
    }

    pub(super) fn set_hovered(&mut self, item_index: Option<usize>) -> bool {
        if self.hovered_item == item_index {
            return false;
        }
        self.hovered_item = item_index;
        true
    }
}

/// Extracted metadata for a single user turn displayed on the rail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RailTurn {
    pub(super) row_index: usize,
    pub(super) item_index: usize,
    pub(super) prompt_preview: String,
    pub(super) assistant_preview: Option<String>,
    pub(super) model: Option<String>,
    pub(super) timestamp_ms: Option<i64>,
}

/// Extract ordered user turns from the current transcript render rows and items.
pub(super) fn extract_turns(
    rows: &[TranscriptRenderRow],
    items: &[Item],
    user_times: &HashMap<usize, i64>,
    model: Option<&str>,
    streaming_text: &str,
) -> Vec<RailTurn> {
    let anchors: Vec<(usize, usize)> = rows
        .iter()
        .enumerate()
        .filter_map(|(row_index, row)| match row.source {
            TranscriptRowSource::Settled(item_index)
                if items
                    .get(item_index)
                    .is_some_and(classify::is_pinnable_prompt) =>
            {
                Some((row_index, item_index))
            }
            _ => None,
        })
        .collect();

    if anchors.is_empty() {
        return Vec::new();
    }

    let model = model
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);

    let mut turns = Vec::with_capacity(anchors.len());
    for (turn_idx, &(row_index, item_index)) in anchors.iter().enumerate() {
        let next_item_index = anchors
            .get(turn_idx + 1)
            .map_or(items.len(), |&(_, next)| next);

        let prompt_raw = match &items[item_index] {
            Item::User(prompt) => super::voice::tag::strip(prompt.as_str()).0,
            _ => std::borrow::Cow::Borrowed(""),
        };
        let prompt_preview = clip_preview(
            &prompt_raw,
            PROMPT_PREVIEW_MAX_LINES,
            PROMPT_PREVIEW_MAX_CHARS,
        );

        let turn_slice = &items[item_index + 1..next_item_index.min(items.len())];
        let mut assistant_chunks = Vec::new();
        let mut stats_timestamp = None;
        for item in turn_slice {
            if let Some(text) = item.assistant_text() {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    assistant_chunks.push(trimmed);
                }
            } else if stats_timestamp.is_none()
                && let Item::ResponseStats(stats) = item
            {
                stats_timestamp = stats.at_ms;
            }
        }

        let is_last_turn = turn_idx + 1 == anchors.len();
        let assistant_preview = if !assistant_chunks.is_empty() {
            Some(clip_preview(
                &assistant_chunks.join("\n"),
                ASSISTANT_PREVIEW_MAX_LINES,
                ASSISTANT_PREVIEW_MAX_CHARS,
            ))
        } else if is_last_turn && !streaming_text.trim().is_empty() {
            Some(clip_preview(
                streaming_text,
                ASSISTANT_PREVIEW_MAX_LINES,
                ASSISTANT_PREVIEW_MAX_CHARS,
            ))
        } else {
            None
        };

        let timestamp_ms = user_times.get(&item_index).copied().or(stats_timestamp);

        turns.push(RailTurn {
            row_index,
            item_index,
            prompt_preview,
            assistant_preview,
            model: model.clone(),
            timestamp_ms,
        });
    }

    turns
}

/// Clip multi-line text to at most `max_lines` non-empty lines and `max_chars`
/// characters, appending an ellipsis when truncated.
pub(super) fn clip_preview(text: &str, max_lines: usize, max_chars: usize) -> String {
    if max_lines == 0 || max_chars == 0 {
        return String::new();
    }
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());

    let mut out = String::new();
    let mut kept_lines = 0;
    let mut truncated = false;

    for line in lines.by_ref() {
        if kept_lines >= max_lines {
            truncated = true;
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
        kept_lines += 1;
    }

    if out.chars().count() > max_chars {
        let cut = out
            .char_indices()
            .nth(max_chars.saturating_sub(1))
            .map_or(out.len(), |(idx, _)| idx);
        let prefix = out[..cut].trim_end();
        out = format!("{prefix}…");
    } else if truncated {
        out.push('…');
    }

    out
}

/// Determine which turn is currently active based on scroll position.
pub(super) fn active_turn_index(
    turns: &[RailTurn],
    top_row: usize,
    stick_to_bottom: bool,
) -> Option<usize> {
    if turns.is_empty() {
        return None;
    }
    if stick_to_bottom {
        return Some(turns.len() - 1);
    }
    let idx = turns.partition_point(|turn| turn.row_index <= top_row);
    Some(idx.saturating_sub(1))
}

/// Step to the previous (`delta < 0`) or next (`delta > 0`) turn index.
pub(super) fn step_turn_index(turn_count: usize, current: usize, delta: i32) -> Option<usize> {
    if turn_count == 0 || delta == 0 {
        return None;
    }
    let clamped = current.min(turn_count - 1);
    if delta < 0 {
        Some(clamped.saturating_sub(1))
    } else {
        Some((clamped + 1).min(turn_count - 1))
    }
}

/// Format a turn timestamp as a compact relative duration or local `HH:MM`.
pub(super) fn format_turn_time(timestamp_ms: i64, now_ms: Option<i64>) -> Option<String> {
    if let Some(now) = now_ms
        && now >= timestamp_ms
    {
        let secs = (now - timestamp_ms) / 1_000;
        return match secs {
            0..60 => Some("just now".to_owned()),
            60..3_600 => Some(format!("{}m ago", secs / 60)),
            3_600..86_400 => Some(format!("{}h ago", secs / 3_600)),
            86_400..604_800 => Some(format!("{}d ago", secs / 86_400)),
            _ => response_stats::clock_label(timestamp_ms),
        };
    }
    response_stats::clock_label(timestamp_ms)
}

fn is_bookmark_modifier(modifiers: Modifiers) -> bool {
    #[cfg(target_os = "macos")]
    {
        modifiers.platform
    }
    #[cfg(not(target_os = "macos"))]
    {
        modifiers.control
    }
}

fn bookmark_hint_key() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "⌘ + click"
    }
    #[cfg(not(target_os = "macos"))]
    {
        "Ctrl + click"
    }
}

fn step_hint_key() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "⌥ + scroll"
    }
    #[cfg(not(target_os = "macos"))]
    {
        "Alt + scroll"
    }
}

impl Panel {
    pub(super) fn scroll_to_user_turn(&mut self, row_index: usize, cx: &mut Context<Self>) {
        if row_index >= self.transcript_list.item_count() {
            return;
        }
        self.cancel_transcript_momentum();
        self.release_startup_preview();
        self.stick_to_bottom = false;
        self.transcript_list.scroll_to(gpui::ListOffset {
            item_ix: row_index,
            offset_in_item: px(0.0),
        });
        cx.notify();
    }

    pub(super) fn render_user_message_rail(
        &self,
        rows: &[TranscriptRenderRow],
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let turns = extract_turns(
            rows,
            &self.items,
            &self.user_times,
            self.model.as_deref(),
            &self.streaming_text,
        );
        if turns.is_empty() {
            return None;
        }

        let top_row = self.transcript_list.logical_scroll_top().item_ix;
        let active_idx = active_turn_index(&turns, top_row, self.stick_to_bottom);
        let hovered_item = self.user_message_rail.hovered();
        let now_ms = response_stats::now_ms();
        let theme = Theme::global();

        let wheel_row_indices: Vec<usize> = turns.iter().map(|turn| turn.row_index).collect();
        let wheel_active_idx = active_idx.unwrap_or(0);

        let mut tick_stack = div()
            .id("user-message-rail-ticks")
            .debug_selector(|| "user-message-rail-ticks".into())
            .flex()
            .flex_col()
            .items_end()
            .gap(px(RAIL_TICK_GAP))
            .py(px(6.0))
            .pl(px(6.0))
            .pr(px(2.0))
            .occlude()
            .on_scroll_wheel(cx.listener(
                move |this, event: &ScrollWheelEvent, window, cx| {
                    let delta_y = f32::from(event.delta.pixel_delta(window.line_height()).y);
                    if delta_y == 0.0 {
                        return;
                    }
                    if event.modifiers.alt {
                        // Wheel up (positive delta_y) steps to previous/older user turn;
                        // wheel down (negative delta_y) steps to next/newer user turn.
                        let step_dir = if delta_y > 0.0 { -1 } else { 1 };
                        if let Some(target_turn) =
                            step_turn_index(wheel_row_indices.len(), wheel_active_idx, step_dir)
                            && let Some(&target_row) = wheel_row_indices.get(target_turn)
                        {
                            this.scroll_to_user_turn(target_row, cx);
                        }
                        cx.stop_propagation();
                        return;
                    }
                    if this.transcript_list.is_scrollbar_dragging() || this.diff_review.is_some() {
                        return;
                    }
                    if event.delta.precise() {
                        this.glide_transcript_input(-delta_y, true, cx);
                    } else {
                        this.glide_transcript_wheel(-delta_y, cx);
                    }
                    cx.stop_propagation();
                },
            ));

        for (idx, turn) in turns.iter().enumerate() {
            let is_active = active_idx == Some(idx);
            let is_hovered = hovered_item == Some(turn.item_index);
            let is_bookmarked = self.user_message_rail.is_bookmarked(turn.item_index);

            let width = if is_active || is_hovered {
                px(TICK_ACTIVE_WIDTH)
            } else {
                px(TICK_IDLE_WIDTH)
            };
            let color = if is_bookmarked {
                theme.ACCENT
            } else if is_active || is_hovered {
                theme.TEXT
            } else {
                theme.wash(Ink::Text, 0.35)
            };

            let item_index = turn.item_index;
            let row_index = turn.row_index;

            let tick_row = div()
                .id(("user-message-rail-tick", item_index))
                .debug_selector(move || format!("user-message-rail-tick-{idx}"))
                .relative()
                .h(px(6.0))
                .min_w(px(TICK_ACTIVE_WIDTH))
                .flex()
                .items_center()
                .justify_end()
                .cursor_pointer()
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    let changed = if *hovered {
                        this.user_message_rail.set_hovered(Some(item_index))
                    } else if this.user_message_rail.hovered() == Some(item_index) {
                        this.user_message_rail.set_hovered(None)
                    } else {
                        false
                    };
                    if changed {
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    if is_bookmark_modifier(event.modifiers()) {
                        this.user_message_rail.toggle_bookmark(item_index);
                        cx.notify();
                    } else {
                        this.scroll_to_user_turn(row_index, cx);
                    }
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .w(width)
                        .h(px(TICK_HEIGHT))
                        .rounded_full()
                        .bg(color),
                )
                .when(is_hovered, |el| {
                    el.child(anchored_popover(
                        Anchor::TopRight,
                        None,
                        div()
                            .pr(px(12.0))
                            .child(render_hover_preview_card(turn, is_bookmarked, now_ms)),
                    ))
                });

            tick_stack = tick_stack.child(tick_row);
        }

        Some(
            div()
                .debug_selector(|| "user-message-rail".into())
                .absolute()
                .right(px(RAIL_RIGHT_INSET))
                .top_0()
                .bottom_0()
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(RAIL_TICK_GAP))
                .child(tick_stack)
                .into_any_element(),
        )
    }
}

fn render_hover_preview_card(
    turn: &RailTurn,
    is_bookmarked: bool,
    now_ms: Option<i64>,
) -> impl IntoElement {
    let theme = Theme::global();
    let time_label = turn
        .timestamp_ms
        .and_then(|ms| format_turn_time(ms, now_ms));
    let has_metadata = turn.model.is_some() || time_label.is_some() || is_bookmarked;

    let mut card = Popover::new()
        .w(px(PREVIEW_CARD_WIDTH))
        .p(px(10.0))
        .gap(px(8.0))
        .child(
            div()
                .w_full()
                .text_size(TextSize::Default.px())
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.TEXT)
                .line_height(px(18.0))
                .max_h(px(36.0))
                .overflow_hidden()
                .child(turn.prompt_preview.clone()),
        );

    if let Some(assistant) = &turn.assistant_preview {
        card = card.child(
            div()
                .w_full()
                .text_size(TextSize::Small.px())
                .text_color(theme.TEXT_DIM)
                .line_height(px(16.0))
                .max_h(px(64.0))
                .overflow_hidden()
                .child(assistant.clone()),
        );
    }

    if has_metadata {
        let mut meta_row = div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .text_size(TextSize::XSmall.px());

        let mut left = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .min_w_0()
            .overflow_hidden();
        if let Some(model) = &turn.model {
            left = left.child(
                div()
                    .truncate()
                    .font_family(theme.mono_family())
                    .text_color(theme.TEXT_DIM)
                    .child(model.clone()),
            );
        }
        if is_bookmarked {
            left = left.child(
                div()
                    .flex_none()
                    .text_color(theme.ACCENT)
                    .font_weight(FontWeight::MEDIUM)
                    .child("Bookmarked"),
            );
        }
        meta_row = meta_row.child(left);

        if let Some(time) = time_label {
            meta_row = meta_row.child(
                div()
                    .flex_none()
                    .font_family(theme.mono_family())
                    .text_color(theme.TEXT_FAINT)
                    .child(time),
            );
        }

        card = card.child(Divider::horizontal()).child(meta_row);
    } else {
        card = card.child(Divider::horizontal());
    }

    card.child(Divider::horizontal()).child(
        div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .text_size(TextSize::XSmall.px())
            .text_color(theme.TEXT_FAINT)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(KeybindingBadge::new(bookmark_hint_key()))
                    .child("to bookmark"),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(KeybindingBadge::new(step_hint_key()))
                    .child("by marker"),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settled_rows(items: &[Item]) -> Vec<TranscriptRenderRow> {
        items
            .iter()
            .enumerate()
            .map(|(index, _)| TranscriptRenderRow {
                index,
                source: TranscriptRowSource::Settled(index),
                role: None,
                show_label: false,
            })
            .collect()
    }

    #[test]
    fn extract_turns_skips_non_prompt_user_items_and_collects_previews() {
        let items = vec![
            Item::User("First prompt line 1\nFirst prompt line 2\nFirst prompt line 3".into()),
            Item::Assistant("First reply summary.".into()),
            Item::ResponseStats(response_stats::ResponseStats {
                at_ms: Some(1_700_000_000_000),
                ..Default::default()
            }),
            Item::User("**Background task** `build` finished".into()),
            Item::User("Second prompt".into()),
            Item::AssistantOutput {
                text: "Second reply part A".into(),
                phase: AssistantOutputPhase::Update,
                stream_id: None,
            },
            Item::Assistant("Second reply part B".into()),
        ];
        let rows = settled_rows(&items);
        let mut user_times = HashMap::new();
        user_times.insert(4, 1_700_000_120_000);

        let turns = extract_turns(&rows, &items, &user_times, Some("claude-sonnet-4-6"), "");
        assert_eq!(turns.len(), 2);

        assert_eq!(turns[0].row_index, 0);
        assert_eq!(turns[0].item_index, 0);
        assert_eq!(
            turns[0].prompt_preview,
            "First prompt line 1\nFirst prompt line 2…"
        );
        assert_eq!(
            turns[0].assistant_preview.as_deref(),
            Some("First reply summary.")
        );
        assert_eq!(turns[0].timestamp_ms, Some(1_700_000_000_000));
        assert_eq!(turns[0].model.as_deref(), Some("claude-sonnet-4-6"));

        assert_eq!(turns[1].row_index, 4);
        assert_eq!(turns[1].item_index, 4);
        assert_eq!(turns[1].prompt_preview, "Second prompt");
        assert_eq!(
            turns[1].assistant_preview.as_deref(),
            Some("Second reply part A\nSecond reply part B")
        );
        assert_eq!(turns[1].timestamp_ms, Some(1_700_000_120_000));
    }

    #[test]
    fn extract_turns_uses_streaming_text_for_latest_turn_without_settled_reply() {
        let items = vec![Item::User("Explain borrow checker".into())];
        let rows = settled_rows(&items);

        let turns = extract_turns(
            &rows,
            &items,
            &HashMap::new(),
            None,
            "Streaming explanation in progress",
        );
        assert_eq!(turns.len(), 1);
        assert_eq!(
            turns[0].assistant_preview.as_deref(),
            Some("Streaming explanation in progress")
        );
    }

    #[test]
    fn rail_state_toggles_bookmarks_independently() {
        let mut state = RailState::default();
        assert!(!state.is_bookmarked(2));

        assert!(state.toggle_bookmark(2));
        assert!(state.is_bookmarked(2));
        assert!(!state.is_bookmarked(5));

        assert!(state.toggle_bookmark(5));
        assert!(state.is_bookmarked(2));
        assert!(state.is_bookmarked(5));

        assert!(!state.toggle_bookmark(2));
        assert!(!state.is_bookmarked(2));
        assert!(state.is_bookmarked(5));
    }

    #[test]
    fn step_turn_index_moves_between_markers_and_clamps_at_edges() {
        assert_eq!(step_turn_index(0, 0, 1), None);
        assert_eq!(step_turn_index(3, 1, 0), None);

        // Step backwards (previous/older turn)
        assert_eq!(step_turn_index(3, 2, -1), Some(1));
        assert_eq!(step_turn_index(3, 1, -1), Some(0));
        assert_eq!(step_turn_index(3, 0, -1), Some(0));

        // Step forwards (next/newer turn)
        assert_eq!(step_turn_index(3, 0, 1), Some(1));
        assert_eq!(step_turn_index(3, 1, 1), Some(2));
        assert_eq!(step_turn_index(3, 2, 1), Some(2));

        // Out-of-range current index is clamped safely
        assert_eq!(step_turn_index(3, 99, -1), Some(1));
        assert_eq!(step_turn_index(3, 99, 1), Some(2));
    }

    #[test]
    fn active_turn_index_tracks_scroll_position_and_stick_to_bottom() {
        let items = vec![
            Item::User("One".into()),
            Item::Assistant("Reply one".into()),
            Item::User("Two".into()),
            Item::Assistant("Reply two".into()),
            Item::User("Three".into()),
        ];
        let rows = settled_rows(&items);
        let turns = extract_turns(&rows, &items, &HashMap::new(), None, "");

        assert_eq!(active_turn_index(&turns, 0, false), Some(0));
        assert_eq!(active_turn_index(&turns, 1, false), Some(0));
        assert_eq!(active_turn_index(&turns, 2, false), Some(1));
        assert_eq!(active_turn_index(&turns, 3, false), Some(1));
        assert_eq!(active_turn_index(&turns, 4, false), Some(2));
        // When following the live tail, the most recent turn is always active.
        assert_eq!(active_turn_index(&turns, 0, true), Some(2));
        assert_eq!(active_turn_index(&[], 0, true), None);
    }

    #[test]
    fn format_turn_time_formats_relative_durations() {
        let now = 1_700_000_600_000;
        assert_eq!(
            format_turn_time(now - 15_000, Some(now)).as_deref(),
            Some("just now")
        );
        assert_eq!(
            format_turn_time(now - 180_000, Some(now)).as_deref(),
            Some("3m ago")
        );
        assert_eq!(
            format_turn_time(now - 7_200_000, Some(now)).as_deref(),
            Some("2h ago")
        );
        assert_eq!(
            format_turn_time(now - 172_800_000, Some(now)).as_deref(),
            Some("2d ago")
        );
    }
}
