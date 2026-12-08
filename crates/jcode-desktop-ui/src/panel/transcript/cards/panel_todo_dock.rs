//! The pinned plan above the transcript: a grip under it resizes it, the
//! chevron or Ctrl+Shift+T collapses it to its intent and progress line, and
//! Ctrl+Shift+Up/Down resize it from the keyboard.
use super::*;
use crate::components::styles::Radius;
use crate::components::{ButtonStyle, IconButton, Tooltip};
use crate::input::VerticalResize;
use gpui::{AnyElement, Pixels};
use std::ops::RangeInclusive;

/// Smallest open height: the intent line and about one row.
const MIN_HEIGHT: f32 = 64.0;
/// Height the transcript and composer keep below the dock.
const RESERVED_BELOW: f32 = 240.0;
/// One keyboard step.
const STEP: f32 = 32.0;
/// Card chrome around the scrolling rows: intent line, gaps, padding.
const CARD_CHROME: f32 = 40.0;

const CHEVRON_UP: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M7 14.5l5-5 5 5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;
const CHEVRON_DOWN: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M7 9.5l5 5 5-5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;

/// Per-panel size and collapse state of the pinned plan.
#[derive(Clone)]
pub(super) struct TodoDock {
    resize: VerticalResize,
    scroll: ScrollHandle,
    collapsed: bool,
}

impl Default for TodoDock {
    fn default() -> Self {
        Self {
            resize: VerticalResize::downward(),
            scroll: ScrollHandle::new(),
            collapsed: false,
        }
    }
}

/// Height range the dock may take in a window of `viewport` height. Small
/// windows shrink the ceiling first so the composer stays reachable.
pub(super) fn dock_bounds(viewport: f32) -> RangeInclusive<Pixels> {
    let max = (viewport * 0.6)
        .min(viewport - RESERVED_BELOW)
        .max(MIN_HEIGHT);
    px(MIN_HEIGHT)..=px(max)
}

/// The automatic cap before the owner resizes anything.
fn automatic_cap(viewport: f32) -> f32 {
    (viewport * 0.3).min(280.)
}

impl Panel {
    pub(super) fn todo_dock_collapsed(&self) -> bool {
        self.todo_dock.collapsed
    }

    pub(super) fn toggle_todo_dock(&mut self, cx: &mut Context<Self>) {
        self.todo_dock.collapsed = !self.todo_dock.collapsed;
        self.todo_dock.resize.end_drag();
        cx.notify();
    }

    /// Grows (positive) or shrinks the dock one step. A step past the floor
    /// collapses it, and growing a collapsed dock restores it.
    pub(super) fn step_todo_dock(&mut self, grow: bool, window: &Window, cx: &mut Context<Self>) {
        if !self.has_pinned_todo_dock() {
            cx.propagate();
            return;
        }
        let bounds = dock_bounds(f32::from(window.viewport_size().height));
        if self.todo_dock.collapsed {
            if grow {
                self.todo_dock.collapsed = false;
            }
            cx.notify();
            return;
        }
        let current = self.todo_dock.scroll.bounds().size.height;
        let current = if current > px(0.) {
            current
        } else {
            self.todo_dock
                .resize
                .requested_height()
                .unwrap_or(*bounds.start())
        };
        if !grow && current <= *bounds.start() {
            self.todo_dock.collapsed = true;
        } else {
            let delta = if grow { px(STEP) } else { px(-STEP) };
            self.todo_dock.resize.nudge(current, delta, bounds);
        }
        cx.notify();
    }

    pub(super) fn has_pinned_todo_dock(&self) -> bool {
        self.latest_todo_payload()
            .is_some_and(|payload| !payload.todos.is_empty())
    }

    pub(super) fn render_todo_dock(
        &self,
        payload: &TodoCardPayload,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let viewport = f32::from(window.viewport_size().height);
        let bounds = dock_bounds(viewport);
        let collapsed = self.todo_dock.collapsed;
        let requested = self
            .todo_dock
            .resize
            .requested_height()
            .map(|height| f32::from(height.clamp(*bounds.start(), *bounds.end())));
        let body_max = requested.map_or(todo_card::PINNED_TODO_BODY_MAX_HEIGHT, |height| {
            (height - CARD_CHROME).max(20.)
        });
        let card = render_todo_card_with_style(
            payload,
            TodoCardStyle::Pinned {
                body_max,
                collapsed,
            },
            "pinned-todo",
            &self.transcript_selection,
            window,
            cx,
        );
        let (label, icon) = if collapsed {
            ("Show plan", CHEVRON_DOWN)
        } else {
            ("Hide plan", CHEVRON_UP)
        };
        let toggle = IconButton::new("pinned-todo-toggle", label)
            .button_style(ButtonStyle::Subtle)
            .icon(icon, 12.)
            .size(px(20.))
            .flex_none()
            .rounded(Radius::MD)
            .tooltip(Tooltip::text(label).key_hint("Ctrl+Shift+T"))
            .on_click(cx.listener(|panel, _, _, cx| {
                panel.toggle_todo_dock(cx);
                cx.stop_propagation();
            }));
        let scroll = div()
            .id("pinned-todo-scroll")
            .debug_selector(|| "pinned-todo-scroll".into())
            .track_scroll(&self.todo_dock.scroll)
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .map(|el| match (collapsed, requested) {
                (true, _) => el,
                (false, Some(height)) => el.h(px(height)),
                (false, None) => {
                    el.max_h(px(automatic_cap(viewport).min(f32::from(*bounds.end()))))
                }
            })
            .child(card);
        let measured = self.todo_dock.scroll.clone();
        div()
            .debug_selector(|| "pinned-todo-card".into())
            .flex_none()
            .flex()
            .flex_col()
            .px_3()
            .pt_1()
            .mb_2()
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_1()
                    .child(scroll)
                    .child(div().pt(px(3.)).child(toggle)),
            )
            .when(!collapsed, |dock| {
                dock.child(self.todo_dock.resize.handle(
                    "pinned-todo-resize",
                    "todo:resize",
                    move || measured.bounds().size.height,
                    bounds,
                    cx,
                ))
            })
            .into_any_element()
    }
}
