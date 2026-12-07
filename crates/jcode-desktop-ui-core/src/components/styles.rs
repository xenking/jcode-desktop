//! Visual tokens for Delta-style components layered over [`Theme::global`].
//!
//! All colors derive from the active [`Palette`], so switching any theme preset
//! updates every surface, border, button, and popover automatically.

use gpui::{BoxShadow, Pixels, Rgba, hsla, point, px};

use crate::theme::{Ink, Palette, Theme};

/// Corner radius scale matching Delta's compact geometry.
pub struct Radius;

impl Radius {
    /// Inline badges, keycaps, list rows, and tight toolbar chips.
    pub const SM: Pixels = px(4.0);
    /// Standard buttons, icon buttons, inputs, and segmented controls.
    pub const MD: Pixels = px(6.0);
    /// Popovers, context menus, and floating cards.
    pub const LG: Pixels = px(8.0);
}

/// Text size scale for compact chrome and popovers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextSize {
    /// 11px — section headers, keycaps, compact metadata.
    XSmall,
    /// 12px — toolbar labels, secondary details, compact list rows.
    Small,
    /// 13px — default menu items, buttons, and picker rows.
    #[default]
    Default,
    /// 14px — popover titles and emphasized labels.
    Large,
}

impl TextSize {
    pub const fn px(self) -> Pixels {
        match self {
            Self::XSmall => px(11.0),
            Self::Small => px(12.0),
            Self::Default => px(13.0),
            Self::Large => px(14.0),
        }
    }
}

/// Icon size scale aligned with [`TextSize`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IconSize {
    XSmall,
    Small,
    #[default]
    Default,
    Large,
}

impl IconSize {
    pub const fn px(self) -> Pixels {
        match self {
            Self::XSmall => px(12.0),
            Self::Small => px(14.0),
            Self::Default => px(16.0),
            Self::Large => px(18.0),
        }
    }
}

/// Surface elevation levels for panels, popovers, and modal overlays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Elevation {
    /// Flat panel or sidebar surface.
    Surface,
    /// Floating popover, context menu, or hover card.
    Elevated,
    /// Top-level modal dialog or command palette.
    Modal,
}

impl Elevation {
    pub fn bg(self, theme: &Palette) -> Rgba {
        match self {
            Self::Surface => theme.PANEL_BG,
            Self::Elevated | Self::Modal => theme.popover_background(),
        }
    }

    pub fn border(self, theme: &Palette) -> Rgba {
        match self {
            Self::Surface => theme.PANEL_BORDER,
            Self::Elevated | Self::Modal => theme.PANEL_BORDER,
        }
    }

    pub fn shadow(self) -> Vec<BoxShadow> {
        match self {
            Self::Surface => Vec::new(),
            Self::Elevated => vec![BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.36),
                offset: point(px(0.0), px(4.0)),
                blur_radius: px(16.0),
                spread_radius: px(0.0),
                inset: false,
            }],
            Self::Modal => vec![BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.48),
                offset: point(px(0.0), px(8.0)),
                blur_radius: px(28.0),
                spread_radius: px(0.0),
                inset: false,
            }],
        }
    }
}

/// Subtle hover fill derived from the active theme's text ink.
pub fn hover_bg() -> Rgba {
    Theme::global().wash(Ink::Text, 0.07)
}

/// Active/selected row fill derived from the active theme's text ink.
pub fn selected_bg() -> Rgba {
    Theme::global().wash(Ink::Text, 0.11)
}

/// Accent-tinted background for an open popover trigger or active toggle.
pub fn accent_tint_bg() -> Rgba {
    Theme::global().wash(Ink::Accent, 0.16)
}
