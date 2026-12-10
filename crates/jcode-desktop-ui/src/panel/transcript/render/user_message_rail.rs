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
//!
//! The GPUI-free rules (layout, hit testing, dash looks, marker stepping,
//! bookmarks and card text) live in [`crate::message_rail`]; this module
//! paints them and wires their events.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AvailableSpace, Bounds, ClickEvent, Modifiers, MouseMoveEvent, Pixels,
    ScrollWheelEvent, canvas, div, point, px, size,
};

use crate::components::styles::TextSize;
use crate::components::{Button, Divider, KeybindingBadge, Popover};
use crate::message_rail::{
    DASH_HOVER_WIDTH, DashLook, OVERFLOW_CONTROL, RailEntry, RailIndex, RailTurn, Slot,
    StackLayout, StepAccumulator, card_top, marker_step_target, relative_age,
};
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
const STRIP_WIDTH: f32 = DASH_RIGHT + DASH_HOVER_WIDTH + 4.0;
/// Shortest visible transcript that still shows the rail.
const MIN_VIEWPORT: f32 = 48.0;
const CARD_WIDTH: f32 = 640.0;
const CARD_GAP: f32 = 8.0;
/// Space kept between a card and the transcript viewport's edges.
const CARD_MARGIN: f32 = 4.0;
const HINT_TEXT_SIZE: f32 = 11.0;
/// How long the card waits after the pointer leaves both the strip and the
/// card, so a diagonal path across transcript space still reaches it.
const CLOSE_GRACE: Duration = Duration::from_millis(300);

/// Keep normal messages intact. Long messages disclose their original text on demand.
fn preview_text(text: &str, expanded: bool) -> (String, bool) {
    let char_end = text.char_indices().nth(240).map(|(index, _)| index);
    let line_end = text.match_indices('\n').nth(4).map(|(index, _)| index);
    let end = char_end.into_iter().chain(line_end).min();
    match (end, expanded) {
        (Some(end), false) => (format!("{}…", text[..end].trim_end()), true),
        (Some(_), true) => (text.to_owned(), true),
        (None, _) => (text.to_owned(), false),
    }
}

fn card_width(preview: &TurnPreview, available: f32) -> f32 {
    let chars = preview
        .prompt
        .lines()
        .chain(preview.summary.iter().flat_map(|text| text.lines()))
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0);
    (chars.min(90) as f32 * 7.0 + 24.0)
        .clamp(300.0, CARD_WIDTH)
        .min(available.max(1.0))
}

fn decision_prompt(record: &jcode_session_types::AskRecord) -> String {
    fn field_text(value: &serde_json::Value) -> String {
        match value {
            serde_json::Value::String(text) => text.clone(),
            serde_json::Value::Array(values) => {
                values.iter().map(field_text).collect::<Vec<_>>().join(", ")
            }
            value => value.to_string(),
        }
    }
    if record.questions.is_empty() {
        return record
            .response
            .fields
            .as_ref()
            .map(|fields| {
                fields
                    .iter()
                    .map(|(name, value)| format!("{name}\n{}", field_text(value)))
                    .collect::<Vec<_>>()
                    .join("\n\n")
            })
            .unwrap_or_else(|| "Decision".into());
    }
    record
        .questions
        .iter()
        .enumerate()
        .map(|(index, question)| {
            let mut lines = vec![question.question.clone()];
            if let Some(answer) = record
                .response
                .answers
                .as_ref()
                .and_then(|answers| answers.get(index))
            {
                for selected in &answer.selected {
                    lines.push(selected.clone());
                    if let Some(comment) = answer
                        .comments
                        .get(selected)
                        .filter(|s| !s.trim().is_empty())
                    {
                        lines.push(format!("Note: {comment}"));
                    }
                }
                if let Some(other) = answer.other.as_ref().filter(|s| !s.trim().is_empty()) {
                    lines.push(other.clone());
                }
                if !answer.other_images.is_empty() || !answer.comment_images.is_empty() {
                    lines.push("Image attached".into());
                }
            } else if let Some(value) = record
                .response
                .fields
                .as_ref()
                .and_then(|fields| fields.get(&format!("question_{}", index + 1)))
            {
                lines.push(field_text(value));
            }
            if lines.len() == 1 {
                lines.push("Unanswered".into());
            }
            lines.join("\n")
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Per-panel transient state for the rail. Bookmarks are transcript state,
/// kept on the panel as `rail_bookmarks` beside the other item-indexed state
/// that shifts when items are inserted. Hover names a dash by its place on
/// the strip and is re-resolved from the pointer on its next move.
#[derive(Debug, Default)]
pub(super) struct RailState {
    hovered: Option<Slot>,
    /// Hover growth per dash.
    motion: HashMap<Slot, AnimatedValue>,
    /// Window bounds of the strip as last painted, for pointer math.
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    steps: StepAccumulator,
    preview: Option<CachedPreview>,
    card_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    prompt_expanded: bool,
    reply_expanded: bool,
    /// Bumped by every pointer arrival and close request, so a grace timer
    /// only closes the card if nothing has touched it since it started.
    close_epoch: u64,
    /// The slot Escape dismissed. The pointer resting on it does not reopen
    /// the card until it moves to another dash or leaves the rail.
    dismissed: Option<Slot>,
    /// Focus for the card's keyboard shortcuts, made on first paint.
    focus: Option<FocusHandle>,
}

impl RailState {
    /// The pointer is on the strip over `slot`. Cancels any pending close.
    fn pointer_on(&mut self, slot: Slot, now: Instant, duration: Duration) -> bool {
        self.close_epoch += 1;
        if self.dismissed == Some(slot) {
            return false;
        }
        self.dismissed = None;
        self.set_hovered(Some(slot), now, duration)
    }

    fn keep_open(&mut self) {
        self.close_epoch += 1;
    }

    /// Start the grace period; returns the epoch to pass to `close_if_current`.
    fn request_close(&mut self) -> u64 {
        self.close_epoch += 1;
        self.close_epoch
    }

    fn close_if_current(&mut self, epoch: u64, now: Instant, duration: Duration) -> bool {
        if epoch != self.close_epoch {
            return false;
        }
        self.dismissed = None;
        self.leave(now, duration)
    }

    /// Escape: close at once and stay closed for this dash.
    fn dismiss(&mut self, now: Instant) -> bool {
        self.close_epoch += 1;
        self.dismissed = self.hovered.or(self.dismissed);
        self.steps = StepAccumulator::default();
        self.set_hovered(None, now, Duration::ZERO)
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
        self.prompt_expanded = false;
        self.reply_expanded = false;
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
        self.steps = StepAccumulator::default();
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

    /// The marker step an Alt+wheel `delta_y` makes; see [`StepAccumulator`].
    fn accumulate_step(&mut self, delta_y: f32, precise: bool) -> i32 {
        self.steps.step(delta_y, precise)
    }
}

/// The dash under a window-space pointer, if the pointer is on the stack.
fn slot_at(
    bounds: Option<Bounds<Pixels>>,
    position: gpui::Point<Pixels>,
    layout: &StackLayout,
) -> Option<Slot> {
    layout.slot_at(f32::from(position.y - bounds?.top()))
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
    /// Image attachments referenced by the prompt, shown as a count.
    pub(super) images: usize,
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
    let (prompt, images) = match items.get(turn_item) {
        Some(Item::User(prompt)) => {
            let (text, images) = strip_image_markers(&super::voice::tag::strip(prompt.as_str()).0);
            (text.trim().to_owned(), images)
        }
        Some(Item::Tool {
            name, output, ask, ..
        }) => {
            let text = crate::panel::ask::resolve_record(name, ask.as_deref(), output)
                .map(|record| decision_prompt(&record))
                .unwrap_or_else(|| "Decision unavailable".into());
            strip_image_markers(&text)
        }
        _ => (String::new(), 0),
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
    TurnPreview {
        prompt,
        summary: reply
            .or(live_text)
            .filter(|text| !text.trim().is_empty())
            .or(intent.as_deref())
            .map(|text| text.trim().to_owned()),
        diff: diff.filter(|&(added, removed)| added + removed > 0),
        tool_calls,
        images,
        timestamp_ms: user_times.get(&turn_item).copied().or(stats_time),
    }
}

/// `text` without its `[#img_…]` / `[#image N]` markers, and how many it had.
/// The space around a removed marker collapses to one.
fn strip_image_markers(text: &str) -> (String, usize) {
    let ranges = crate::image_chip::image_marker_ranges(text);
    if ranges.is_empty() {
        return (text.to_owned(), 0);
    }
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for range in &ranges {
        out.push_str(&text[from..range.start]);
        from = range.end;
        out.truncate(out.trim_end_matches([' ', '\t']).len());
        let rest = &text[from..];
        let skipped = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        from += skipped;
        if !out.is_empty() && !out.ends_with('\n') && !text[from..].starts_with('\n') {
            out.push(' ');
        }
    }
    out.push_str(&text[from..]);
    (out.trim_end().to_owned(), ranges.len())
}

/// The card for a turn before the loaded window; clicking pages it in.
fn unloaded_preview(turn: usize, total: usize) -> TurnPreview {
    TurnPreview {
        prompt: format!(
            "Message {} of {total} is in older history. Click to load it.",
            turn + 1
        ),
        ..TurnPreview::default()
    }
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
    fn rail_motion_duration(&self, cx: &App) -> Duration {
        if cx.reduce_motion() {
            Duration::ZERO
        } else {
            crate::transition::policy(Transition::Focus).duration
        }
    }

    pub(super) fn rail_preview(&mut self, index: &RailIndex, turn: usize) -> Rc<TurnPreview> {
        let Some(RailEntry::Loaded(anchor)) = index.entry(turn) else {
            return Rc::new(self.unloaded_rail_prompt(turn).map_or_else(
                || unloaded_preview(turn, index.len()),
                |preview| {
                    let text = if preview.ask {
                        crate::panel::ask::resolve_record("ask", None, &preview.text)
                            .map(|record| decision_prompt(&record))
                            .unwrap_or_else(|| {
                                if preview.text.starts_with('{')
                                    || preview.text.starts_with("User answers:")
                                {
                                    "Decision in older history. Click to load it.".into()
                                } else {
                                    preview.text.clone()
                                }
                            })
                    } else {
                        preview.text.clone()
                    };
                    let (prompt, images) = strip_image_markers(&text);
                    TurnPreview {
                        prompt,
                        images,
                        ..Default::default()
                    }
                },
            ));
        };
        let turns = index.loaded();
        let local = turn - index.unloaded();
        let item_index = anchor.item();
        let next_item = turns
            .get(local + 1)
            .map_or(self.items.len(), RailTurn::item);
        let live = (local + 1 == turns.len()).then_some(self.streaming_text.as_str());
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

    /// Close the card after [`CLOSE_GRACE`] unless the pointer comes back.
    fn schedule_rail_close(&mut self, cx: &mut Context<Self>) {
        let epoch = self.user_message_rail.request_close();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CLOSE_GRACE).await;
            let _ = this.update(cx, |this, cx| {
                let duration = this.rail_motion_duration(cx);
                if this
                    .user_message_rail
                    .close_if_current(epoch, Instant::now(), duration)
                {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn on_rail_card_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.modified() {
            return;
        }
        match keystroke.key.as_str() {
            "escape" => {
                self.user_message_rail.dismiss(Instant::now());
                window.focus(&self.focus_handle, cx);
            }
            "r" => self.toggle_rail_prompt(cx),
            "a" => self.user_message_rail.reply_expanded ^= true,
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn toggle_rail_prompt(&mut self, cx: &mut Context<Self>) {
        self.user_message_rail.prompt_expanded ^= true;
        if self.user_message_rail.prompt_expanded
            && let Some(Slot::Turn(turn)) = self.user_message_rail.hovered()
            && self.rail_prompts.get(turn).is_some_and(|p| p.truncated)
            && self
                .history_paging
                .as_ref()
                .and_then(|p| p.prompt_offset())
                .is_some_and(|n| turn < n)
        {
            self.jump_to_rail_turn(turn, cx);
        }
    }

    /// Scroll to a turn, or to the end of the thread.
    fn jump_to_rail_slot(&mut self, slot: Slot, cx: &mut Context<Self>) {
        match slot {
            Slot::Turn(turn) => self.jump_to_rail_turn(turn, cx),
            Slot::End => self.jump_to_latest(cx),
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
        let turns = self.rail_index(rows);
        if self.user_message_rail.focus.is_none() {
            self.user_message_rail.focus = Some(cx.focus_handle());
        }
        let viewport = self.transcript_list.viewport_bounds();
        let available = f32::from(viewport.size.height) - bottom_inset;
        if turns.is_empty() || available < MIN_VIEWPORT {
            self.user_message_rail
                .set_hovered(None, now, Duration::ZERO);
            self.user_message_rail.prune_motion();
            return None;
        }

        let scroll_top = self.transcript_list.logical_scroll_top();
        let active = turns
            .active(scroll_top.item_ix, self.stick_to_bottom)
            .unwrap_or(0);
        let at_active_start = !self.stick_to_bottom
            && turns
                .turn(active)
                .is_some_and(|turn| scroll_top.item_ix == turn.row())
            && scroll_top.offset_in_item <= px(0.5);
        let layout = Rc::new(StackLayout::centered(turns.len(), active, available));
        let strip_top = layout.top();

        let hovered = self
            .user_message_rail
            .hovered()
            .and_then(|slot| layout.y_of(slot).map(|y| (slot, y)));
        if hovered.is_none() {
            self.user_message_rail.set_hovered(None, now, duration);
        }

        let turns = Rc::new(turns);
        let mut animating = false;
        let mut dashes = Vec::with_capacity(layout.slots().len());
        for &(slot, y) in layout.slots() {
            let bookmarked = match slot {
                Slot::Turn(turn) => turns
                    .turn(turn)
                    .is_some_and(|turn| self.rail_bookmarks.contains(turn.item())),
                Slot::End => false,
            };
            let (progress, moving) = self.user_message_rail.hover_progress(slot, now);
            animating |= moving;
            let look = DashLook::of(slot, slot == Slot::Turn(active), bookmarked, progress);
            dashes.push(render_dash(slot, y, look));
        }
        self.user_message_rail.prune_motion();
        if animating {
            window.request_animation_frame();
        }

        let card = hovered.map(|(slot, y)| {
            let card = match slot {
                Slot::Turn(turn) => {
                    let preview = self.rail_preview(&turns, turn);
                    let bookmarked = turns
                        .turn(turn)
                        .is_some_and(|turn| self.rail_bookmarks.contains(turn.item()));
                    let available_width = f32::from(viewport.size.width)
                        - STRIP_WIDTH
                        - STRIP_RIGHT
                        - CARD_GAP
                        - 2.0 * CARD_MARGIN;
                    let width = card_width(&preview, available_width);
                    self.render_rail_card(
                        &preview,
                        bookmarked,
                        width,
                        (available - 2.0 * CARD_MARGIN).max(1.0),
                        cx,
                    )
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
                card_bounds: self.user_message_rail.card_bounds.clone(),
            }
        });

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
            .h(px(layout.height()))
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
                layout
                    .hidden_above()
                    .map(|turn| self.render_overflow_control(true, Slot::Turn(turn), cx)),
            )
            .children(
                layout
                    .hidden_below()
                    .map(|slot| self.render_overflow_control(false, slot, cx)),
            )
            // The strip sits below transcript overlays; the card floats above them.
            .children(card.map(|card| gpui::deferred(card).with_priority(1)))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if !move_bounds
                    .get()
                    .is_some_and(|bounds| bounds.contains(&event.position))
                {
                    return;
                }
                let Some(target) = slot_at(move_bounds.get(), event.position, &move_layout) else {
                    return;
                };
                let duration = this.rail_motion_duration(cx);
                if this
                    .user_message_rail
                    .pointer_on(target, Instant::now(), duration)
                {
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                if *hovered {
                    return;
                }
                if this
                    .user_message_rail
                    .card_bounds
                    .get()
                    .is_some_and(|bounds| bounds.contains(&window.mouse_position()))
                {
                    return;
                }
                this.schedule_rail_close(cx);
            }))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                let Some(slot) = slot_at(click_bounds.get(), event.position(), &click_layout)
                else {
                    return;
                };
                match slot {
                    Slot::Turn(turn) if is_bookmark_modifier(event.modifiers()) => {
                        if let Some(turn) = click_turns.turn(turn) {
                            this.rail_bookmarks.toggle(turn.item());
                            cx.notify();
                        }
                    }
                    Slot::Turn(turn) => this.jump_to_rail_turn(turn, cx),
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
                            this.jump_to_rail_turn(target, cx);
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
        target: Slot,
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
                this.jump_to_rail_slot(target, cx);
                cx.stop_propagation();
            }))
            .into_any_element()
    }

    fn render_rail_card(
        &self,
        preview: &TurnPreview,
        bookmarked: bool,
        width: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::global();
        let time = preview.timestamp_ms.and_then(|ms| {
            relative_age(ms, response_stats::now_ms()).or_else(|| response_stats::clock_label(ms))
        });
        let (model_label, effort) = self.composer_identity();
        let model = self.model.as_deref();
        let account_icon = self.serving_account_icon(cx);

        let prompt = preview_text(&preview.prompt, self.user_message_rail.prompt_expanded);
        let reply = preview.summary.as_ref().map(|text| {
            preview_text(
                &strip_image_markers(text).0,
                self.user_message_rail.reply_expanded,
            )
        });
        let mut card = div()
            .id("user-message-rail-card-scroll")
            .w_full()
            .max_h(px(height))
            .overflow_y_scroll()
            .flex()
            .flex_col()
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
                    .child(prompt.0),
            )
            .when(prompt.1, |card| {
                card.child(
                    div().self_start().child(
                        Button::new(
                            "rail-expand-prompt",
                            if self.user_message_rail.prompt_expanded {
                                "Collapse request"
                            } else {
                                "Expand request"
                            },
                        )
                        .debug_selector("rail-expand-prompt")
                        .text_size(TextSize::XSmall)
                        .h(px(24.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_rail_prompt(cx);
                            cx.stop_propagation();
                            cx.notify();
                        })),
                    ),
                )
            });

        if let Some((summary, truncated)) = reply {
            card = card.child(
                div()
                    .debug_selector(|| "user-message-rail-card-summary".into())
                    .w_full()
                    .min_w_0()
                    .mt(px(-4.0))
                    .text_size(TextSize::Small.px())
                    .line_height(px(16.0))
                    .text_color(theme.TEXT_DIM)
                    .child(summary),
            );
            if truncated {
                card = card.child(
                    div().self_start().child(
                        Button::new(
                            "rail-expand-reply",
                            if self.user_message_rail.reply_expanded {
                                "Collapse answer"
                            } else {
                                "Expand answer"
                            },
                        )
                        .debug_selector("rail-expand-reply")
                        .text_size(TextSize::XSmall)
                        .h(px(24.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.user_message_rail.reply_expanded =
                                !this.user_message_rail.reply_expanded;
                            cx.stop_propagation();
                            cx.notify();
                        })),
                    ),
                );
            }
        }

        let images = (preview.images > 0).then(|| match preview.images {
            1 => "1 image".to_owned(),
            n => format!("{n} images"),
        });
        if preview.diff.is_some() || preview.tool_calls > 0 || images.is_some() {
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
                    })
                    .when_some(images, |el, images| {
                        el.when(preview.diff.is_some() || preview.tool_calls > 0, |el| {
                            el.child(div().flex_none().text_color(theme.TEXT_FAINT).child("·"))
                        })
                        .child(
                            div()
                                .debug_selector(|| "user-message-rail-card-images".into())
                                .flex_none()
                                .text_color(theme.TEXT_FAINT)
                                .child(images),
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

        // Popover occludes what is behind it, its own parent included, so the
        // pointer and key listeners live on the content inside it.
        let focus = self.user_message_rail.focus.clone();
        let body = card
            .when_some(focus.clone(), |el, focus| el.track_focus(&focus))
            .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                if let Some(focus) = &focus {
                    window.focus(focus, cx);
                }
            })
            .on_key_down(cx.listener(Self::on_rail_card_key))
            .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, _, _| {
                this.user_message_rail.keep_open();
            }))
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                if *hovered {
                    this.user_message_rail.keep_open();
                } else if !this
                    .user_message_rail
                    .bounds
                    .get()
                    .is_some_and(|bounds| bounds.contains(&window.mouse_position()))
                {
                    this.schedule_rail_close(cx);
                }
            }))
            .child(Divider::horizontal())
            .child(meta)
            .child(Divider::horizontal())
            .child(hints);
        div()
            .debug_selector(|| "user-message-rail-card".into())
            .id("user-message-rail-card-hitbox")
            .flex()
            .child(Popover::new().w(px(width)).child(body))
            .child(div().w(px(CARD_GAP)).h_full())
            .into_any_element()
    }
}

/// One dash, grown leftwards from the strip's right padding.
fn render_dash(slot: Slot, y: f32, look: DashLook) -> AnyElement {
    let ink = if look.accent() {
        Ink::Accent
    } else {
        Ink::Text
    };
    div()
        .debug_selector(move || match slot {
            Slot::Turn(turn) => format!("user-message-rail-marker-{turn}"),
            Slot::End => "user-message-rail-end".into(),
        })
        .absolute()
        .right(px(DASH_RIGHT))
        .top(px(y - DASH_HEIGHT / 2.0))
        .w(px(look.width()))
        .h(px(DASH_HEIGHT))
        .rounded(px(DASH_HEIGHT / 2.0))
        .bg(Theme::global().wash(ink, look.alpha()))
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
    card_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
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
        let left =
            (origin_x - f32::from(card.width)).max(origin_x + self.viewport.left + CARD_MARGIN);
        self.card_bounds
            .set(Some(Bounds::new(point(px(left), px(top)), card)));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message_rail::{DASH_ACTIVE_WIDTH, DASH_IDLE_WIDTH, DASH_PITCH};
    use crate::panel::history_paging::rail_jump::turn_anchors;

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

    #[gpui::test]
    fn expanding_a_truncated_unloaded_prompt_requests_its_full_history(
        cx: &mut gpui::TestAppContext,
    ) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let panel = cx.new(|cx| Panel::new("expand-old".into(), None, None, bridge, cx));
        panel.update(cx, |panel, cx| {
            panel.load_bounded_history(
                crate::harness::BoundedHistoryPage {
                    messages: vec![
                        serde_json::from_value(serde_json::json!({"role":"user","content":"tail"}))
                            .unwrap(),
                    ],
                    images: vec![],
                    before: Some("older".into()),
                    prompt_offset: Some(1),
                },
                cx,
            );
            let (generation, from) = commands
                .try_iter()
                .find_map(|cmd| match cmd {
                    crate::harness::Command::GetPromptPreviews {
                        generation, from, ..
                    } => Some((generation, from)),
                    _ => None,
                })
                .expect("prefetch");
            panel.load_rail_prompts(
                generation,
                from,
                Ok(crate::harness::PromptPreviewPage {
                    total: 2,
                    previews: vec![jcode_sdk::PromptPreview {
                        ordinal: 0,
                        text: "preview only".into(),
                        truncated: true,
                        ask: false,
                    }],
                }),
                cx,
            );
            panel.user_message_rail.set_hovered(
                Some(Slot::Turn(0)),
                Instant::now(),
                Duration::ZERO,
            );
            panel.toggle_rail_prompt(cx);
            assert!(panel.user_message_rail.prompt_expanded);
            assert!(
                commands
                    .try_iter()
                    .any(|cmd| matches!(cmd, crate::harness::Command::GetHistoryPage { .. }))
            );
        });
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
    fn long_preview_controls_are_independent_and_reachable(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = rail_panel(cx, 700., 900., 3, 40);
        panel.update(vcx, |panel, cx| {
            panel.items[0] = Item::User("long request words ".repeat(20).into());
            panel.items[40] = Item::Assistant("long answer words ".repeat(20));
            cx.notify();
        });
        vcx.run_until_parked();
        let dash = marker_bounds(vcx, 0);
        vcx.simulate_mouse_move(dash.center(), None, Modifiers::none());
        vcx.run_until_parked();
        let card = vcx.debug_bounds("user-message-rail-card").expect("card");
        let viewport = panel.read_with(vcx, |panel, _| panel.transcript_list.viewport_bounds());
        assert_inside(card, viewport, "preview");
        assert!(
            card.size.width >= px(600.0),
            "card should use available width"
        );
        for (selector, prompt, reply) in [
            ("rail-expand-prompt", true, false),
            ("rail-expand-prompt", false, false),
            ("rail-expand-reply", false, true),
            ("rail-expand-reply", false, false),
        ] {
            let button = vcx.debug_bounds(selector).expect(selector);
            assert_inside(button, card, selector);
            assert!(
                button.size.width < card.size.width / 2.0,
                "{selector} must be compact"
            );
            assert!(button.size.height <= px(24.0), "{selector} must be compact");
            vcx.simulate_mouse_move(button.center(), None, Modifiers::none());
            vcx.run_until_parked();
            vcx.simulate_click(button.center(), Modifiers::none());
            vcx.run_until_parked();
            panel.read_with(vcx, |panel, _| {
                assert_eq!(panel.user_message_rail.hovered(), Some(Slot::Turn(0)));
                assert_eq!(panel.user_message_rail.prompt_expanded, prompt);
                assert_eq!(panel.user_message_rail.reply_expanded, reply);
            });
        }
    }

    /// The pointer crosses transcript space between the dash and the card.
    #[gpui::test]
    fn card_survives_a_diagonal_pointer_path_and_closes_after_grace(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = rail_panel(cx, 700., 900., 3, 40);
        let dash = marker_bounds(vcx, 1);
        vcx.simulate_mouse_move(dash.center(), None, Modifiers::none());
        vcx.run_until_parked();
        let card = vcx.debug_bounds("user-message-rail-card").expect("card");
        // Off the strip and off the card: above the card's top edge.
        let outside = point(card.right() - px(40.0), card.top() - px(6.0));
        vcx.simulate_mouse_move(outside, None, Modifiers::none());
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            assert_eq!(
                panel.user_message_rail.hovered(),
                Some(Slot::Turn(1)),
                "grace"
            )
        });
        vcx.simulate_mouse_move(card.center(), None, Modifiers::none());
        vcx.executor().advance_clock(CLOSE_GRACE * 3);
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            assert_eq!(
                panel.user_message_rail.hovered(),
                Some(Slot::Turn(1)),
                "reached"
            )
        });
        // Leaving for good closes once the grace runs out.
        vcx.simulate_mouse_move(
            point(card.left() - px(30.0), card.center().y),
            None,
            Modifiers::none(),
        );
        vcx.run_until_parked();
        vcx.executor().advance_clock(CLOSE_GRACE * 2);
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            assert_eq!(panel.user_message_rail.hovered(), None)
        });
    }

    #[gpui::test]
    fn escape_dismisses_without_a_stale_reopen(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = rail_panel(cx, 700., 900., 3, 40);
        let dash = marker_bounds(vcx, 1);
        vcx.simulate_mouse_move(dash.center(), None, Modifiers::none());
        vcx.run_until_parked();
        let card = vcx.debug_bounds("user-message-rail-card").expect("card");
        vcx.simulate_click(card.center(), Modifiers::none());
        vcx.run_until_parked();
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            assert_eq!(panel.user_message_rail.hovered(), None)
        });
        // Wiggling back over the same dash does not resurrect the card.
        vcx.simulate_mouse_move(
            dash.center() + point(px(0.), px(0.5)),
            None,
            Modifiers::none(),
        );
        vcx.executor().advance_clock(CLOSE_GRACE * 2);
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            assert_eq!(panel.user_message_rail.hovered(), None)
        });
        // A different dash opens normally.
        let first = marker_bounds(vcx, 0).center();
        vcx.simulate_mouse_move(first, None, Modifiers::none());
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            assert_eq!(panel.user_message_rail.hovered(), Some(Slot::Turn(0)))
        });
    }

    #[gpui::test]
    fn keyboard_expands_request_and_answer(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = rail_panel(cx, 460., 900., 3, 40);
        panel.update(vcx, |panel, cx| {
            panel.items[0] = Item::User("long request words ".repeat(20).into());
            panel.items[40] = Item::Assistant("long answer words ".repeat(20));
            cx.notify();
        });
        vcx.run_until_parked();
        let first = marker_bounds(vcx, 0).center();
        vcx.simulate_mouse_move(first, None, Modifiers::none());
        vcx.run_until_parked();
        let card = vcx
            .debug_bounds("user-message-rail-card-prompt")
            .expect("card");
        vcx.simulate_click(card.center(), Modifiers::none());
        vcx.run_until_parked();
        let focused = panel.update_in(vcx, |p, window, _| {
            p.user_message_rail
                .focus
                .as_ref()
                .map(|f| f.is_focused(window))
        });
        assert_eq!(focused, Some(true), "card focus");
        vcx.simulate_keystrokes("r");
        vcx.run_until_parked();
        panel.read_with(vcx, |p, _| assert!(p.user_message_rail.prompt_expanded));
        vcx.simulate_keystrokes("a");
        vcx.run_until_parked();
        panel.read_with(vcx, |p, _| {
            assert!(p.user_message_rail.prompt_expanded && p.user_message_rail.reply_expanded)
        });
    }

    #[test]
    fn turn_preview_counts_image_markers_instead_of_showing_them() {
        let items = vec![Item::User(
            "Look [#img_0123456789abcdef0123456789abcdef] and [#image 2] here".into(),
        )];
        let preview = turn_preview(&items, 0, 1, &HashMap::new(), None);
        assert_eq!(preview.prompt, "Look and here");
        assert_eq!(preview.images, 2);
    }

    #[gpui::test]
    fn narrow_preview_stays_in_view_and_scrolls(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = rail_panel(cx, 320., 600., 3, 40);
        panel.update(vcx, |panel, cx| {
            panel.items[0] = Item::User("long request words ".repeat(50).into());
            cx.notify();
        });
        vcx.run_until_parked();
        let dash = marker_bounds(vcx, 0);
        vcx.simulate_mouse_move(dash.center(), None, Modifiers::none());
        vcx.run_until_parked();
        let button = vcx.debug_bounds("rail-expand-prompt").expect("expand");
        vcx.simulate_mouse_move(button.center(), None, Modifiers::none());
        vcx.simulate_click(button.center(), Modifiers::none());
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            assert!(panel.user_message_rail.prompt_expanded)
        });
        let card = vcx.debug_bounds("user-message-rail-card").expect("card");
        let viewport = panel.read_with(vcx, |panel, _| panel.transcript_list.viewport_bounds());
        assert_inside(card, viewport, "expanded narrow preview");
        let before = vcx
            .debug_bounds("user-message-rail-card-prompt")
            .expect("prompt");
        vcx.simulate_event(gpui::ScrollWheelEvent {
            position: card.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-100.))),
            modifiers: Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
        });
        vcx.run_until_parked();
        let after = vcx
            .debug_bounds("user-message-rail-card-prompt")
            .expect("prompt");
        assert!(after.top() < before.top(), "the preview text must scroll");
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
            (f32::from(card.size.width) - CARD_WIDTH - CARD_GAP).abs() < 0.5,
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
                turns[0].row()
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
            assert!(panel.rail_bookmarks.contains(turns[2].item()));
            assert_eq!(
                panel.transcript_list.logical_scroll_top().item_ix,
                turns[0].row()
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
    fn window_pointer_hits_the_nearest_dash_of_the_painted_strip() {
        // Four dashes at 5, 15, 25 and 35px down a 40px strip.
        let layout = StackLayout::centered(3, 0, 400.0);
        let bounds = Some(Bounds::new(point(px(0.), px(100.)), size(px(24.), px(40.))));
        assert_eq!(
            slot_at(bounds, point(px(5.), px(116.)), &layout),
            Some(Slot::Turn(1))
        );
        assert_eq!(slot_at(bounds, point(px(5.), px(150.)), &layout), None);
        assert_eq!(slot_at(None, point(px(5.), px(116.)), &layout), None);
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
            Item::InterruptionNotice {
                notices: 1,
                skipped_tools: 2,
            },
            Item::User("**Background task** `build` finished".into()),
            Item::User("Second prompt".into()),
        ];
        let rows = settled_rows(&items);
        let turns = turn_anchors(&rows, &items);
        assert_eq!(turns, vec![RailTurn::new(0, 0), RailTurn::new(4, 4)]);
    }

    #[test]
    fn card_width_adapts_to_available_space() {
        let preview = TurnPreview {
            prompt: "a".repeat(120),
            ..Default::default()
        };
        assert_eq!(card_width(&preview, 700.0), 640.0);
        assert_eq!(card_width(&preview, 220.0), 220.0);
    }

    #[gpui::test]
    fn unloaded_decisions_never_show_protocol_receipts(cx: &mut gpui::TestAppContext) {
        let (bridge, commands) = crate::harness::spawn_recording();
        let panel = cx.new(|cx| Panel::new("rail-history".into(), None, None, bridge, cx));
        panel.update(cx, |panel, cx| {
            panel.load_bounded_history(
                crate::harness::BoundedHistoryPage {
                    messages: vec![
                        serde_json::from_value(
                            serde_json::json!({"role":"user", "content":"latest"}),
                        )
                        .unwrap(),
                    ],
                    images: vec![],
                    before: Some("older".into()),
                    prompt_offset: Some(3),
                },
                cx,
            );
            let (generation, from) = commands
                .try_iter()
                .find_map(|command| match command {
                    crate::harness::Command::GetPromptPreviews {
                        generation, from, ..
                    } => Some((generation, from)),
                    _ => None,
                })
                .expect("history preview request");
            panel.load_rail_prompts(
                generation,
                from,
                Ok(crate::harness::PromptPreviewPage {
                    total: 4,
                    previews: [
                        ("ordinary request\nsecond line", false),
                        (r#"{"request_id":"internal","revision":0}"#, true),
                        ("Which?\nB\nNote: reason", true),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(ordinal, (text, ask))| jcode_sdk::PromptPreview {
                        ordinal,
                        text: text.into(),
                        truncated: false,
                        ask,
                    })
                    .collect(),
                }),
                cx,
            );
            let rows = panel.transcript_render_rows();
            let index = panel.rail_index(&rows);
            assert_eq!(
                panel.rail_preview(&index, 0).prompt,
                "ordinary request\nsecond line"
            );
            assert_eq!(
                panel.rail_preview(&index, 1).prompt,
                "Decision in older history. Click to load it."
            );
            assert_eq!(
                panel.rail_preview(&index, 2).prompt,
                "Which?\nB\nNote: reason"
            );
        });
    }

    #[test]
    fn decision_preview_shows_field_answers_for_questions() {
        let record: jcode_session_types::AskRecord = serde_json::from_value(serde_json::json!({
            "questions": [{"question": "Which?", "options": []}],
            "response": {"fields": {"question_1": "Postgres"}}
        }))
        .unwrap();
        assert_eq!(decision_prompt(&record), "Which?\nPostgres");
    }

    #[test]
    fn decision_preview_shows_questions_and_answers_instead_of_receipts() {
        let output = "User answers:\n1. Which? -> B (comment: first\nsecond)\n2. When? -> Later";
        let items = vec![
            Item::Tool {
                call_id: "ask".into(),
                name: "ask".into(),
                input: r#"{"action":"open"}"#.into(),
                output: r#"{"request_id":"internal","revision":0}"#.into(),
                done: true,
                error: None,
                ask: crate::panel::ask::resolve_record("ask", None, output),
            },
            Item::Assistant("Done".into()),
        ];
        let preview = turn_preview(&items, 0, items.len(), &HashMap::new(), None);
        assert!(preview.prompt.contains("Which?"), "{}", preview.prompt);
        assert!(preview.prompt.contains("B"));
        assert!(preview.prompt.contains("first\nsecond"));
        assert!(preview.prompt.contains("When?"));
        assert!(!preview.prompt.contains("request_id"));
        assert!(!preview.prompt.contains("User answers:"));
        assert_eq!(preview.summary.as_deref(), Some("Done"));
    }

    #[test]
    fn decision_preview_shows_legacy_answers_without_protocol_headers() {
        let items = vec![Item::Tool {
            call_id: "ask".into(),
            name: "ask".into(),
            input: "{}".into(),
            output: "User answers:\n1. Which? -> B (comment: note)".into(),
            done: true,
            error: None,
            ask: None,
        }];
        let preview = turn_preview(&items, 0, 1, &HashMap::new(), None);
        assert_eq!(preview.prompt, "Which?\nB\nNote: note");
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
        assert_eq!(
            preview.prompt,
            "First prompt line 1\n\nFirst   prompt line 2"
        );
        assert_eq!(
            preview.summary.as_deref(),
            Some("## Done\n\n- Fixed the **rail** `layout`\nand the card.\n\nMore detail")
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
}
