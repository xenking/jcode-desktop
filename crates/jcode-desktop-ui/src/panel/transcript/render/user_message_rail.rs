//! Delta-style User Message Rail along the right edge of the transcript.
//!
//! Every user turn is a short dash on a thin rail that spans the transcript
//! viewport just inside the scrollbar. A dash sits where its message sits in
//! the whole conversation, like a mark on a minimap, and a fainter end dash
//! marks the end of the thread. Hovering anywhere on the rail picks the
//! nearest dash, grows it, and shows a preview card to its left. Click jumps to
//! the turn, Cmd/Ctrl+Click bookmarks it and Alt/Option+Scroll steps between
//! markers.
//!
//! The transcript is a variable-height `List`, which reports item bounds only
//! for rows at or below its scroll top. [`MarkerLocations`] remembers every
//! row height the list has measured, so markers keep their place after their
//! rows scroll away. Rows never measured take the average known height.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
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

/// The scrollbar track's inset. Sharing it keeps markers aligned with the thumb.
const TRACK_INSET: f32 = 4.0;
/// Distance from the transcript's right edge to the rail strip: the width of
/// the scrollbar's hit target, so the rail sits just left of it and neither
/// steals the other's pointer.
const RAIL_RIGHT: f32 = 20.0;
const RAIL_WIDTH: f32 = 14.0;
/// Inner right padding of the strip; dashes grow leftwards from here.
const DASH_RIGHT: f32 = 2.0;
const DASH_HEIGHT: f32 = 2.0;
const DASH_IDLE_WIDTH: f32 = 8.0;
const DASH_ACTIVE_WIDTH: f32 = 12.0;
const DASH_HOVER_WIDTH: f32 = 18.0;
const END_DASH_WIDTH: f32 = 4.0;
/// Closest two dash centers may be before they are pushed apart.
const MIN_MARKER_GAP: f32 = 5.0;
/// Height of an overflow chevron band when markers do not all fit.
const OVERFLOW_CONTROL: f32 = 14.0;
const MIN_TRACK: f32 = 48.0;
/// Height assumed for a row before anything in the transcript was measured.
const DEFAULT_ROW_HEIGHT: f32 = 56.0;
/// Rows probed below the scroll top per frame. The list measures roughly one
/// overdraw past the viewport, so this is a bound, not a target.
const MEASURE_LOOKAHEAD: usize = 256;
const CARD_WIDTH: f32 = 300.0;
const CARD_GAP: f32 = 8.0;
const PROMPT_PREVIEW_MAX_CHARS: usize = 280;
const SUMMARY_MAX_CHARS: usize = 220;
/// Touchpad pixels per Alt+scroll marker step.
const PRECISE_STEP_DISTANCE: f32 = 28.0;

/// Per-panel transient state for the rail.
#[derive(Debug, Default)]
pub(super) struct RailState {
    hovered_item: Option<usize>,
    bookmarked_items: HashSet<usize>,
    /// Hover growth per dash, keyed by the user item index.
    motion: HashMap<usize, AnimatedValue>,
    locations: MarkerLocations,
    /// Window bounds of the rail strip as last painted, for pointer math.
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

    pub(super) fn hovered(&self) -> Option<usize> {
        self.hovered_item
    }

    /// Move hover to `item_index`, easing the old dash back and the new one
    /// out over `duration`. Returns whether anything changed.
    pub(super) fn set_hovered(
        &mut self,
        item_index: Option<usize>,
        now: Instant,
        duration: Duration,
    ) -> bool {
        if self.hovered_item == item_index {
            return false;
        }
        let previous = std::mem::replace(&mut self.hovered_item, item_index);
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
        if let Some(new) = item_index {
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

    /// Shared cell the rail's paint fills with its window bounds.
    fn bounds_handle(&self) -> Rc<Cell<Option<Bounds<Pixels>>>> {
        self.bounds.clone()
    }

    fn sync_locations(
        &mut self,
        width: f32,
        fingerprint: u64,
        row_count: usize,
        measured: impl IntoIterator<Item = (usize, f32)>,
    ) {
        self.locations.sync(width, fingerprint, row_count, measured);
    }

    fn row_tops(&self) -> (Vec<f32>, f32) {
        self.locations.row_tops()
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
    fn hover_progress(&mut self, item_index: usize, now: Instant) -> (f32, bool) {
        match self.motion.get_mut(&item_index) {
            Some(value) => (value.sample(now).clamp(0.0, 1.0), value.is_animating()),
            None => (
                if self.hovered_item == Some(item_index) {
                    1.0
                } else {
                    0.0
                },
                false,
            ),
        }
    }

    fn prune_motion(&mut self) {
        let hovered = self.hovered_item;
        self.motion
            .retain(|item, value| value.is_animating() || Some(*item) == hovered);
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

/// Remembered row heights, in transcript content pixels.
#[derive(Debug, Default)]
struct MarkerLocations {
    width: f32,
    fingerprint: u64,
    heights: Vec<Option<f32>>,
}

impl MarkerLocations {
    /// Record freshly measured `(row, height)` pairs. A new viewport width, a
    /// different first row (history paged in above) or fewer rows invalidate
    /// every remembered height, since rows no longer line up with them.
    fn sync(
        &mut self,
        width: f32,
        fingerprint: u64,
        row_count: usize,
        measured: impl IntoIterator<Item = (usize, f32)>,
    ) {
        if (self.width - width).abs() > 0.5
            || self.fingerprint != fingerprint
            || row_count < self.heights.len()
        {
            self.heights.clear();
        }
        self.width = width;
        self.fingerprint = fingerprint;
        self.heights.resize(row_count, None);
        for (row, height) in measured {
            if let Some(slot) = self.heights.get_mut(row) {
                *slot = Some(height.max(0.0));
            }
        }
    }

    fn row_tops(&self) -> (Vec<f32>, f32) {
        row_tops(&self.heights)
    }
}

/// Top offset of every row and the total content height. Unknown rows take
/// the mean of the known ones.
fn row_tops(heights: &[Option<f32>]) -> (Vec<f32>, f32) {
    let (sum, known) = heights
        .iter()
        .flatten()
        .fold((0.0, 0usize), |(sum, known), height| {
            (sum + height, known + 1)
        });
    let fallback = if known > 0 {
        sum / known as f32
    } else {
        DEFAULT_ROW_HEIGHT
    };
    let mut tops = Vec::with_capacity(heights.len());
    let mut y = 0.0;
    for height in heights {
        tops.push(y);
        y += height.unwrap_or(fallback);
    }
    (tops, y)
}

/// Map content offsets onto a `track`-tall rail, returning the marker
/// positions and the end-of-thread position. Content shorter than the track
/// keeps its own scale, so each dash lines up with its message.
fn track_positions(offsets: &[f32], total: f32, track: f32) -> (Vec<f32>, f32) {
    let scale = if total > track && total > 0.0 {
        track / total
    } else {
        1.0
    };
    let place = |offset: f32| (offset * scale).clamp(0.0, track);
    (offsets.iter().map(|&o| place(o)).collect(), place(total))
}

/// Placed rail markers after collision handling.
#[derive(Clone, Debug, PartialEq)]
struct RailLayout {
    /// `(turn index, y)` for each visible marker, top to bottom.
    markers: Vec<(usize, f32)>,
    /// The end-of-thread dash, absent while later turns overflow.
    end: Option<f32>,
    /// Nearest turn hidden above or below the visible window.
    hidden_above: Option<usize>,
    hidden_below: Option<usize>,
}

impl RailLayout {
    /// The y band that hit-tests against markers, excluding overflow controls.
    fn hover_band(&self, track: f32) -> (f32, f32) {
        let top = if self.hidden_above.is_some() {
            OVERFLOW_CONTROL
        } else {
            f32::NEG_INFINITY
        };
        let bottom = if self.hidden_below.is_some() {
            track - OVERFLOW_CONTROL
        } else {
            f32::INFINITY
        };
        (top, bottom)
    }
}

fn fits(count: usize, lo: f32, hi: f32, gap: f32) -> bool {
    count <= 1 || (count - 1) as f32 * gap <= hi - lo + f32::EPSILON
}

/// Push ordered points apart to at least `gap`, inside `lo..=hi`, moving each
/// as little as possible. Requires that they [`fits`].
fn spread(points: &mut [f32], lo: f32, hi: f32, gap: f32) {
    let n = points.len();
    for i in 0..n {
        let min = if i == 0 { lo } else { points[i - 1] + gap };
        points[i] = points[i].max(min);
    }
    for i in (0..n).rev() {
        let max = if i + 1 == n { hi } else { points[i + 1] - gap };
        points[i] = points[i].min(max);
    }
}

/// Resolve marker collisions. When every marker (and the end dash) fits with
/// `gap` spacing they keep their proportional places, nudged apart. Otherwise
/// a window of markers around `active` fills the space between two overflow
/// chevrons.
fn layout_markers(ys: &[f32], end_y: f32, track: f32, gap: f32, active: usize) -> RailLayout {
    let turns = ys.len();
    if turns == 0 {
        return RailLayout {
            markers: Vec::new(),
            end: Some(end_y),
            hidden_above: None,
            hidden_below: None,
        };
    }
    if fits(turns + 1, 0.0, track, gap) {
        let mut points = ys.to_vec();
        points.push(end_y);
        spread(&mut points, 0.0, track, gap);
        let end = points.pop();
        return RailLayout {
            markers: points.into_iter().enumerate().collect(),
            end,
            hidden_above: None,
            hidden_below: None,
        };
    }
    let lo = OVERFLOW_CONTROL;
    let hi = (track - OVERFLOW_CONTROL).max(lo);
    let capacity = (((hi - lo) / gap).floor() as usize + 1).clamp(1, turns);
    let start = active
        .min(turns - 1)
        .saturating_sub(capacity / 2)
        .min(turns - capacity);
    let end = start + capacity;
    let window = &ys[start..end];
    let (first, last) = (window[0], window[capacity - 1]);
    let mut placed: Vec<f32> = if last - first > f32::EPSILON {
        window
            .iter()
            .map(|y| lo + (y - first) / (last - first) * (hi - lo))
            .collect()
    } else if capacity == 1 {
        vec![(lo + hi) / 2.0]
    } else {
        (0..capacity)
            .map(|i| lo + i as f32 * (hi - lo) / (capacity - 1) as f32)
            .collect()
    };
    spread(&mut placed, lo, hi, gap);
    RailLayout {
        markers: (start..end).zip(placed).collect(),
        end: None,
        hidden_above: start.checked_sub(1),
        hidden_below: (end < turns).then_some(end),
    }
}

/// Whether a rail-local `y` lies on the rail, with a little slack at the ends
/// so the first and last dashes stay easy to reach.
fn rail_contains(track: f32, y: f32) -> bool {
    (-TRACK_INSET..=track + TRACK_INSET).contains(&y)
}

/// The turn whose marker is closest to `y`, anywhere along the rail.
fn nearest_marker(markers: &[(usize, f32)], y: f32) -> Option<usize> {
    markers
        .iter()
        .min_by(|a, b| (a.1 - y).abs().total_cmp(&(b.1 - y).abs()))
        .map(|&(turn, _)| turn)
}

/// The marker under a window-space pointer, if the pointer is on the rail.
fn marker_at(
    bounds: Option<Bounds<Pixels>>,
    position: gpui::Point<Pixels>,
    layout: &RailLayout,
    track: f32,
) -> Option<usize> {
    let y = f32::from(position.y - bounds?.top());
    let (top, bottom) = layout.hover_band(track);
    (rail_contains(track, y) && (top..=bottom).contains(&y))
        .then(|| nearest_marker(&layout.markers, y))
        .flatten()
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

/// Identity of the first transcript row, which changes when older history is
/// paged in above everything the rail has measured.
fn rows_fingerprint(rows: &[TranscriptRenderRow], items: &[Item]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let first = rows.first().and_then(|row| match &row.source {
        TranscriptRowSource::Settled(index) => items.get(*index),
        TranscriptRowSource::Owned(item) => Some(item.as_ref()),
        TranscriptRowSource::Group(group) => items.get(group.header()),
    });
    if let Some(item) = first {
        std::mem::discriminant(item).hash(&mut hasher);
        let text = match item {
            Item::User(prompt) => prompt.as_str(),
            _ => item.assistant_text().unwrap_or_default(),
        };
        text.chars().take(64).for_each(|ch| ch.hash(&mut hasher));
    }
    hasher.finish()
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

    /// Remember the heights of rows the list has measured from its scroll
    /// top downwards. Rows above the top keep the heights last seen.
    fn sync_marker_locations(&mut self, rows: &[TranscriptRenderRow]) {
        let list = &self.transcript_list;
        let viewport = list.viewport_bounds();
        let count = list.item_count();
        let top = list.logical_scroll_top().item_ix;
        let limit = viewport.bottom() + viewport.size.height;
        let mut measured = Vec::new();
        for row in top..count.min(top.saturating_add(MEASURE_LOOKAHEAD)) {
            let Some(bounds) = list.bounds_for_item(row) else {
                break;
            };
            measured.push((row, f32::from(bounds.size.height)));
            if bounds.top() > limit {
                break;
            }
        }
        let fingerprint = rows_fingerprint(rows, &self.items);
        self.user_message_rail.sync_locations(
            f32::from(viewport.size.width),
            fingerprint,
            count,
            measured,
        );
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
        let track = f32::from(viewport.size.height) - bottom_inset - TRACK_INSET * 2.0;
        if turns.is_empty() || track < MIN_TRACK {
            self.user_message_rail
                .set_hovered(None, now, Duration::ZERO);
            self.user_message_rail.prune_motion();
            return None;
        }

        self.sync_marker_locations(rows);
        let (tops, total) = self.user_message_rail.row_tops();
        let offsets: Vec<f32> = turns
            .iter()
            .map(|turn| tops.get(turn.row_index).copied().unwrap_or(total))
            .collect();
        let (ys, end_y) = track_positions(&offsets, total, track);
        let scroll_top = self.transcript_list.logical_scroll_top();
        let active =
            active_turn_index(&turns, scroll_top.item_ix, self.stick_to_bottom).unwrap_or(0);
        let at_active_start = !self.stick_to_bottom
            && scroll_top.item_ix == turns[active].row_index
            && scroll_top.offset_in_item <= px(0.5);
        let layout = Rc::new(layout_markers(&ys, end_y, track, MIN_MARKER_GAP, active));

        let hovered = self.user_message_rail.hovered().and_then(|item| {
            layout
                .markers
                .iter()
                .copied()
                .find(|&(turn, _)| turns[turn].item_index == item)
        });
        if hovered.is_none() {
            self.user_message_rail.set_hovered(None, now, duration);
        }

        let turns = Rc::new(turns);
        let mut animating = false;
        let mut dashes = Vec::with_capacity(layout.markers.len());
        for &(turn, y) in &layout.markers {
            let item_index = turns[turn].item_index;
            let (progress, moving) = self.user_message_rail.hover_progress(item_index, now);
            animating |= moving;
            dashes.push(render_message_dash(
                turn,
                y,
                progress,
                turn == active,
                self.user_message_rail.is_bookmarked(item_index),
            ));
        }
        self.user_message_rail.prune_motion();
        if animating {
            window.request_animation_frame();
        }

        let card = hovered.map(|(turn, y)| {
            let item_index = turns[turn].item_index;
            let preview = self.rail_preview(&turns, turn);
            let bookmarked = self.user_message_rail.is_bookmarked(item_index);
            RailCard {
                card: self.render_rail_card(&preview, bookmarked, cx),
                anchor_y: y,
            }
        });

        let bounds_cell = self.user_message_rail.bounds_handle();
        let move_bounds = bounds_cell.clone();
        let click_bounds = bounds_cell.clone();
        let move_layout = layout.clone();
        let click_layout = layout.clone();
        let move_turns = turns.clone();
        let click_turns = turns.clone();
        let wheel_turns = turns.clone();

        let rail = div()
            .id("user-message-rail")
            .debug_selector(|| "user-message-rail".into())
            .absolute()
            .top(px(TRACK_INSET))
            .right(px(RAIL_RIGHT))
            .w(px(RAIL_WIDTH))
            .h(px(track))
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
            .children(layout.end.map(render_end_dash))
            .children(
                layout
                    .hidden_above
                    .map(|turn| self.render_overflow_control(true, turns[turn].row_index, cx)),
            )
            .children(
                layout
                    .hidden_below
                    .map(|turn| self.render_overflow_control(false, turns[turn].row_index, cx)),
            )
            // The rail sits below transcript overlays; the card floats above them.
            .children(card.map(|card| gpui::deferred(card).with_priority(1)))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let target = marker_at(move_bounds.get(), event.position, &move_layout, track)
                    .map(|turn| move_turns[turn].item_index);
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
                let Some(turn) =
                    marker_at(click_bounds.get(), event.position(), &click_layout, track)
                else {
                    return;
                };
                let RailTurn {
                    row_index,
                    item_index,
                } = click_turns[turn];
                if is_bookmark_modifier(event.modifiers()) {
                    this.user_message_rail.toggle_bookmark(item_index);
                    cx.notify();
                } else {
                    this.scroll_to_user_turn(row_index, cx);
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
                    // The rail occludes the transcript's own wheel capture, so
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

    /// A chevron at one end of an overflowing rail that jumps to the nearest
    /// hidden turn beyond it.
    fn render_overflow_control(
        &self,
        above: bool,
        row_index: usize,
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
                this.scroll_to_user_turn(row_index, cx);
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
            .px(px(12.0))
            .py(px(10.0))
            .gap(px(8.0))
            .child(
                div()
                    .debug_selector(|| "user-message-rail-card-prompt".into())
                    .w_full()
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
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(TextSize::XSmall.px())
                    .line_height(px(14.0))
                    .whitespace_nowrap()
                    .children(preview.diff.map(|(added, removed)| {
                        div()
                            .flex()
                            .gap(px(4.0))
                            .font_family(theme.mono_family())
                            .child(div().text_color(theme.OK).child(format!("+{added}")))
                            .child(div().text_color(theme.ERROR).child(format!("−{removed}")))
                    }))
                    .when(preview.diff.is_some() && preview.tool_calls > 0, |el| {
                        el.child(div().text_color(theme.TEXT_FAINT).child("·"))
                    })
                    .when(preview.tool_calls > 0, |el| {
                        el.child(div().text_color(theme.TEXT_FAINT).child(
                            if preview.tool_calls == 1 {
                                "1 tool call".to_owned()
                            } else {
                                format!("{} tool calls", preview.tool_calls)
                            },
                        ))
                    }),
            );
        }

        let meta = div()
            .debug_selector(|| "user-message-rail-card-meta".into())
            .w_full()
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
                    .items_center()
                    .gap(px(5.0))
                    .children(account_icon.map(|icon| {
                        div()
                            .flex_none()
                            .text_size(TextSize::Small.px())
                            .child(icon)
                    }))
                    .when(model.is_some(), |el| {
                        el.child(crate::provider_mark::render(
                            self.provider.as_deref(),
                            model,
                            12.0,
                            theme.TEXT_DIM,
                        ))
                    })
                    .child(div().min_w_0().truncate().child(model_label))
                    .children(effort.and_then(|effort| crate::effort_icon::icon(&effort, 12.0))),
            )
            .children(time.map(|time| div().flex_none().text_color(theme.TEXT_FAINT).child(time)));

        let hint = |keys: &'static str, label: &'static str| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.0))
                .child(KeybindingBadge::new(keys))
                .child(label)
        };
        let hints = div()
            .debug_selector(|| "user-message-rail-card-hints".into())
            .w_full()
            .flex()
            .items_center()
            .gap(px(12.0))
            .text_size(TextSize::XSmall.px())
            .line_height(px(14.0))
            .text_color(theme.TEXT_FAINT)
            .whitespace_nowrap()
            .child(hint(
                bookmark_hint_key(),
                if bookmarked {
                    "click to remove"
                } else {
                    "click to bookmark"
                },
            ))
            .child(hint(step_hint_key(), "scroll by markers"));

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

/// One user turn's dash. Hover `progress` grows it leftwards and brightens it.
fn render_message_dash(
    turn: usize,
    y: f32,
    progress: f32,
    active: bool,
    bookmarked: bool,
) -> AnyElement {
    let theme = Theme::global();
    let base_width = if active {
        DASH_ACTIVE_WIDTH
    } else {
        DASH_IDLE_WIDTH
    };
    let base_alpha = if bookmarked {
        0.8
    } else if active {
        0.7
    } else {
        0.3
    };
    let ink = if bookmarked { Ink::Accent } else { Ink::Text };
    div()
        .debug_selector(move || format!("user-message-rail-marker-{turn}"))
        .absolute()
        .right(px(DASH_RIGHT))
        .top(px(y - DASH_HEIGHT / 2.0))
        .w(px(base_width + (DASH_HOVER_WIDTH - base_width) * progress))
        .h(px(DASH_HEIGHT))
        .rounded(px(DASH_HEIGHT / 2.0))
        .bg(theme.wash(ink, base_alpha + (1.0 - base_alpha) * progress))
        .into_any_element()
}

/// The faint short dash that marks the end of the thread.
fn render_end_dash(y: f32) -> AnyElement {
    div()
        .debug_selector(|| "user-message-rail-end".into())
        .absolute()
        .right(px(DASH_RIGHT))
        .top(px(y - DASH_HEIGHT / 2.0))
        .w(px(END_DASH_WIDTH))
        .h(px(DASH_HEIGHT))
        .rounded(px(DASH_HEIGHT / 2.0))
        .bg(Theme::global().wash(Ink::Text, 0.18))
        .into_any_element()
}

/// Places the hover card left of the rail, centered on its dash and clamped
/// inside the rail's height, which is the visible transcript. The card is laid
/// out at prepaint, so clamping uses its real height.
struct RailCard {
    card: AnyElement,
    anchor_y: f32,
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
        let top = card_top(
            f32::from(bounds.top()),
            f32::from(bounds.size.height),
            self.anchor_y,
            f32::from(card.height),
        );
        let left = bounds.left() - px(CARD_GAP) - card.width;
        self.card.prepaint_at(point(left, px(top)), window, cx);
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

/// Window-space top of a `height`-tall card centered on `anchor_y` within a
/// rail starting at `rail_top`, kept inside the rail when it fits.
fn card_top(rail_top: f32, rail_height: f32, anchor_y: f32, height: f32) -> f32 {
    let centered = rail_top + anchor_y - height / 2.0;
    let max = rail_top + (rail_height - height).max(0.0);
    centered.clamp(rail_top, max)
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

    fn assert_close(actual: &[f32], expected: &[f32]) {
        assert_eq!(actual.len(), expected.len(), "{actual:?} vs {expected:?}");
        for (a, e) in actual.iter().zip(expected) {
            assert!((a - e).abs() < 0.01, "{actual:?} vs {expected:?}");
        }
    }

    fn marker_bounds(vcx: &mut gpui::VisualTestContext, turn: usize) -> Bounds<Pixels> {
        let selector: &'static str =
            Box::leak(format!("user-message-rail-marker-{turn}").into_boxed_str());
        vcx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("marker {turn}"))
    }

    #[gpui::test]
    fn rail_places_markers_by_offset_and_previews_the_hovered_turn(cx: &mut gpui::TestAppContext) {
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
        vcx.simulate_window_resize(handle, size(px(700.), px(520.)));
        panel.update(vcx, |panel, cx| {
            for turn in 0..3 {
                panel
                    .items
                    .push(Item::User(format!("Prompt {turn}").into()));
                for line in 0..40 {
                    panel
                        .items
                        .push(Item::Assistant(format!("Turn {turn} response {line}")));
                }
            }
            cx.notify();
        });
        vcx.run_until_parked();

        let rail = vcx.debug_bounds("user-message-rail").expect("rail");
        let ys: Vec<f32> = (0..3)
            .map(|turn| f32::from(marker_bounds(vcx, turn).center().y - rail.top()))
            .collect();
        let track = f32::from(rail.size.height);
        // Equal turns sit about a third of the rail apart, not in a stack.
        assert!(ys[0] < 4.0, "{ys:?}");
        assert!(
            (ys[1] - track / 3.0).abs() < track * 0.1,
            "{ys:?} / {track}"
        );
        assert!(
            (ys[2] - track * 2.0 / 3.0).abs() < track * 0.1,
            "{ys:?} / {track}"
        );
        let end = vcx.debug_bounds("user-message-rail-end").expect("end dash");
        assert!((f32::from(end.center().y - rail.bottom())).abs() < 2.0);
        // The rail sits just inside the scrollbar, clear of the painted thumb.
        let thumb = vcx.debug_bounds("transcript-scrollbar").expect("scrollbar");
        assert!(rail.right() <= thumb.left(), "{rail:?} {thumb:?}");

        // Hovering between dashes picks the nearest one and shows its card to
        // the left, inside the visible transcript.
        let x = rail.center().x;
        vcx.simulate_mouse_move(
            point(x, rail.top() + px(ys[1] + 12.0)),
            None,
            Modifiers::none(),
        );
        vcx.run_until_parked();
        let rows = panel.read_with(vcx, |panel, _| panel.transcript_render_rows());
        let turns = panel.read_with(vcx, |panel, _| turn_anchors(&rows, &panel.items));
        panel.read_with(vcx, |panel, _| {
            assert_eq!(panel.user_message_rail.hovered(), Some(turns[1].item_index))
        });
        let card = vcx.debug_bounds("user-message-rail-card").expect("card");
        assert!(card.right() <= rail.left(), "{card:?} {rail:?}");
        assert!(card.top() >= rail.top() - px(0.5), "{card:?} {rail:?}");
        assert!(
            card.bottom() <= rail.bottom() + px(0.5),
            "{card:?} {rail:?}"
        );
        assert!(vcx.debug_bounds("user-message-rail-card-hints").is_some());

        // Click jumps to the turn; the bookmark modifier marks it instead.
        vcx.simulate_click(point(x, rail.top() + px(ys[2])), Modifiers::none());
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            assert!(!panel.stick_to_bottom);
            assert_eq!(
                panel.transcript_list.logical_scroll_top().item_ix,
                turns[2].row_index
            );
        });
        let ys: Vec<f32> = (0..3)
            .map(|turn| f32::from(marker_bounds(vcx, turn).center().y - rail.top()))
            .collect();
        vcx.simulate_click(point(x, rail.top() + px(ys[0])), Modifiers::secondary_key());
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            assert!(panel.user_message_rail.is_bookmarked(turns[0].item_index));
            assert_eq!(
                panel.transcript_list.logical_scroll_top().item_ix,
                turns[2].row_index
            );
        });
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
    fn row_tops_fill_unknown_rows_with_the_mean_known_height() {
        let (tops, total) = row_tops(&[Some(10.0), None, Some(30.0), None]);
        assert_close(&tops, &[0.0, 10.0, 30.0, 60.0]);
        assert!((total - 80.0).abs() < 0.01);

        let (tops, total) = row_tops(&[None, None]);
        assert_close(&tops, &[0.0, DEFAULT_ROW_HEIGHT]);
        assert!((total - 2.0 * DEFAULT_ROW_HEIGHT).abs() < 0.01);
    }

    #[test]
    fn marker_locations_survive_appends_and_reset_on_reflow_or_prepend() {
        let mut locations = MarkerLocations::default();
        locations.sync(400.0, 1, 3, [(0, 20.0), (1, 40.0)]);
        // Rows scrolled away keep their heights; new rows append unknown.
        locations.sync(400.0, 1, 5, [(3, 10.0)]);
        assert_eq!(
            locations.heights,
            vec![Some(20.0), Some(40.0), None, Some(10.0), None]
        );
        // A new width reflows every row.
        locations.sync(300.0, 1, 5, [(4, 5.0)]);
        assert_eq!(locations.heights, vec![None, None, None, None, Some(5.0)]);
        locations.sync(300.0, 1, 5, [(0, 5.0)]);
        // History paged in above changes the first row.
        locations.sync(300.0, 2, 6, []);
        assert!(locations.heights.iter().all(Option::is_none));
    }

    #[test]
    fn track_positions_scale_long_content_and_keep_short_content_in_place() {
        let (ys, end) = track_positions(&[0.0, 500.0, 1500.0], 2000.0, 400.0);
        assert_close(&ys, &[0.0, 100.0, 300.0]);
        assert!((end - 400.0).abs() < 0.01);

        // Content shorter than the track is not stretched.
        let (ys, end) = track_positions(&[0.0, 120.0], 200.0, 400.0);
        assert_close(&ys, &[0.0, 120.0]);
        assert!((end - 200.0).abs() < 0.01);
    }

    #[test]
    fn colliding_markers_are_pushed_apart_inside_the_track() {
        let layout = layout_markers(&[10.0, 11.0, 12.0], 100.0, 100.0, 5.0, 0);
        let ys: Vec<f32> = layout.markers.iter().map(|m| m.1).collect();
        assert_close(&ys, &[10.0, 15.0, 20.0]);
        assert_eq!(layout.end, Some(100.0));
        assert_eq!(layout.hidden_above, None);
        assert_eq!(layout.hidden_below, None);

        // Markers crowding the end dash are pushed back up from the bottom.
        let layout = layout_markers(&[98.0, 99.0], 100.0, 100.0, 5.0, 0);
        let ys: Vec<f32> = layout.markers.iter().map(|m| m.1).collect();
        assert_close(&ys, &[90.0, 95.0]);
        assert_eq!(layout.end, Some(100.0));
    }

    #[test]
    fn too_many_markers_show_a_window_around_the_active_turn() {
        let ys: Vec<f32> = (0..40).map(|i| i as f32).collect();
        // 60px track, 5px gap: 32px between the chevrons holds 7 markers.
        let layout = layout_markers(&ys, 60.0, 60.0, 5.0, 20);
        let turns: Vec<usize> = layout.markers.iter().map(|m| m.0).collect();
        assert_eq!(turns, (17..24).collect::<Vec<_>>());
        assert_eq!(layout.hidden_above, Some(16));
        assert_eq!(layout.hidden_below, Some(24));
        assert_eq!(layout.end, None);
        let ys: Vec<f32> = layout.markers.iter().map(|m| m.1).collect();
        assert!((ys[0] - OVERFLOW_CONTROL).abs() < 0.01);
        assert!((ys[6] - (60.0 - OVERFLOW_CONTROL)).abs() < 0.01);
        assert!(ys.windows(2).all(|pair| pair[1] - pair[0] >= 5.0 - 0.01));

        // At the start the window is pinned to the first turn.
        let layout = layout_markers(&ys_of(40), 60.0, 60.0, 5.0, 0);
        assert_eq!(layout.markers.first().map(|m| m.0), Some(0));
        assert_eq!(layout.hidden_above, None);
        assert_eq!(layout.hidden_below, Some(7));
    }

    fn ys_of(count: usize) -> Vec<f32> {
        (0..count).map(|i| i as f32).collect()
    }

    #[test]
    fn hover_picks_the_nearest_marker_anywhere_on_the_rail() {
        let markers = vec![(0, 10.0), (1, 50.0), (2, 90.0)];
        assert_eq!(nearest_marker(&markers, 0.0), Some(0));
        assert_eq!(nearest_marker(&markers, 29.0), Some(0));
        assert_eq!(nearest_marker(&markers, 31.0), Some(1));
        assert_eq!(nearest_marker(&markers, 200.0), Some(2));
        assert_eq!(nearest_marker(&[], 10.0), None);

        assert!(rail_contains(100.0, 0.0));
        assert!(rail_contains(100.0, 103.0));
        assert!(!rail_contains(100.0, 110.0));
        assert!(!rail_contains(100.0, -10.0));

        let layout = RailLayout {
            markers,
            end: Some(100.0),
            hidden_above: None,
            hidden_below: None,
        };
        let bounds = Some(Bounds::new(
            point(px(0.), px(100.)),
            size(px(22.), px(100.)),
        ));
        assert_eq!(
            marker_at(bounds, point(px(5.), px(148.)), &layout, 100.0),
            Some(1)
        );
        assert_eq!(
            marker_at(bounds, point(px(5.), px(250.)), &layout, 100.0),
            None
        );
        assert_eq!(
            marker_at(None, point(px(5.), px(148.)), &layout, 100.0),
            None
        );
    }

    #[test]
    fn overflow_controls_do_not_hover_markers() {
        let layout = RailLayout {
            markers: vec![(3, 20.0), (4, 40.0)],
            end: None,
            hidden_above: Some(2),
            hidden_below: Some(5),
        };
        let bounds = Some(Bounds::new(point(px(0.), px(0.)), size(px(22.), px(60.))));
        assert_eq!(
            marker_at(bounds, point(px(5.), px(5.)), &layout, 60.0),
            None
        );
        assert_eq!(
            marker_at(bounds, point(px(5.), px(55.)), &layout, 60.0),
            None
        );
        assert_eq!(
            marker_at(bounds, point(px(5.), px(25.)), &layout, 60.0),
            Some(3)
        );
    }

    #[test]
    fn hover_card_centers_on_its_dash_and_stays_in_the_viewport() {
        assert!((card_top(100.0, 400.0, 200.0, 100.0) - 250.0).abs() < 0.01);
        assert!((card_top(100.0, 400.0, 10.0, 100.0) - 100.0).abs() < 0.01);
        assert!((card_top(100.0, 400.0, 395.0, 100.0) - 400.0).abs() < 0.01);
        // Taller than the rail: pinned to its top.
        assert!((card_top(100.0, 80.0, 40.0, 100.0) - 100.0).abs() < 0.01);
    }

    #[test]
    fn hover_eases_between_dashes() {
        let mut state = RailState::default();
        let start = Instant::now();
        let duration = Duration::from_millis(100);
        assert!(state.set_hovered(Some(3), start, duration));
        assert!(!state.set_hovered(Some(3), start, duration));
        let (progress, moving) = state.hover_progress(3, start + Duration::from_millis(50));
        assert!(progress > 0.0 && progress < 1.0 && moving);
        assert!(state.set_hovered(Some(7), start + Duration::from_millis(50), duration));
        let end = start + Duration::from_millis(200);
        assert_eq!(state.hover_progress(3, end), (0.0, false));
        assert_eq!(state.hover_progress(7, end), (1.0, false));
        state.prune_motion();
        assert!(!state.motion.contains_key(&3));
        assert!(state.motion.contains_key(&7));

        // Reduced motion snaps.
        assert!(state.set_hovered(Some(9), end, Duration::ZERO));
        assert_eq!(state.hover_progress(7, end), (0.0, false));
        assert_eq!(state.hover_progress(9, end), (1.0, false));
        assert!(state.motion.is_empty());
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
