//! The rules of the transcript's User Message Rail, free of GPUI.
//!
//! The rail stacks one dash per user turn, plus an end dash, at a fixed pitch
//! and centers the stack in the transcript viewport. When the stack would be
//! too tall it shows a window around the turn in view between overflow
//! chevrons. This module decides where each dash sits, which dash a pointer
//! is over, how a dash looks, which turn is in view and where Alt+scroll
//! steps to, and what the hover card says in text. The UI crate paints the
//! result and wires its events. All lengths are logical pixels.

use std::collections::HashSet;

/// Center-to-center distance between dashes. Each dash owns one pitch of the
/// strip's height, so the strip is exactly as tall as the stack.
pub const DASH_PITCH: f32 = 10.0;
/// Height of an overflow chevron band when dashes do not all fit.
pub const OVERFLOW_CONTROL: f32 = 14.0;
/// Width of a dash at rest.
pub const DASH_IDLE_WIDTH: f32 = 8.0;
/// Width of the dash of the turn in view.
pub const DASH_ACTIVE_WIDTH: f32 = 12.0;
/// Width every dash grows to under the pointer.
pub const DASH_HOVER_WIDTH: f32 = 16.0;
/// Tallest the stack may grow, as a share of the visible transcript.
const MAX_STACK_FRACTION: f32 = 0.7;
/// Touchpad pixels per Alt+scroll marker step.
const PRECISE_STEP_DISTANCE: f32 = 28.0;
const PROMPT_PREVIEW_MAX_CHARS: usize = 280;
const SUMMARY_MAX_CHARS: usize = 220;

/// One dash on the rail: a user turn (by its index among the rail's turns) or
/// the end of the thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slot {
    Turn(usize),
    End,
}

/// A user turn anchored on the rail: its transcript render row and its item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RailTurn {
    row: usize,
    item: usize,
}

impl RailTurn {
    pub fn new(row: usize, item: usize) -> Self {
        Self { row, item }
    }

    /// The transcript render row the turn's prompt sits on.
    pub fn row(&self) -> usize {
        self.row
    }

    /// The transcript item of the turn's prompt.
    pub fn item(&self) -> usize {
        self.item
    }
}

/// The turn in view: the last one whose prompt row is at or above `top_row`,
/// or the latest turn while the transcript sticks to its bottom.
pub fn active_turn(turns: &[RailTurn], top_row: usize, stick_to_bottom: bool) -> Option<usize> {
    if turns.is_empty() {
        return None;
    }
    if stick_to_bottom {
        return Some(turns.len() - 1);
    }
    let idx = turns.partition_point(|turn| turn.row <= top_row);
    Some(idx.saturating_sub(1))
}

/// The turn an Alt+scroll `step` lands on from the `active` turn. Stepping
/// back from the middle of a turn first returns to that turn's own prompt,
/// like a paragraph motion. `None` when the step would not move.
pub fn marker_step_target(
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

/// Step to the previous (`delta < 0`) or next (`delta > 0`) turn index.
fn step_turn_index(turn_count: usize, current: usize, delta: i32) -> Option<usize> {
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

/// Every owner turn of a session, in order: the turns of history not paged in
/// yet, known only by count, then the loaded turns. The count is the daemon's
/// prompt offset of the oldest loaded row, so a dash index is the turn's
/// session-wide ordinal and stays stable as pages and live turns arrive.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RailIndex {
    unloaded: usize,
    loaded: Vec<RailTurn>,
}

/// One dash's turn: an ordinal not paged in yet, or a loaded turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RailEntry {
    Unloaded(usize),
    Loaded(RailTurn),
}

impl RailIndex {
    pub fn new(unloaded: usize, loaded: Vec<RailTurn>) -> Self {
        Self { unloaded, loaded }
    }

    pub fn len(&self) -> usize {
        self.unloaded + self.loaded.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn unloaded(&self) -> usize {
        self.unloaded
    }

    pub fn loaded(&self) -> &[RailTurn] {
        &self.loaded
    }

    pub fn entry(&self, ordinal: usize) -> Option<RailEntry> {
        match ordinal.checked_sub(self.unloaded) {
            None => Some(RailEntry::Unloaded(ordinal)),
            Some(local) => self.loaded.get(local).copied().map(RailEntry::Loaded),
        }
    }

    /// The loaded turn at a session-wide `ordinal`, if it is paged in.
    pub fn turn(&self, ordinal: usize) -> Option<RailTurn> {
        match self.entry(ordinal)? {
            RailEntry::Loaded(turn) => Some(turn),
            RailEntry::Unloaded(_) => None,
        }
    }

    /// The ordinal of the turn in view; see [`active_turn`]. Unloaded turns
    /// are above every loaded row, so they are never in view.
    pub fn active(&self, top_row: usize, stick_to_bottom: bool) -> Option<usize> {
        active_turn(&self.loaded, top_row, stick_to_bottom)
            .map(|local| local + self.unloaded)
            .or_else(|| self.unloaded.checked_sub(1))
    }

    /// What to do for a pending jump to `ordinal`. `has_older` says whether
    /// the daemon has another page before the loaded window.
    pub fn jump_step(&self, ordinal: usize, has_older: bool) -> JumpStep {
        match self.entry(ordinal) {
            Some(RailEntry::Loaded(turn)) => JumpStep::Scroll(turn.row()),
            Some(RailEntry::Unloaded(_)) if has_older => JumpStep::LoadOlder,
            // The turn vanished (rewind, edit or a stale count): give up.
            _ => JumpStep::Abandon,
        }
    }
}

/// The next move of a jump to a turn that may not be paged in yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JumpStep {
    Scroll(usize),
    LoadOlder,
    Abandon,
}

/// The dashes shown on the strip, in strip-local coordinates, and where the
/// strip sits in the visible transcript.
#[derive(Clone, Debug, PartialEq)]
pub struct StackLayout {
    /// `(slot, center y)` for each shown dash, top to bottom.
    slots: Vec<(Slot, f32)>,
    /// Nearest turn hidden above the shown window.
    hidden_above: Option<usize>,
    /// Nearest dash hidden below the shown window.
    hidden_below: Option<Slot>,
    /// Height of the strip: the stack plus any overflow chevrons.
    height: f32,
    /// Top of the strip in the `available`-tall visible transcript.
    top: f32,
}

impl StackLayout {
    /// Lay out `turns` dashes and the end dash for an `available`-tall
    /// visible transcript, around the `active` turn, centered vertically.
    pub fn centered(turns: usize, active: usize, available: f32) -> Self {
        let mut layout = Self::stack(turns, active, available * MAX_STACK_FRACTION);
        layout.top = ((available - layout.height) / 2.0).max(0.0);
        layout
    }

    /// Stack `turns` dashes plus the end dash at a fixed pitch. When they
    /// would be taller than `max_height`, show a window around `active`
    /// between overflow chevrons instead.
    fn stack(turns: usize, active: usize, max_height: f32) -> Self {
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
        Self {
            slots: (start..end)
                .map(|index| {
                    let y = top + ((index - start) as f32 + 0.5) * DASH_PITCH;
                    (slot(index), y)
                })
                .collect(),
            hidden_above,
            hidden_below,
            height: top + capacity as f32 * DASH_PITCH + bottom,
            top: 0.0,
        }
    }

    /// `(slot, center y)` for each shown dash, top to bottom.
    pub fn slots(&self) -> &[(Slot, f32)] {
        &self.slots
    }

    /// Nearest turn hidden above the shown window, behind the top chevron.
    pub fn hidden_above(&self) -> Option<usize> {
        self.hidden_above
    }

    /// Nearest dash hidden below the shown window, behind the bottom chevron.
    pub fn hidden_below(&self) -> Option<Slot> {
        self.hidden_below
    }

    /// Height of the strip: the stack plus any overflow chevrons.
    pub fn height(&self) -> f32 {
        self.height
    }

    /// Top of the strip in the visible transcript.
    pub fn top(&self) -> f32 {
        self.top
    }

    /// Center y of `slot`'s dash, if it is shown.
    pub fn y_of(&self, slot: Slot) -> Option<f32> {
        self.slots
            .iter()
            .find(|&&(shown, _)| shown == slot)
            .map(|&(_, y)| y)
    }

    /// The dash nearest a strip-local `y`, if `y` is on the stack and not on
    /// an overflow chevron.
    pub fn slot_at(&self, y: f32) -> Option<Slot> {
        let (top, bottom) = self.hover_band();
        (top..=bottom)
            .contains(&y)
            .then(|| nearest_slot(&self.slots, y))
            .flatten()
    }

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
}

/// The dash closest to `y`.
fn nearest_slot(slots: &[(Slot, f32)], y: f32) -> Option<Slot> {
    slots
        .iter()
        .min_by(|a, b| (a.1 - y).abs().total_cmp(&(b.1 - y).abs()))
        .map(|&(slot, _)| slot)
}

/// How a dash looks: accent or text ink, opacity and width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DashLook {
    accent: bool,
    alpha: f32,
    width: f32,
}

impl DashLook {
    /// The look of `slot`'s dash at hover `progress` in `0.0..=1.0`: its look
    /// at rest, eased toward full opacity and [`DASH_HOVER_WIDTH`].
    pub fn of(slot: Slot, active: bool, bookmarked: bool, progress: f32) -> Self {
        let rest = Self::at_rest(slot, active, bookmarked);
        Self {
            accent: rest.accent,
            alpha: ease(rest.alpha, 1.0, progress),
            width: ease(rest.width, DASH_HOVER_WIDTH, progress),
        }
    }

    fn at_rest(slot: Slot, active: bool, bookmarked: bool) -> Self {
        match slot {
            Slot::End => Self {
                accent: true,
                alpha: 0.9,
                width: DASH_IDLE_WIDTH,
            },
            Slot::Turn(_) => Self {
                accent: bookmarked,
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

    /// Whether the dash uses the accent ink rather than the text ink.
    pub fn accent(&self) -> bool {
        self.accent
    }

    pub fn alpha(&self) -> f32 {
        self.alpha
    }

    pub fn width(&self) -> f32 {
        self.width
    }
}

fn ease(from: f32, to: f32, progress: f32) -> f32 {
    from + (to - from) * progress
}

/// Bookmarked turns, by the transcript item of their prompt.
#[derive(Clone, Debug, Default)]
pub struct TurnBookmarks {
    items: HashSet<usize>,
}

impl TurnBookmarks {
    /// Bookmark the turn at `item`, or remove its bookmark. Returns whether
    /// it is bookmarked now.
    pub fn toggle(&mut self, item: usize) -> bool {
        if self.items.remove(&item) {
            false
        } else {
            self.items.insert(item);
            true
        }
    }

    pub fn contains(&self, item: usize) -> bool {
        self.items.contains(&item)
    }

    /// Forget every bookmark, as when the transcript is cleared.
    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Keep each bookmark on its prompt after `count` transcript items were
    /// inserted at index `at`, as older history is prepended at `0`.
    pub fn insert_items(&mut self, at: usize, count: usize) {
        if count == 0 {
            return;
        }
        self.items = self
            .items
            .drain()
            .map(|item| if item >= at { item + count } else { item })
            .collect();
    }
}

/// Alt+wheel input in marker steps: one per notch, or one per
/// [`PRECISE_STEP_DISTANCE`] of touchpad travel. A fresh accumulator drops
/// half-finished travel.
#[derive(Clone, Copy, Debug, Default)]
pub struct StepAccumulator {
    travel: f32,
}

impl StepAccumulator {
    /// The marker step a wheel `delta_y` makes, `0` while touchpad travel is
    /// still short of a step. Wheel up (positive delta) steps to the previous,
    /// older turn.
    pub fn step(&mut self, delta_y: f32, precise: bool) -> i32 {
        if !precise {
            self.travel = 0.0;
            return if delta_y > 0.0 { -1 } else { 1 };
        }
        if self.travel.signum() != delta_y.signum() {
            self.travel = 0.0;
        }
        self.travel += delta_y;
        if self.travel.abs() < PRECISE_STEP_DISTANCE {
            return 0;
        }
        let step = if self.travel > 0.0 { -1 } else { 1 };
        self.travel = 0.0;
        step
    }
}

/// Top of a `height`-tall hover card centered on `anchor`, kept inside
/// `lo..hi` when it fits and pinned to `lo` when it does not.
pub fn card_top(anchor: f32, height: f32, lo: f32, hi: f32) -> f32 {
    (anchor - height / 2.0).clamp(lo, (hi - height).max(lo))
}

/// A prompt as the hover card shows it: whitespace collapsed and clipped.
pub fn prompt_snippet(prompt: &str) -> String {
    clip_chars(prompt, PROMPT_PREVIEW_MAX_CHARS)
}

/// What a turn did, for the hover card: the lead of its `reply`, else its
/// latest tool `intent` while it is still working.
pub fn turn_summary(reply: Option<&str>, intent: Option<&str>) -> Option<String> {
    reply
        .filter(|text| !text.trim().is_empty())
        .map(summary_snippet)
        .filter(|text| !text.is_empty())
        .or_else(|| intent.map(|intent| clip_chars(intent, SUMMARY_MAX_CHARS)))
}

/// A turn's age as a compact relative duration, up to a week old. `None`
/// for older or future timestamps, which read better as a clock time.
pub fn relative_age(timestamp_ms: i64, now_ms: Option<i64>) -> Option<String> {
    let now = now_ms.filter(|&now| now >= timestamp_ms)?;
    let secs = (now - timestamp_ms) / 1_000;
    match secs {
        0..60 => Some("just now".to_owned()),
        60..3_600 => Some(format!("{}m ago", secs / 60)),
        3_600..86_400 => Some(format!("{}h ago", secs / 3_600)),
        86_400..604_800 => Some(format!("{}d ago", secs / 86_400)),
        _ => None,
    }
}

/// The opening paragraph of a reply as plain text, the lead jcode's
/// turn-complete notification uses: skip code blocks, tables and rules, drop
/// list and quote markers and inline emphasis. A leading heading only titles
/// the reply, so it is used only when nothing follows it.
fn summary_snippet(text: &str) -> String {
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
fn clip_chars(text: &str, max_chars: usize) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_places_every_dash_at_a_fixed_pitch_when_it_fits() {
        let layout = StackLayout::stack(3, 1, 100.0);
        assert_eq!(
            layout.slots(),
            [
                (Slot::Turn(0), 5.0),
                (Slot::Turn(1), 15.0),
                (Slot::Turn(2), 25.0),
                (Slot::End, 35.0),
            ]
        );
        assert_eq!(layout.height(), 40.0);
        assert_eq!(layout.hidden_above(), None);
        assert_eq!(layout.hidden_below(), None);
    }

    #[test]
    fn centered_stack_sits_in_the_middle_of_the_visible_transcript() {
        // 400px: the 40px stack fits under the 280px cap, centered.
        let layout = StackLayout::centered(3, 1, 400.0);
        assert_eq!(layout.height(), 40.0);
        assert_eq!(layout.top(), 180.0);
        // A stack capped at 70% of a short viewport never starts above it.
        let layout = StackLayout::centered(40, 20, 60.0);
        assert!(layout.height() <= 60.0 * MAX_STACK_FRACTION + 0.01);
        assert!(layout.top() >= 0.0);
    }

    #[test]
    fn too_many_dashes_show_a_window_around_the_active_turn() {
        // 100px: 72px between the chevrons holds 7 dashes.
        let layout = StackLayout::stack(40, 20, 100.0);
        let shown: Vec<Slot> = layout.slots().iter().map(|s| s.0).collect();
        assert_eq!(shown, (17..24).map(Slot::Turn).collect::<Vec<_>>());
        assert_eq!(layout.hidden_above(), Some(16));
        assert_eq!(layout.hidden_below(), Some(Slot::Turn(24)));
        assert_eq!(layout.slots()[0].1, OVERFLOW_CONTROL + DASH_PITCH / 2.0);
        assert!(layout.height() <= 100.0);
        assert!(
            layout
                .slots()
                .windows(2)
                .all(|pair| (pair[1].1 - pair[0].1 - DASH_PITCH).abs() < 0.01)
        );

        // At the start the window is pinned to the first turn.
        let layout = StackLayout::stack(40, 0, 100.0);
        assert_eq!(layout.slots()[0], (Slot::Turn(0), DASH_PITCH / 2.0));
        assert_eq!(layout.hidden_above(), None);
        assert_eq!(layout.hidden_below(), Some(Slot::Turn(7)));

        // At the end the window closes with the end dash.
        let layout = StackLayout::stack(40, 39, 100.0);
        assert_eq!(layout.slots().last().map(|s| s.0), Some(Slot::End));
        assert_eq!(layout.hidden_above(), Some(33));
        assert_eq!(layout.hidden_below(), None);

        // Just short of it, the bottom chevron leads to the end.
        let layout = StackLayout::stack(40, 36, 100.0);
        assert_eq!(layout.hidden_below(), Some(Slot::End));
    }

    #[test]
    fn hover_picks_the_nearest_dash_on_the_stack() {
        let layout = StackLayout::stack(3, 0, 100.0);
        assert_eq!(layout.slot_at(0.0), Some(Slot::Turn(0)));
        assert_eq!(layout.slot_at(9.0), Some(Slot::Turn(0)));
        assert_eq!(layout.slot_at(11.0), Some(Slot::Turn(1)));
        assert_eq!(layout.slot_at(16.0), Some(Slot::Turn(1)));
        assert_eq!(layout.slot_at(39.0), Some(Slot::End));
        assert_eq!(layout.slot_at(50.0), None);
        assert_eq!(layout.slot_at(-1.0), None);
        assert_eq!(layout.y_of(Slot::Turn(2)), Some(25.0));
        assert_eq!(layout.y_of(Slot::Turn(3)), None);
    }

    #[test]
    fn overflow_chevrons_do_not_hover_dashes() {
        let layout = StackLayout::stack(40, 20, 100.0);
        assert_eq!(layout.slot_at(5.0), None);
        assert_eq!(layout.slot_at(layout.height() - 5.0), None);
        assert_eq!(layout.slot_at(20.0), Some(Slot::Turn(17)));
    }

    #[test]
    fn end_dash_is_accent_and_the_active_turn_is_longer_and_brighter() {
        let end = DashLook::of(Slot::End, false, false, 0.0);
        assert!(end.accent());
        let idle = DashLook::of(Slot::Turn(0), false, false, 0.0);
        let active = DashLook::of(Slot::Turn(0), true, false, 0.0);
        assert!(!idle.accent());
        assert!(active.width() > idle.width() && active.alpha() > idle.alpha());
        assert_eq!(active.width(), DASH_ACTIVE_WIDTH);
        assert_eq!(idle.width(), DASH_IDLE_WIDTH);
        assert!(
            DashLook::of(Slot::Turn(0), false, true, 0.0).accent(),
            "bookmarks use the accent"
        );
        // Hover grows every dash to the same width at full opacity.
        for (active, bookmarked) in [(false, false), (true, false), (false, true)] {
            let hovered = DashLook::of(Slot::Turn(0), active, bookmarked, 1.0);
            assert_eq!(hovered.width(), DASH_HOVER_WIDTH);
            assert_eq!(hovered.alpha(), 1.0);
        }
        let half = DashLook::of(Slot::Turn(0), false, false, 0.5);
        assert_eq!(half.width(), (DASH_IDLE_WIDTH + DASH_HOVER_WIDTH) / 2.0);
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
    fn alt_scroll_steps_per_notch_or_per_touchpad_distance() {
        let mut steps = StepAccumulator::default();
        assert_eq!(steps.step(3.0, false), -1);
        assert_eq!(steps.step(-3.0, false), 1);
        assert_eq!(steps.step(10.0, true), 0);
        assert_eq!(steps.step(10.0, true), 0);
        assert_eq!(steps.step(10.0, true), -1);
        // Reversing direction discards travel the other way.
        assert_eq!(steps.step(20.0, true), 0);
        assert_eq!(steps.step(-20.0, true), 0);
        assert_eq!(steps.step(-10.0, true), 1);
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
    fn rail_index_spans_unloaded_pages_and_resolves_jumps_page_by_page() {
        // Seven owner turns over three pages; only the latest is loaded.
        let latest = RailIndex::new(5, vec![RailTurn::new(3, 3), RailTurn::new(9, 9)]);
        assert_eq!(latest.len(), 7);
        assert_eq!(latest.entry(0), Some(RailEntry::Unloaded(0)));
        assert_eq!(
            latest.entry(6),
            Some(RailEntry::Loaded(RailTurn::new(9, 9)))
        );
        assert_eq!(latest.entry(7), None);
        assert_eq!(latest.active(0, false), Some(5));
        assert_eq!(latest.active(0, true), Some(6));
        // First (oldest) turn: page twice. Middle turn: page once.
        assert_eq!(latest.jump_step(0, true), JumpStep::LoadOlder);
        let middle = RailIndex::new(2, (0..5).map(|i| RailTurn::new(i * 2, i)).collect());
        assert_eq!(middle.jump_step(3, true), JumpStep::Scroll(2));
        assert_eq!(middle.jump_step(0, true), JumpStep::LoadOlder);
        let first = RailIndex::new(0, (0..7).map(|i| RailTurn::new(i, i)).collect());
        assert_eq!(first.jump_step(0, false), JumpStep::Scroll(0));
        // A count that no longer holds never pages forever.
        assert_eq!(latest.jump_step(0, false), JumpStep::Abandon);
        assert_eq!(first.jump_step(9, false), JumpStep::Abandon);
        assert_eq!(RailIndex::new(2, vec![]).active(0, true), Some(1));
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
    fn active_turn_tracks_scroll_position_and_stick_to_bottom() {
        let turns = [
            RailTurn::new(0, 0),
            RailTurn::new(2, 2),
            RailTurn::new(4, 4),
        ];
        assert_eq!(active_turn(&turns, 0, false), Some(0));
        assert_eq!(active_turn(&turns, 1, false), Some(0));
        assert_eq!(active_turn(&turns, 2, false), Some(1));
        assert_eq!(active_turn(&turns, 4, false), Some(2));
        assert_eq!(active_turn(&turns, 0, true), Some(2));
        assert_eq!(active_turn(&[], 0, true), None);
    }

    #[test]
    fn clearing_forgets_every_bookmark() {
        let mut bookmarks = TurnBookmarks::default();
        bookmarks.toggle(0);
        bookmarks.toggle(4);
        bookmarks.clear();
        assert!(!bookmarks.contains(0) && !bookmarks.contains(4));
    }

    #[test]
    fn bookmarks_toggle_independently() {
        let mut bookmarks = TurnBookmarks::default();
        assert!(!bookmarks.contains(2));

        assert!(bookmarks.toggle(2));
        assert!(bookmarks.contains(2));
        assert!(!bookmarks.contains(5));

        assert!(bookmarks.toggle(5));
        assert!(bookmarks.contains(2));
        assert!(bookmarks.contains(5));

        assert!(!bookmarks.toggle(2));
        assert!(!bookmarks.contains(2));
        assert!(bookmarks.contains(5));
    }

    #[test]
    fn bookmarks_follow_their_prompts_when_items_are_inserted() {
        let mut bookmarks = TurnBookmarks::default();
        bookmarks.toggle(0);
        bookmarks.toggle(3);
        // Older history prepended before both.
        bookmarks.insert_items(0, 4);
        assert!(bookmarks.contains(4) && bookmarks.contains(7));
        assert!(!bookmarks.contains(0) && !bookmarks.contains(3));
        // An item inserted between them moves only the later one.
        bookmarks.insert_items(5, 1);
        assert!(bookmarks.contains(4) && bookmarks.contains(8));
        assert!(!bookmarks.contains(7));
        bookmarks.insert_items(0, 0);
        assert!(bookmarks.contains(4) && bookmarks.contains(8));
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
        assert_eq!(
            summary_snippet("## Done\n\n- Fixed the **rail** `layout`\nand the card.\n\nMore"),
            "Fixed the rail layout and the card."
        );
        assert_eq!(clip_chars("abcdef", 4), "abc…");
        assert_eq!(clip_chars("  a \n\n b  ", 10), "a b");
    }

    #[test]
    fn turn_summary_prefers_the_reply_lead_then_the_tool_intent() {
        assert_eq!(
            turn_summary(Some("**Done**."), Some("Run tests")).as_deref(),
            Some("Done.")
        );
        assert_eq!(
            turn_summary(Some("  "), Some("Run the tests")).as_deref(),
            Some("Run the tests")
        );
        // A reply with no plain paragraph falls back to the intent too.
        assert_eq!(
            turn_summary(Some("| a | b |"), Some("Read notes")).as_deref(),
            Some("Read notes")
        );
        assert_eq!(turn_summary(None, None), None);
        assert_eq!(
            prompt_snippet("First prompt line 1\n\nFirst   prompt line 2"),
            "First prompt line 1 First prompt line 2"
        );
    }

    #[test]
    fn relative_age_formats_recent_durations_only() {
        let now = 1_700_000_600_000;
        let age = |ago: i64| relative_age(now - ago, Some(now));
        assert_eq!(age(15_000).as_deref(), Some("just now"));
        assert_eq!(age(180_000).as_deref(), Some("3m ago"));
        assert_eq!(age(7_200_000).as_deref(), Some("2h ago"));
        assert_eq!(age(172_800_000).as_deref(), Some("2d ago"));
        // A week or more, the future, or no clock reads as a clock time.
        assert_eq!(age(700_000_000), None);
        assert_eq!(age(-60_000), None);
        assert_eq!(relative_age(now, None), None);
    }
}
