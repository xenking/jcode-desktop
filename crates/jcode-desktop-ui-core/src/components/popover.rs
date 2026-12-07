//! Floating popover surface and anchored overlay helpers.
//!
//! [`Popover`] provides Delta's elevated container (opaque background, 1px
//! border, `rounded_lg`, elevation shadow, `occlude()`). [`anchored_popover`]
//! mounts any popover in GPUI's deferred overlay layer snapped to the window.

use gpui::prelude::*;
use gpui::{
    Anchor, AnyElement, App, Deferred, Pixels, Point, StyleRefinement, Window, anchored, deferred,
    div, px,
};

use super::styles::{Elevation, Radius};
use crate::theme::Theme;

/// Elevated floating container for menus, pickers, and breakdown cards.
#[derive(IntoElement)]
pub struct Popover {
    style: StyleRefinement,
    children: Vec<AnyElement>,
}

impl Popover {
    pub fn new() -> Self {
        Self {
            style: StyleRefinement::default(),
            children: Vec::new(),
        }
    }
}

impl Default for Popover {
    fn default() -> Self {
        Self::new()
    }
}

impl Styled for Popover {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for Popover {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Popover {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::global();
        let mut el = div()
            .flex()
            .flex_col()
            .rounded(Radius::LG)
            .bg(Elevation::Elevated.bg(theme))
            .border_1()
            .border_color(Elevation::Elevated.border(theme))
            .shadow(Elevation::Elevated.shadow())
            .text_color(theme.TEXT)
            .occlude()
            .children(self.children);
        el.style().refine(&self.style);
        el
    }
}

/// Mounts `content` in GPUI's deferred layer anchored to `corner` and snapped
/// inside the window bounds with an 8px safety margin.
pub fn anchored_popover(
    anchor_corner: Anchor,
    position: Option<Point<Pixels>>,
    content: impl IntoElement,
) -> Deferred {
    let mut overlay = anchored()
        .anchor(anchor_corner)
        .snap_to_window_with_margin(px(8.0));
    if let Some(pos) = position {
        overlay = overlay.position(pos);
    }
    deferred(overlay.child(content)).with_priority(80)
}
