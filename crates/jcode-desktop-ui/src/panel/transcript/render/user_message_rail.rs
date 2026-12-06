//! Delta-style User Message Rail along the right edge of the transcript.
//!
//! Every user turn is a short dash in a compact stack, evenly spaced and
//! vertically centered in the transcript viewport, in the gutter beside the
//! scrollbar. The dash for the turn in view is longer and brighter, and an
//! accent dash closes the stack as the end of the thread. Hovering anywhere on
//! the stack picks the nearest dash, grows it leftwards, and shows a preview
//! card (or, for the end dash, a "Jump to End" tooltip) to its left. Click
//! jumps to the turn, Cmd/Ctrl+Click bookmarks it, and Alt/Option+Scroll steps
//! between markers. When the stack would be too tall, a window of dashes around
//! the turn in view is shown between overflow chevrons.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AvailableSpace, Bounds, ClickEvent, Modifiers, MouseMoveEvent, Pixels,
    ScrollWheelEvent, canvas, div, point, px, size,
};

use crate::components::styles::TextSize;
use crate::components::{Divider, KeybindingBadge, Popover};
use crate::transition::{AnimatedValue, Transition};

use super::*;

/// Distance from the transcript's right edge to the strip. It clears the
/// scrollbar thumb (4px inset, 3px wide); the strip is mounted above the
/// scrollbar's wider invisible hit target so it keeps the pointer over dashes.
const STRIP_RIGHT: f32 = 8.0;
/// Inner right padding of the strip; dashes grow leftwards from here, so their
/// right ends sit 12px from the transcript edge.
const DASH_RIGHT: f32 = 4.0;
const DASH_HEIGHT: f32 = 2.0;
const DASH_IDLE_WIDTH: f32 = 8.0;
const DASH_ACTIVE_WIDTH: f32 = 12.0;
const DASH_HOVER_WIDTH: f32 = 16.0;
const STRIP_WIDTH: f32 = DASH_RIGHT + DASH_HOVER_WIDTH + 4.0;
/// Center-to-center distance between dashes. Each dash owns one pitch of the
/// strip's height, so the strip is exactly as tall as the stack.
const DASH_PITCH: f32 = 10.0;
/// Tallest the stack may grow, as a share of the visible transcript.
const MAX_STACK_FRACTION: f32 = 0.7;
/// Height of an overflow chevron band when dashes do not all fit.
const OVERFLOW_CONTROL: f32 = 14.0;
/// Shortest visible transcript that still shows the rail.
const MIN_VIEWPORT: f32 = 48.0;
const CARD_WIDTH: f32 = 300.0;
const CARD_GAP: f32 = 8.0;
/// Space kept between a card and the transcript viewport's edges.
const CARD_MARGIN: f32 = 4.0;
const HINT_TEXT_SIZE: f32 = 11.0;
const PROMPT_PREVIEW_MAX_CHARS: usize = 280;
const SUMMARY_MAX_CHARS: usize = 220;
/// Touchpad pixels per Alt+scroll marker step.
const PRECISE_STEP_DISTANCE: f32 = 28.0;

/// One dash on the rail: a user turn (by its index among the rail's turns) or
/// the end of the thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Slot {
    Turn(usize),
    End,
}

/// Per-panel transient state for the rail.
#[derive(Debug, Default)]
pub(super) struct RailState {
    hovered: Option<Slot>,
    bookmarked_items: HashSet<usize>,
    /// Hover growth per dash.
    motion: HashMap<Slot, AnimatedValue>,
    /// Window bounds of the strip as last painted, for pointer math.
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    step_accumulator: f32,
    preview: Option<CachedPreview>,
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

    pub(super) fn hovered(&self) -> Option<Slot> {
        self.hovered
    }

    /// Move hover to `slot`, easing the old dash back and the new one out
    /// over `duration`. Returns whether anything changed.
    pub(super) fn set_hovered(
        &mut self,
        slot: Option<Slot>,
        now: Instant,
        duration: Duration,
    ) -> bool {
        if self.hovered == slot {
            return false;
        }
        let previous = std::mem::replace(&mut self.hovered, slot);
        if duration.is_zero() {
            // Reduced motion: dashes snap, so nothing is left in flight.
            self.motion.clear();
            return true;
        }
        if let Some(old) = previous {
            self.motion
                .entry(old)
                .or_insert_with(|| AnimatedValue::new(1.0, duration))
                .set(0.0, now);
        }
        if let Some(new) = slot {
            self.motion
                .entry(new)
                .or_insert_with(|| AnimatedValue::new(0.0, duration))
                .set(1.0, now);
        }
        true
    }

    /// Drop hover and any half-finished Alt+scroll step as the pointer leaves.
    fn leave(&mut self, now: Instant, duration: Duration) -> bool {
        self.step_accumulator = 0.0;
        self.set_hovered(None, now, duration)
    }

    /// Shared cell the strip's paint fills with its window bounds.
    fn bounds_handle(&self) -> Rc<Cell<Option<Bounds<Pixels>>>> {
        self.bounds.clone()
    }

    /// The hovered turn's card contents, rebuilt only when `key` changes.
    fn preview(&mut self, key: PreviewKey, build: impl FnOnce() -> TurnPreview) -> Rc<TurnPreview> {
        match &self.preview {
            Some(cached) if cached.key == key => cached.preview.clone(),
            _ => {
                let preview = Rc::new(build());
                self.preview = Some(CachedPreview {
                    key,
                    preview: preview.clone(),
                });
                preview
            }
        }
    }

    /// Hover growth of one dash in `0.0..=1.0`, and whether it is still moving.
    fn hover_progress(&mut self, slot: Slot, now: Instant) -> (f32, bool) {
        match self.motion.get_mut(&slot) {
            Some(value) => (value.sample(now).clamp(0.0, 1.0), value.is_animating()),
            None => (if self.hovered == Some(slot) { 1.0 } else { 0.0 }, false),
        }
    }

    fn prune_motion(&mut self) {
        let hovered = self.hovered;
        self.motion
            .retain(|slot, value| value.is_animating() || Some(*slot) == hovered);
    }

    /// Alt+wheel input in marker steps: one per notch, or one per
    /// [`PRECISE_STEP_DISTANCE`] of touchpad travel. Wheel up (positive delta)
    /// steps to the previous, older turn.
    fn accumulate_step(&mut self, delta_y: f32, precise: bool) -> i32 {
        if !precise {
            self.step_accumulator = 0.0;
            return if delta_y > 0.0 { -1 } else { 1 };
        }
        if self.step_accumulator.signum() != delta_y.signum() {
            self.step_accumulator = 0.0;
        }
        self.step_accumulator += delta_y;
        if self.step_accumulator.abs() < PRECISE_STEP_DISTANCE {
            return 0;
        }
        let step = if self.step_accumulator > 0.0 { -1 } else { 1 };
        self.step_accumulator = 0.0;
        step
    }
}

/// The dashes shown on the strip, in strip-local coordinates.
#[derive(Clone, Debug, PartialEq)]
struct RailLayout {
    /// `(slot, center y)` for each shown dash, top to bottom.
    slots: Vec<(Slot, f32)>,
    /// Nearest turn hidden above the shown window.
    hidden_above: Option<usize>,
    /// Nearest dash hidden below the shown window.
    hidden_below: Option<Slot>,
    /// Height of the strip: the stack plus any overflow chevrons.
    height: f32,
}

impl RailLayout {
    /// The y band that hit-tests against dashes, excluding overflow chevrons.
    fn hover_band(&self) -> (f32, f32) {
        let top = if self.hidden_above.is_some() {
            OVERFLOW_CONTROL
        } else {
            0.0
        };
        let bottom = if self.hidden_below.is_some() {
            self.height - OVERFLOW_CONTROL
        } else {
            self.height
        };
        (top, bottom)
    }

    fn y_of(&self, slot: Slot) -> Option<f32> {
        self.slots
            .iter()
            .find(|&&(shown, _)| shown == slot)
            .map(|&(_, y)| y)
    }
}

/// Stack `turns` dashes plus the end dash at a fixed pitch. When they would
/// be taller than `max_height`, show a window around `active` between
/// overflow chevrons instead.
fn layout_stack(turns: usize, active: usize, max_height: f32) -> RailLayout {
    let entries = turns + 1;
    let slot = |index: usize| {
        if index < turns {
            Slot::Turn(index)
        } else {
            Slot::End
        }
    };
    let capacity = if entries as f32 * DASH_PITCH <= max_height {
        entries
    } else {
        let room = (max_height - 2.0 * OVERFLOW_CONTROL) / DASH_PITCH;
        (room.floor().max(1.0) as usize).min(entries)
    };
    let start = active
        .min(turns.saturating_sub(1))
        .saturating_sub(capacity / 2)
        .min(entries - capacity);
    let end = start + capacity;
    let hidden_above = start.checked_sub(1);
    let hidden_below = (end < entries).then(|| slot(end));
    let top = if hidden_above.is_some() {
        OVERFLOW_CONTROL
    } else {
        0.0
    };
    let bottom = if hidden_below.is_some() {
        OVERFLOW_CONTROL
    } else {
        0.0
    };
    RailLayout {
        slots: (start..end)
            .map(|index| {
                let y = top + ((index - start) as f32 + 0.5) * DASH_PITCH;
                (slot(index), y)
            })
            .collect(),
        hidden_above,
        hidden_below,
        height: top + capacity as f32 * DASH_PITCH + bottom,
    }
}

/// Top of a `height`-tall strip centered in an `available`-tall viewport.
fn stack_top(available: f32, height: f32) -> f32 {
    ((available - height) / 2.0).max(0.0)
}

/// The dash closest to `y`.
fn nearest_slot(slots: &[(Slot, f32)], y: f32) -> Option<Slot> {
    slots
        .iter()
        .min_by(|a, b| (a.1 - y).abs().total_cmp(&(b.1 - y).abs()))
        .map(|&(slot, _)| slot)
}

/// The dash under a window-space pointer, if the pointer is on the stack.
fn slot_at(
    bounds: Option<Bounds<Pixels>>,
    position: gpui::Point<Pixels>,
    layout: &RailLayout,
) -> Option<Slot> {
    let y = f32::from(position.y - bounds?.top());
    let (top, bottom) = layout.hover_band();
    (top..=bottom)
        .contains(&y)
        .then(|| nearest_slot(&layout.slots, y))
        .flatten()
}

/// How a dash looks at rest: its ink, opacity and width. Hover eases each
/// toward full opacity and [`DASH_HOVER_WIDTH`].
#[derive(Clone, Copy, Debug, PartialEq)]
struct DashLook {
    ink: Ink,
    alpha: f32,
    width: f32,
}

impl DashLook {
    fn of(slot: Slot, active: bool, bookmarked: bool) -> Self {
        match slot {
            Slot::End => Self {
                ink: Ink::Accent,
                alpha: 0.9,
                width: DASH_IDLE_WIDTH,
            },
            Slot::Turn(_) => Self {
                ink: if bookmarked { Ink::Accent } else { Ink::Text },
                alpha: if bookmarked {
                    0.85
                } else if active {
                    0.75
                } else {
                    0.3
                },
                width: if active {
                    DASH_ACTIVE_WIDTH
                } else {
                    DASH_IDLE_WIDTH
                },
            },
        }
    }
}

/// A user turn anchored on the rail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RailTurn {
    pub(super) row_index: usize,
    pub(super) item_index: usize,
}

/// Ordered user turns among the current transcript render rows.
pub(super) fn turn_anchors(rows: &[TranscriptRenderRow], items: &[Item]) -> Vec<RailTurn> {
    rows.iter()
        .enumerate()
        .filter_map(|(row_index, row)| match row.source {
            TranscriptRowSource::Settled(item_index)
                if items
                    .get(item_index)
                    .is_some_and(classify::is_pinnable_prompt) =>
            {
                Some(RailTurn {
                    row_index,
                    item_index,
                })
            }
            _ => None,
        })
        .collect()
}

/// Everything the hover card says about one turn.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct TurnPreview {
    pub(super) prompt: String,
    /// What the turn did: the lead of its final reply, else its latest tool
    /// intent while it is still working.
    pub(super) summary: Option<String>,
    /// Lines added and removed by the turn's file edits.
    pub(super) diff: Option<(usize, usize)>,
    pub(super) tool_calls: usize,
    pub(super) timestamp_ms: Option<i64>,
}

/// What a cached card depends on: the turn, the transcript revision and the
/// length of the live reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PreviewKey {
    item_index: usize,
    revision: u64,
    live_len: usize,
}

#[derive(Debug)]
struct CachedPreview {
    key: PreviewKey,
    preview: Rc<TurnPreview>,
}

/// Build the card contents for the turn starting at `turn_item`, ending
/// before `next_item`. `live_text` is the streaming reply of the latest turn.
pub(super) fn turn_preview(
    items: &[Item],
    turn_item: usize,
    next_item: usize,
    user_times: &HashMap<usize, i64>,
    live_text: Option<&str>,
) -> TurnPreview {
    let prompt = match items.get(turn_item) {
        Some(Item::User(prompt)) => clip_chars(
            &super::voice::tag::strip(prompt.as_str()).0,
            PROMPT_PREVIEW_MAX_CHARS,
        ),
        _ => String::new(),
    };
    let slice = items
        .get(turn_item + 1..next_item.min(items.len()))
        .unwrap_or_default();
    let mut reply = None;
    let mut intent = None;
    let mut tool_calls = 0;
    let mut diff: Option<(usize, usize)> = None;
    let mut stats_time = None;
    for item in slice {
        match item {
            Item::Tool {
                name,
                input,
                output,
                done,
                error,
                ..
            } => {
                tool_calls += 1;
                let summary = tool_row_summary(name, input);
                if !summary.trim().is_empty() {
                    intent = Some(summary);
                }
                if *done
                    && error.is_none()
                    && let Some(preview) = crate::diff_model::from_tool_result(name, input, output)
                {
                    let (added, removed) = preview.counts();
                    let total = diff.get_or_insert((0, 0));
                    total.0 += added;
                    total.1 += removed;
                }
            }
            Item::ResponseStats(stats) => {
                stats_time = stats_time.or(stats.at_ms);
            }
            _ => {
                if let Some(text) = item.assistant_text()
                    && !text.trim().is_empty()
                {
                    reply = Some(text);
                }
            }
        }
    }
    let summary = reply
        .or(live_text.filter(|text| !text.trim().is_empty()))
        .map(summary_snippet)
        .filter(|text| !text.is_empty())
        .or_else(|| intent.map(|intent| clip_chars(&intent, SUMMARY_MAX_CHARS)));
    TurnPreview {
        prompt,
        summary,
        diff: diff.filter(|&(added, removed)| added + removed > 0),
        tool_calls,
        timestamp_ms: user_times.get(&turn_item).copied().or(stats_time),
    }
}

/// The opening paragraph of a reply as plain text, the lead jcode's
/// turn-complete notification uses: skip code blocks, tables and rules, drop
/// list and quote markers and inline emphasis. A leading heading only titles
/// the reply, so it is used only when nothing follows it.
pub(super) fn summary_snippet(text: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut heading = None;
    let mut in_fence = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with("```") {
            if !lines.is_empty() {
                break;
            }
            in_fence = !in_fence;
            continue;
        }
        let structural = in_fence || line.starts_with('|') || line.starts_with("---");
        if line.is_empty() || structural {
            if lines.is_empty() {
                continue;
            }
            break;
        }
        if line.starts_with('#') {
            if !lines.is_empty() {
                break;
            }
            heading.get_or_insert_with(|| plain_line(line.trim_start_matches('#').trim_start()));
            continue;
        }
        let line = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .or_else(|| line.strip_prefix("> "))
            .unwrap_or(line);
        lines.push(plain_line(line));
    }
    let lead = if lines.is_empty() {
        heading.unwrap_or_default()
    } else {
        lines.join(" ")
    };
    clip_chars(&lead, SUMMARY_MAX_CHARS)
}

fn plain_line(line: &str) -> String {
    line.replace("**", "").replace('`', "")
}

/// Collapse whitespace to single spaces and clip to `max_chars` with an
/// ellipsis. Wrapping and line clamping are left to layout.
pub(super) fn clip_chars(text: &str, max_chars: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        return collapsed;
    }
    let mut out: String = collapsed
        .chars()
        .take(max_chars.saturating_sub(1))
        .collect();
    out.truncate(out.trim_end().len());
    out.push('…');
    out
}

/// Determine which turn is currently in view based on scroll position.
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

/// The turn an Alt+scroll `step` lands on. Stepping back from the middle of
/// a turn first returns to that turn's own prompt, like a paragraph motion.
/// `None` when the step would not move.
fn marker_step_target(
    turn_count: usize,
    active: usize,
    at_active_start: bool,
    step: i32,
) -> Option<usize> {
    if step < 0 && !at_active_start && turn_count > 0 {
        return Some(active.min(turn_count - 1));
    }
    step_turn_index(turn_count, active, step).filter(|&target| target != active)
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
        "⌘"
    }
    #[cfg(not(target_os = "macos"))]
    {
        "Ctrl"
    }
}

fn step_hint_key() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "⌥"
    }
    #[cfg(not(target_os = "macos"))]
    {
        "Alt"
    }
}

/// The chat panel's real jump-to-latest binding (`shift-space`, see
/// `panel_shortcuts.rs`); ⌘↓ is taken by pane focus.
fn jump_to_end_key() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "⇧Space"
    }
    #[cfg(not(target_os = "macos"))]
    {
        "Shift+Space"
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

    fn rail_motion_duration(&self, cx: &App) -> Duration {
        if cx.reduce_motion() {
            Duration::ZERO
        } else {
            crate::transition::policy(Transition::Focus).duration
        }
    }

    fn rail_preview(&mut self, turns: &[RailTurn], turn: usize) -> Rc<TurnPreview> {
        let item_index = turns[turn].item_index;
        let next_item = turns
            .get(turn + 1)
            .map_or(self.items.len(), |next| next.item_index);
        let live = (turn + 1 == turns.len()).then_some(self.streaming_text.as_str());
        let key = PreviewKey {
            item_index,
            revision: self.items.revision,
            live_len: live.map_or(0, str::len),
        };
        let (items, user_times) = (&self.items, &self.user_times);
        self.user_message_rail.preview(key, || {
            turn_preview(items, item_index, next_item, user_times, live)
        })
    }

    /// Scroll to a turn's row, or to the end of the thread for `None`.
    fn jump_to_rail_row(&mut self, row_index: Option<usize>, cx: &mut Context<Self>) {
        match row_index {
            Some(row_index) => self.scroll_to_user_turn(row_index, cx),
            None => self.jump_to_latest(cx),
        }
    }

    pub(super) fn render_user_message_rail(
        &mut self,
        rows: &[TranscriptRenderRow],
        bottom_inset: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let now = Instant::now();
        let duration = self.rail_motion_duration(cx);
        let turns = turn_anchors(rows, &self.items);
        let viewport = self.transcript_list.viewport_bounds();
        let available = f32::from(viewport.size.height) - bottom_inset;
        if turns.is_empty() || available < MIN_VIEWPORT {
            self.user_message_rail
                .set_hovered(None, now, Duration::ZERO);
            self.user_message_rail.prune_motion();
            return None;
        }

        let scroll_top = self.transcript_list.logical_scroll_top();
        let active =
            active_turn_index(&turns, scroll_top.item_ix, self.stick_to_bottom).unwrap_or(0);
        let at_active_start = !self.stick_to_bottom
            && scroll_top.item_ix == turns[active].row_index
            && scroll_top.offset_in_item <= px(0.5);
        let layout = Rc::new(layout_stack(
            turns.len(),
            active,
            available * MAX_STACK_FRACTION,
        ));
        let strip_top = stack_top(available, layout.height);

        let hovered = self
            .user_message_rail
            .hovered()
            .and_then(|slot| layout.y_of(slot).map(|y| (slot, y)));
        if hovered.is_none() {
            self.user_message_rail.set_hovered(None, now, duration);
        }

        let turns = Rc::new(turns);
        let mut animating = false;
        let mut dashes = Vec::with_capacity(layout.slots.len());
        for &(slot, y) in &layout.slots {
            let bookmarked = match slot {
                Slot::Turn(turn) => self.user_message_rail.is_bookmarked(turns[turn].item_index),
                Slot::End => false,
            };
            let (progress, moving) = self.user_message_rail.hover_progress(slot, now);
            animating |= moving;
            let look = DashLook::of(slot, slot == Slot::Turn(active), bookmarked);
            dashes.push(render_dash(slot, y, progress, look));
        }
        self.user_message_rail.prune_motion();
        if animating {
            window.request_animation_frame();
        }

        let card = hovered.map(|(slot, y)| {
            let card = match slot {
                Slot::Turn(turn) => {
                    let preview = self.rail_preview(&turns, turn);
                    let bookmarked = self.user_message_rail.is_bookmarked(turns[turn].item_index);
                    self.render_rail_card(&preview, bookmarked, cx)
                }
                Slot::End => render_end_tooltip(),
            };
            RailCard {
                card,
                anchor_y: y,
                viewport: CardViewport {
                    top: -strip_top,
                    bottom: available - strip_top,
                    left: STRIP_WIDTH + STRIP_RIGHT - f32::from(viewport.size.width),
                },
            }
        });

        let row_of = {
            let turns = turns.clone();
            move |slot: Slot| match slot {
                Slot::Turn(turn) => Some(turns[turn].row_index),
                Slot::End => None,
            }
        };
        let bounds_cell = self.user_message_rail.bounds_handle();
        let move_bounds = bounds_cell.clone();
        let click_bounds = bounds_cell.clone();
        let move_layout = layout.clone();
        let click_layout = layout.clone();
        let click_turns = turns.clone();
        let wheel_turns = turns.clone();

        let rail = div()
            .id("user-message-rail")
            .debug_selector(|| "user-message-rail".into())
            .absolute()
            .top(px(strip_top))
            .right(px(STRIP_RIGHT))
            .w(px(STRIP_WIDTH))
            .h(px(layout.height))
            .cursor_pointer()
            .occlude()
            .child(
                canvas(
                    move |bounds, _, _| bounds_cell.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .children(dashes)
            .children(
                layout.hidden_above.map(|turn| {
                    self.render_overflow_control(true, Some(turns[turn].row_index), cx)
                }),
            )
            .children(
                layout
                    .hidden_below
                    .map(|slot| self.render_overflow_control(false, row_of(slot), cx)),
            )
            // The strip sits below transcript overlays; the card floats above them.
            .children(card.map(|card| gpui::deferred(card).with_priority(1)))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let target = slot_at(move_bounds.get(), event.position, &move_layout);
                let duration = this.rail_motion_duration(cx);
                if this
                    .user_message_rail
                    .set_hovered(target, Instant::now(), duration)
                {
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if *hovered {
                    return;
                }
                let duration = this.rail_motion_duration(cx);
                if this.user_message_rail.leave(Instant::now(), duration) {
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                let Some(slot) = slot_at(click_bounds.get(), event.position(), &click_layout)
                else {
                    return;
                };
                match slot {
                    Slot::Turn(turn) if is_bookmark_modifier(event.modifiers()) => {
                        this.user_message_rail
                            .toggle_bookmark(click_turns[turn].item_index);
                        cx.notify();
                    }
                    Slot::Turn(turn) => {
                        this.scroll_to_user_turn(click_turns[turn].row_index, cx);
                    }
                    Slot::End => this.jump_to_latest(cx),
                }
                cx.stop_propagation();
            }))
            .on_scroll_wheel(
                cx.listener(move |this, event: &ScrollWheelEvent, window, cx| {
                    let delta_y = f32::from(event.delta.pixel_delta(window.line_height()).y);
                    if delta_y == 0.0 {
                        return;
                    }
                    if event.modifiers.alt {
                        let step = this
                            .user_message_rail
                            .accumulate_step(delta_y, event.delta.precise());
                        if let Some(target) =
                            marker_step_target(wheel_turns.len(), active, at_active_start, step)
                        {
                            this.scroll_to_user_turn(wheel_turns[target].row_index, cx);
                        }
                        cx.stop_propagation();
                        return;
                    }
                    // The strip occludes the transcript's own wheel capture, so
                    // ordinary scrolling over it is forwarded to the transcript.
                    if this.transcript_list.is_scrollbar_dragging() || this.diff_review.is_some() {
                        return;
                    }
                    if event.delta.precise() {
                        this.glide_transcript_input(-delta_y, true, cx);
                    } else {
                        this.glide_transcript_wheel(-delta_y, cx);
                    }
                    cx.stop_propagation();
                }),
            );
        Some(rail.into_any_element())
    }

    /// A chevron at one end of an overflowing stack that jumps to the nearest
    /// hidden dash beyond it: a turn's row, or the end of the thread for `None`.
    fn render_overflow_control(
        &self,
        above: bool,
        row_index: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::global();
        let id = if above {
            "user-message-rail-more-above"
        } else {
            "user-message-rail-more-below"
        };
        div()
            .id(id)
            .debug_selector(move || id.into())
            .absolute()
            .when(above, |el| el.top_0())
            .when(!above, |el| el.bottom_0())
            .right_0()
            .w_full()
            .h(px(OVERFLOW_CONTROL))
            .flex()
            .items_center()
            .justify_end()
            .pr(px(DASH_RIGHT))
            .text_size(px(9.0))
            .line_height(px(OVERFLOW_CONTROL))
            .text_color(theme.TEXT_FAINT)
            .hover(|el| el.text_color(theme.TEXT))
            .child(if above { "▲" } else { "▼" })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.jump_to_rail_row(row_index, cx);
                cx.stop_propagation();
            }))
            .into_any_element()
    }

    fn render_rail_card(
        &self,
        preview: &TurnPreview,
        bookmarked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::global();
        let time = preview
            .timestamp_ms
            .and_then(|ms| format_turn_time(ms, response_stats::now_ms()));
        let (model_label, effort) = self.composer_identity();
        let model = self.model.as_deref();
        let account_icon = self.serving_account_icon(cx);

        let mut card = Popover::new()
            .w(px(CARD_WIDTH))
            .overflow_hidden()
            .px(px(12.0))
            .py(px(10.0))
            .gap(px(8.0))
            .child(
                div()
                    .debug_selector(|| "user-message-rail-card-prompt".into())
                    .w_full()
                    .min_w_0()
                    .text_size(TextSize::Small.px())
                    .line_height(px(16.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.TEXT)
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(preview.prompt.clone()),
            );

        if let Some(summary) = &preview.summary {
            card = card.child(
                div()
                    .debug_selector(|| "user-message-rail-card-summary".into())
                    .w_full()
                    .min_w_0()
                    .mt(px(-4.0))
                    .text_size(TextSize::Small.px())
                    .line_height(px(16.0))
                    .text_color(theme.TEXT_DIM)
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(summary.clone()),
            );
        }

        if preview.diff.is_some() || preview.tool_calls > 0 {
            card = card.child(
                div()
                    .debug_selector(|| "user-message-rail-card-stats".into())
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(TextSize::XSmall.px())
                    .line_height(px(14.0))
                    .whitespace_nowrap()
                    .children(preview.diff.map(|(added, removed)| {
                        div()
                            .flex()
                            .flex_none()
                            .gap(px(4.0))
                            .font_family(theme.mono_family())
                            .child(div().text_color(theme.OK).child(format!("+{added}")))
                            .child(div().text_color(theme.ERROR).child(format!("−{removed}")))
                    }))
                    .when(preview.diff.is_some() && preview.tool_calls > 0, |el| {
                        el.child(div().flex_none().text_color(theme.TEXT_FAINT).child("·"))
                    })
                    .when(preview.tool_calls > 0, |el| {
                        el.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(theme.TEXT_FAINT)
                                .child(if preview.tool_calls == 1 {
                                    "1 tool call".to_owned()
                                } else {
                                    format!("{} tool calls", preview.tool_calls)
                                }),
                        )
                    }),
            );
        }

        let meta = div()
            .debug_selector(|| "user-message-rail-card-meta".into())
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(TextSize::XSmall.px())
            .line_height(px(14.0))
            .text_color(theme.TEXT_DIM)
            .whitespace_nowrap()
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .items_center()
                    .gap(px(5.0))
                    .children(account_icon.map(|icon| {
                        div()
                            .flex_none()
                            .text_size(TextSize::Small.px())
                            .child(icon)
                    }))
                    .when(model.is_some(), |el| {
                        el.child(div().flex_none().child(crate::provider_mark::render(
                            self.provider.as_deref(),
                            model,
                            12.0,
                            theme.TEXT_DIM,
                        )))
                    })
                    .child(div().min_w_0().truncate().child(model_label))
                    .children(
                        effort
                            .and_then(|effort| crate::effort_icon::icon(&effort, 12.0))
                            .map(|icon| div().flex_none().child(icon)),
                    ),
            )
            .children(time.map(|time| div().flex_none().text_color(theme.TEXT_FAINT).child(time)));

        // One hint per row, so the pair never runs past the card's edge.
        let hint = |selector: &'static str, keys: &'static str, label: &'static str| {
            div()
                .debug_selector(move || selector.into())
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(KeybindingBadge::new(keys))
                .child(div().min_w_0().truncate().child(label))
        };
        let hints = div()
            .debug_selector(|| "user-message-rail-card-hints".into())
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .text_size(px(HINT_TEXT_SIZE))
            .line_height(px(16.0))
            .text_color(theme.TEXT_FAINT)
            .child(hint(
                "user-message-rail-card-hint-bookmark",
                bookmark_hint_key(),
                if bookmarked {
                    "click to remove bookmark"
                } else {
                    "click to bookmark"
                },
            ))
            .child(hint(
                "user-message-rail-card-hint-step",
                step_hint_key(),
                "scroll by markers",
            ));

        div()
            .debug_selector(|| "user-message-rail-card".into())
            .child(
                card.child(Divider::horizontal())
                    .child(meta)
                    .child(Divider::horizontal())
                    .child(hints),
            )
            .into_any_element()
    }
}

/// One dash. Hover `progress` grows it leftwards and brightens it.
fn render_dash(slot: Slot, y: f32, progress: f32, look: DashLook) -> AnyElement {
    div()
        .debug_selector(move || match slot {
            Slot::Turn(turn) => format!("user-message-rail-marker-{turn}"),
            Slot::End => "user-message-rail-end".into(),
        })
        .absolute()
        .right(px(DASH_RIGHT))
        .top(px(y - DASH_HEIGHT / 2.0))
        .w(px(look.width + (DASH_HOVER_WIDTH - look.width) * progress))
        .h(px(DASH_HEIGHT))
        .rounded(px(DASH_HEIGHT / 2.0))
        .bg(Theme::global().wash(look.ink, look.alpha + (1.0 - look.alpha) * progress))
        .into_any_element()
}

/// The end dash's single-row tooltip.
fn render_end_tooltip() -> AnyElement {
    let theme = Theme::global();
    div()
        .debug_selector(|| "user-message-rail-end-tooltip".into())
        .child(
            Popover::new().px(px(8.0)).py(px(4.0)).child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .whitespace_nowrap()
                    .text_size(TextSize::Small.px())
                    .line_height(px(16.0))
                    .text_color(theme.TEXT)
                    .child("Jump to End")
                    .child(KeybindingBadge::new(jump_to_end_key())),
            ),
        )
        .into_any_element()
}

/// Edges of the transcript viewport relative to the strip's origin, which a
/// card must stay inside.
#[derive(Clone, Copy, Debug)]
struct CardViewport {
    top: f32,
    bottom: f32,
    left: f32,
}

/// Places a card left of the strip, centered on its dash and clamped inside
/// the transcript viewport. The card is laid out at prepaint, so clamping
/// uses its real size.
struct RailCard {
    card: AnyElement,
    anchor_y: f32,
    viewport: CardViewport,
}

impl IntoElement for RailCard {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl gpui::Element for RailCard {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, ()) {
        let style = gpui::Style {
            position: gpui::Position::Absolute,
            size: size(relative(1.).into(), relative(1.).into()),
            ..Default::default()
        };
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let card = self.card.layout_as_root(
            size(AvailableSpace::MinContent, AvailableSpace::MinContent),
            window,
            cx,
        );
        let (origin_x, origin_y) = (f32::from(bounds.left()), f32::from(bounds.top()));
        let top = card_top(
            origin_y + self.anchor_y,
            f32::from(card.height),
            origin_y + self.viewport.top + CARD_MARGIN,
            origin_y + self.viewport.bottom - CARD_MARGIN,
        );
        let left = (origin_x - CARD_GAP - f32::from(card.width))
            .max(origin_x + self.viewport.left + CARD_MARGIN);
        self.card.prepaint_at(point(px(left), px(top)), window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.card.paint(window, cx);
    }
}

/// Top of a `height`-tall card centered on `anchor`, kept inside `lo..hi`
/// when it fits and pinned to `lo` when it does not. All in window space.
fn card_top(anchor: f32, height: f32, lo: f32, hi: f32) -> f32 {
    (anchor - height / 2.0).clamp(lo, (hi - height).max(lo))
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

    fn leak(selector: String) -> &'static str {
        Box::leak(selector.into_boxed_str())
    }

    fn marker_bounds(vcx: &mut gpui::VisualTestContext, turn: usize) -> Bounds<Pixels> {
        vcx.debug_bounds(leak(format!("user-message-rail-marker-{turn}")))
            .unwrap_or_else(|| panic!("marker {turn}"))
    }

    /// A panel in a `width`x`height` window holding `turns` user turns, each
    /// followed by `replies` assistant rows.
    fn rail_panel(
        cx: &mut gpui::TestAppContext,
        width: f32,
        height: f32,
        turns: usize,
        replies: usize,
    ) -> (gpui::Entity<Panel>, &mut gpui::VisualTestContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            Panel::new(
                "user-message-rail".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            )
        });
        let handle = vcx.update(|window, _| window.window_handle());
        vcx.simulate_window_resize(handle, size(px(width), px(height)));
        panel.update(vcx, |panel, cx| {
            for turn in 0..turns {
                panel.items.push(Item::User(
                    format!(
                        "Prompt {turn}: {}",
                        "a long prompt that wraps past the card width ".repeat(8)
                    )
                    .into(),
                ));
                for line in 0..replies {
                    panel
                        .items
                        .push(Item::Assistant(format!("Turn {turn} response {line}")));
                }
            }
            cx.notify();
        });
        vcx.run_until_parked();
        (panel, vcx)
    }

    fn assert_inside(inner: Bounds<Pixels>, outer: Bounds<Pixels>, what: &str) {
        let slack = px(0.5);
        assert!(
            inner.left() >= outer.left() - slack
                && inner.right() <= outer.right() + slack
                && inner.top() >= outer.top() - slack
                && inner.bottom() <= outer.bottom() + slack,
            "{what}: {inner:?} not inside {outer:?}"
        );
    }

    #[gpui::test]
    fn rail_stacks_evenly_spaced_dashes_and_previews_the_hovered_turn(
        cx: &mut gpui::TestAppContext,
    ) {
        let (panel, vcx) = rail_panel(cx, 700., 520., 3, 40);

        let rail = vcx.debug_bounds("user-message-rail").expect("rail");
        let dashes: Vec<Bounds<Pixels>> = (0..3).map(|turn| marker_bounds(vcx, turn)).collect();
        let end = vcx.debug_bounds("user-message-rail-end").expect("end dash");
        let centers: Vec<f32> = dashes
            .iter()
            .chain([&end])
            .map(|dash| f32::from(dash.center().y))
            .collect();
        // A compact stack at a constant pitch, not spread over the viewport.
        for pair in centers.windows(2) {
            assert!((pair[1] - pair[0] - DASH_PITCH).abs() < 0.01, "{centers:?}");
        }
        assert!((f32::from(rail.size.height) - 4.0 * DASH_PITCH).abs() < 0.01);
        // Right-aligned 12px inside the transcript edge, beside the scrollbar.
        let thumb = vcx.debug_bounds("transcript-scrollbar").expect("scrollbar");
        assert!(rail.right() <= thumb.left(), "{rail:?} {thumb:?}");
        for dash in dashes.iter().chain([&end]) {
            assert!((f32::from(rail.right() - dash.right()) - DASH_RIGHT).abs() < 0.01);
            assert!((f32::from(dash.size.height) - DASH_HEIGHT).abs() < 0.01);
        }
        // Exactly one dash, the turn in view, is the longer active one.
        let widths: Vec<f32> = dashes.iter().map(|d| f32::from(d.size.width)).collect();
        assert_eq!(
            widths
                .iter()
                .filter(|&&w| (w - DASH_ACTIVE_WIDTH).abs() < 0.01)
                .count(),
            1,
            "{widths:?}"
        );
        assert!(
            widths
                .iter()
                .all(|&w| w == DASH_IDLE_WIDTH || w == DASH_ACTIVE_WIDTH)
        );
        assert!((f32::from(end.size.width) - DASH_IDLE_WIDTH).abs() < 0.01);
        // Vertically centered in the visible transcript.
        let viewport = panel.read_with(vcx, |panel, _| panel.transcript_list.viewport_bounds());
        assert!(rail.top() > viewport.top() + viewport.size.height * 0.15);
        assert!(rail.bottom() < viewport.bottom());

        // Hovering between dashes picks the nearest one and shows its card to
        // the left, inside the visible transcript.
        let x = rail.center().x;
        vcx.simulate_mouse_move(
            point(x, dashes[1].center().y + px(3.0)),
            None,
            Modifiers::none(),
        );
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            assert_eq!(panel.user_message_rail.hovered(), Some(Slot::Turn(1)))
        });
        let card = vcx.debug_bounds("user-message-rail-card").expect("card");
        assert!(card.right() <= rail.left(), "{card:?} {rail:?}");
        assert!(
            (f32::from(card.size.width) - CARD_WIDTH).abs() < 0.5,
            "{card:?}"
        );
        assert_inside(card, viewport, "card in viewport");
        // Every row, the two hint rows included, truncates inside the card's
        // padding, and the hints stack instead of sharing one line.
        let content = Bounds::new(
            point(card.left() + px(12.0), card.top()),
            size(card.size.width - px(24.0), card.size.height),
        );
        for selector in [
            "user-message-rail-card-prompt",
            "user-message-rail-card-meta",
            "user-message-rail-card-hints",
            "user-message-rail-card-hint-bookmark",
            "user-message-rail-card-hint-step",
        ] {
            let row = vcx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector}"));
            assert_inside(row, content, selector);
        }
        let bookmark = vcx
            .debug_bounds("user-message-rail-card-hint-bookmark")
            .unwrap();
        let step = vcx
            .debug_bounds("user-message-rail-card-hint-step")
            .unwrap();
        assert!(step.top() >= bookmark.bottom(), "{bookmark:?} {step:?}");

        // The end dash offers a one-row "Jump to End" tooltip centered on it.
        vcx.simulate_mouse_move(point(x, end.center().y), None, Modifiers::none());
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            assert_eq!(panel.user_message_rail.hovered(), Some(Slot::End))
        });
        assert!(vcx.debug_bounds("user-message-rail-card").is_none());
        let tip = vcx
            .debug_bounds("user-message-rail-end-tooltip")
            .expect("end tooltip");
        assert!(tip.right() <= rail.left(), "{tip:?} {rail:?}");
        assert!(f32::from(tip.size.height) < 32.0, "{tip:?}");
        assert!(f32::from((tip.center().y - end.center().y).abs()) < 1.0);

        // Click jumps to the turn; the bookmark modifier marks it instead.
        let rows = panel.read_with(vcx, |panel, _| panel.transcript_render_rows());
        let turns = panel.read_with(vcx, |panel, _| turn_anchors(&rows, &panel.items));
        vcx.simulate_click(point(x, dashes[0].center().y), Modifiers::none());
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            assert!(!panel.stick_to_bottom);
            assert_eq!(
                panel.transcript_list.logical_scroll_top().item_ix,
                turns[0].row_index
            );
        });
        // Fixed pitch: scrolling only moves the active highlight, not the dashes.
        let moved = marker_bounds(vcx, 0);
        assert_eq!(moved.center().y, dashes[0].center().y);
        assert_eq!(moved.right(), dashes[0].right());
        assert!((f32::from(moved.size.width) - DASH_ACTIVE_WIDTH).abs() < 0.01);
        vcx.simulate_click(point(x, dashes[2].center().y), Modifiers::secondary_key());
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            assert!(panel.user_message_rail.is_bookmarked(turns[2].item_index));
            assert_eq!(
                panel.transcript_list.logical_scroll_top().item_ix,
                turns[0].row_index
            );
        });

        // The end dash jumps back to the live end.
        vcx.simulate_click(point(x, end.center().y), Modifiers::none());
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| assert!(panel.stick_to_bottom));
    }

    #[gpui::test]
    fn rail_strip_is_only_as_tall_as_the_stack_and_clear_of_transcript_rows(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_panel, vcx) = rail_panel(cx, 1500., 700., 4, 6);
        let rail = vcx.debug_bounds("user-message-rail").expect("rail");
        assert!((f32::from(rail.size.height) - 5.0 * DASH_PITCH).abs() < 0.01);
        let mut checked = 0;
        for row in 0..40 {
            let Some(bounds) = vcx.debug_bounds(leak(format!("transcript-row-{row}"))) else {
                continue;
            };
            checked += 1;
            assert!(!bounds.intersects(&rail), "row {row}: {bounds:?} {rail:?}");
        }
        assert!(checked > 0);
    }

    #[test]
    fn stack_places_every_dash_at_a_fixed_pitch_when_it_fits() {
        let layout = layout_stack(3, 1, 100.0);
        assert_eq!(
            layout.slots,
            vec![
                (Slot::Turn(0), 5.0),
                (Slot::Turn(1), 15.0),
                (Slot::Turn(2), 25.0),
                (Slot::End, 35.0),
            ]
        );
        assert_eq!(layout.height, 40.0);
        assert_eq!(layout.hidden_above, None);
        assert_eq!(layout.hidden_below, None);
        // Centered in the viewport.
        assert_eq!(stack_top(400.0, layout.height), 180.0);
        assert_eq!(stack_top(30.0, layout.height), 0.0);
    }

    #[test]
    fn too_many_dashes_show_a_window_around_the_active_turn() {
        // 100px: 72px between the chevrons holds 7 dashes.
        let layout = layout_stack(40, 20, 100.0);
        let shown: Vec<Slot> = layout.slots.iter().map(|s| s.0).collect();
        assert_eq!(shown, (17..24).map(Slot::Turn).collect::<Vec<_>>());
        assert_eq!(layout.hidden_above, Some(16));
        assert_eq!(layout.hidden_below, Some(Slot::Turn(24)));
        assert_eq!(layout.slots[0].1, OVERFLOW_CONTROL + DASH_PITCH / 2.0);
        assert!(layout.height <= 100.0);
        assert!(
            layout
                .slots
                .windows(2)
                .all(|pair| (pair[1].1 - pair[0].1 - DASH_PITCH).abs() < 0.01)
        );

        // At the start the window is pinned to the first turn.
        let layout = layout_stack(40, 0, 100.0);
        assert_eq!(layout.slots[0], (Slot::Turn(0), DASH_PITCH / 2.0));
        assert_eq!(layout.hidden_above, None);
        assert_eq!(layout.hidden_below, Some(Slot::Turn(7)));

        // At the end the window closes with the end dash.
        let layout = layout_stack(40, 39, 100.0);
        assert_eq!(layout.slots.last().map(|s| s.0), Some(Slot::End));
        assert_eq!(layout.hidden_above, Some(33));
        assert_eq!(layout.hidden_below, None);

        // Just short of it, the bottom chevron leads to the end.
        let layout = layout_stack(40, 36, 100.0);
        assert_eq!(layout.hidden_below, Some(Slot::End));
    }

    #[test]
    fn end_dash_is_accent_and_the_active_turn_is_longer_and_brighter() {
        let end = DashLook::of(Slot::End, false, false);
        assert_eq!(end.ink, Ink::Accent);
        let idle = DashLook::of(Slot::Turn(0), false, false);
        let active = DashLook::of(Slot::Turn(0), true, false);
        assert_eq!(idle.ink, Ink::Text);
        assert!(active.width > idle.width && active.alpha > idle.alpha);
        assert_eq!(active.width, DASH_ACTIVE_WIDTH);
        assert_eq!(
            DashLook::of(Slot::Turn(0), false, true).ink,
            Ink::Accent,
            "bookmarks use the accent"
        );
    }

    #[test]
    fn hover_picks_the_nearest_dash_on_the_stack() {
        let layout = layout_stack(3, 0, 100.0);
        assert_eq!(nearest_slot(&layout.slots, 0.0), Some(Slot::Turn(0)));
        assert_eq!(nearest_slot(&layout.slots, 9.0), Some(Slot::Turn(0)));
        assert_eq!(nearest_slot(&layout.slots, 11.0), Some(Slot::Turn(1)));
        assert_eq!(nearest_slot(&layout.slots, 39.0), Some(Slot::End));
        assert_eq!(nearest_slot(&[], 10.0), None);

        let bounds = Some(Bounds::new(point(px(0.), px(100.)), size(px(24.), px(40.))));
        assert_eq!(
            slot_at(bounds, point(px(5.), px(116.)), &layout),
            Some(Slot::Turn(1))
        );
        assert_eq!(slot_at(bounds, point(px(5.), px(150.)), &layout), None);
        assert_eq!(slot_at(None, point(px(5.), px(116.)), &layout), None);
    }

    #[test]
    fn overflow_chevrons_do_not_hover_dashes() {
        let layout = layout_stack(40, 20, 100.0);
        let bounds = Some(Bounds::new(
            point(px(0.), px(0.)),
            size(px(24.), px(layout.height)),
        ));
        assert_eq!(slot_at(bounds, point(px(5.), px(5.)), &layout), None);
        assert_eq!(
            slot_at(bounds, point(px(5.), px(layout.height - 5.0)), &layout),
            None
        );
        assert_eq!(
            slot_at(bounds, point(px(5.), px(20.)), &layout),
            Some(Slot::Turn(17))
        );
    }

    #[test]
    fn hover_card_centers_on_its_dash_and_stays_in_the_viewport() {
        assert_eq!(card_top(300.0, 100.0, 100.0, 500.0), 250.0);
        assert_eq!(card_top(110.0, 100.0, 100.0, 500.0), 100.0);
        assert_eq!(card_top(495.0, 100.0, 100.0, 500.0), 400.0);
        // Taller than the viewport: pinned to its top.
        assert_eq!(card_top(140.0, 100.0, 100.0, 180.0), 100.0);
    }

    #[test]
    fn hover_eases_between_dashes() {
        let mut state = RailState::default();
        let start = Instant::now();
        let duration = Duration::from_millis(100);
        let (three, seven) = (Slot::Turn(3), Slot::Turn(7));
        assert!(state.set_hovered(Some(three), start, duration));
        assert!(!state.set_hovered(Some(three), start, duration));
        let (progress, moving) = state.hover_progress(three, start + Duration::from_millis(50));
        assert!(progress > 0.0 && progress < 1.0 && moving);
        assert!(state.set_hovered(Some(seven), start + Duration::from_millis(50), duration));
        let end = start + Duration::from_millis(200);
        assert_eq!(state.hover_progress(three, end), (0.0, false));
        assert_eq!(state.hover_progress(seven, end), (1.0, false));
        state.prune_motion();
        assert!(!state.motion.contains_key(&three));
        assert!(state.motion.contains_key(&seven));

        // Reduced motion snaps.
        assert!(state.set_hovered(Some(Slot::End), end, Duration::ZERO));
        assert_eq!(state.hover_progress(seven, end), (0.0, false));
        assert_eq!(state.hover_progress(Slot::End, end), (1.0, false));
        assert!(state.motion.is_empty());
    }

    #[test]
    fn turn_anchors_skip_non_prompt_user_items() {
        let items = vec![
            Item::User("First prompt".into()),
            Item::Assistant("First reply".into()),
            Item::User("**Background task** `build` finished".into()),
            Item::User("Second prompt".into()),
        ];
        let rows = settled_rows(&items);
        let turns = turn_anchors(&rows, &items);
        assert_eq!(
            turns,
            vec![
                RailTurn {
                    row_index: 0,
                    item_index: 0
                },
                RailTurn {
                    row_index: 3,
                    item_index: 3
                },
            ]
        );
    }

    #[test]
    fn turn_preview_summarizes_reply_tools_and_time() {
        let items = vec![
            Item::User("First prompt line 1\n\nFirst   prompt line 2".into()),
            Item::Tool {
                call_id: "a".into(),
                name: "read".into(),
                input: r#"{"intent":"Read the notes","path":"notes.md"}"#.into(),
                output: String::new(),
                done: true,
                error: None,
                ask: None,
            },
            Item::Assistant("Draft that gets replaced".into()),
            Item::Assistant(
                "## Done\n\n- Fixed the **rail** `layout`\nand the card.\n\nMore detail".into(),
            ),
            Item::ResponseStats(response_stats::ResponseStats {
                at_ms: Some(1_700_000_000_000),
                ..Default::default()
            }),
            Item::User("Second prompt".into()),
        ];
        let preview = turn_preview(&items, 0, 5, &HashMap::new(), None);
        assert_eq!(preview.prompt, "First prompt line 1 First prompt line 2");
        assert_eq!(
            preview.summary.as_deref(),
            Some("Fixed the rail layout and the card.")
        );
        assert_eq!(preview.tool_calls, 1);
        assert_eq!(preview.diff, None);
        assert_eq!(preview.timestamp_ms, Some(1_700_000_000_000));

        let mut user_times = HashMap::new();
        user_times.insert(5, 1_700_000_120_000);
        let latest = turn_preview(&items, 5, items.len(), &user_times, Some("Streaming now"));
        assert_eq!(latest.summary.as_deref(), Some("Streaming now"));
        assert_eq!(latest.timestamp_ms, Some(1_700_000_120_000));
    }

    #[test]
    fn turn_preview_falls_back_to_the_latest_tool_intent_while_working() {
        let items = vec![
            Item::User("Fix it".into()),
            Item::Tool {
                call_id: "a".into(),
                name: "bash".into(),
                input: r#"{"intent":"Run the tests","command":"cargo test"}"#.into(),
                output: String::new(),
                done: false,
                error: None,
                ask: None,
            },
        ];
        let preview = turn_preview(&items, 0, items.len(), &HashMap::new(), Some("  "));
        assert_eq!(preview.summary.as_deref(), Some("Run the tests"));
    }

    #[test]
    fn turn_preview_counts_lines_changed_by_file_edits() {
        let items = vec![
            Item::User("Edit".into()),
            Item::Tool {
                call_id: "a".into(),
                name: "edit".into(),
                input: r#"{"file_path":"a.rs","old_string":"one\ntwo","new_string":"one\nthree\nfour"}"#
                    .into(),
                output: "Edited a.rs".into(),
                done: true,
                error: None,
                ask: None,
            },
        ];
        let preview = turn_preview(&items, 0, items.len(), &HashMap::new(), None);
        let (added, removed) = preview.diff.expect("edit produces a diff");
        assert!(added >= 2 && removed >= 1, "{added} {removed}");
    }

    #[test]
    fn summary_snippet_takes_the_first_plain_paragraph() {
        assert_eq!(
            summary_snippet(
                "```rust\nfn x() {}\n```\n\n**Fixed** the `bug`.\nTests pass.\n\nLater"
            ),
            "Fixed the bug. Tests pass."
        );
        assert_eq!(summary_snippet("| a | b |\n|---|---|"), "");
        assert_eq!(
            summary_snippet("# Only a title\n\n```\ncode\n```"),
            "Only a title"
        );
        assert_eq!(clip_chars("abcdef", 4), "abc…");
    }

    #[test]
    fn alt_scroll_steps_per_notch_or_per_touchpad_distance() {
        let mut state = RailState::default();
        assert_eq!(state.accumulate_step(3.0, false), -1);
        assert_eq!(state.accumulate_step(-3.0, false), 1);
        assert_eq!(state.accumulate_step(10.0, true), 0);
        assert_eq!(state.accumulate_step(10.0, true), 0);
        assert_eq!(state.accumulate_step(10.0, true), -1);
        // Reversing direction discards travel the other way.
        assert_eq!(state.accumulate_step(20.0, true), 0);
        assert_eq!(state.accumulate_step(-20.0, true), 0);
        assert_eq!(state.accumulate_step(-10.0, true), 1);
    }

    #[test]
    fn alt_scroll_back_first_returns_to_the_current_prompt() {
        assert_eq!(marker_step_target(3, 1, false, -1), Some(1));
        assert_eq!(marker_step_target(3, 1, true, -1), Some(0));
        assert_eq!(marker_step_target(3, 0, true, -1), None);
        assert_eq!(marker_step_target(3, 1, false, 1), Some(2));
        assert_eq!(marker_step_target(3, 2, true, 1), None);
        assert_eq!(marker_step_target(3, 1, true, 0), None);
        assert_eq!(marker_step_target(0, 0, false, -1), None);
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
        assert_eq!(step_turn_index(3, 2, -1), Some(1));
        assert_eq!(step_turn_index(3, 0, -1), Some(0));
        assert_eq!(step_turn_index(3, 0, 1), Some(1));
        assert_eq!(step_turn_index(3, 2, 1), Some(2));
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
        let turns = turn_anchors(&rows, &items);

        assert_eq!(active_turn_index(&turns, 0, false), Some(0));
        assert_eq!(active_turn_index(&turns, 1, false), Some(0));
        assert_eq!(active_turn_index(&turns, 2, false), Some(1));
        assert_eq!(active_turn_index(&turns, 4, false), Some(2));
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
