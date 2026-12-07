//! Jcode Desktop's Delta/Zed-inspired component layer.
//!
//! Shared visual tokens ([`styles`]), buttons ([`Button`], [`IconButton`],
//! [`SplitButton`]), floating overlays ([`Popover`], [`anchored_popover`],
//! [`ContextMenu`]), list primitives ([`ListItem`], [`ListHeader`],
//! [`Divider`], [`KeybindingBadge`], [`GradientFade`]), and the segmented
//! [`ToggleButtonGroup`] live here once and derive all colors from
//! [`Theme::global`].

mod button;
mod context_menu;
mod icon_button;
mod list;
pub mod menu;
mod pill;
mod popover;
pub mod styles;
mod toggle_group;
mod tooltip;

pub use button::{Button, ButtonStyle, SplitButton};
pub use context_menu::{ContextMenu, ContextMenuEntry, ContextMenuItem};
pub use icon_button::IconButton;
pub use list::{Divider, GradientFade, KeybindingBadge, ListHeader, ListItem};
pub use pill::{Pill, PillSemantics, PillVariant};
pub use popover::{Popover, anchored_popover};
pub use toggle_group::{ToggleButtonGroup, ToggleSegment};
pub use tooltip::Tooltip;

use crate::theme::Theme;
use gpui::{BoxShadow, StyleRefinement, Styled, px};

/// The keyboard focus ring shared by every interactive component. Pass it to
/// `focus_visible`, so pointer clicks never show it.
pub fn focus_ring(style: StyleRefinement) -> StyleRefinement {
    style.shadow(vec![
        BoxShadow::new(px(0.), px(0.), crate::theme::to_hsla(Theme::global().TEXT))
            .spread_radius(px(2.))
            .inset(),
    ])
}

#[cfg(test)]
mod tests;
