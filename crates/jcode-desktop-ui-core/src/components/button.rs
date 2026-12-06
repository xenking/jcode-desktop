//! Delta-style buttons: [`Button`], [`ButtonStyle`], and [`SplitButton`].
//!
//! Compact `rounded_md` controls with consistent hover, selected, disabled,
//! focus-ring, and accessibility semantics derived from [`Theme::global`].

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, ElementId, FocusHandle, MouseButton, Pixels, Rgba, Role,
    SharedString, StyleRefinement, Window, div, px, svg,
};

use super::styles::{IconSize, Radius, TextSize, accent_tint_bg, hover_bg, selected_bg};
use super::{Tooltip, focus_ring};
use crate::theme::{Ink, Theme};

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Visual treatment for a [`Button`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonStyle {
    /// Quiet toolbar button with no fill until hovered or selected.
    #[default]
    Ghost,
    /// Subtle filled button for secondary actions and footer controls.
    Subtle,
    /// Bordered button for compact inline actions (e.g. Send, Check).
    Outlined,
    /// Accent-tinted button for active/primary actions.
    Accent,
    /// Solid accent fill for the one primary action of a surface (Send).
    Primary,
    /// Destructive action styling.
    Danger,
}

/// Compact Delta-style button with optional leading icon, label, trailing
/// children, selected highlight, tooltip, and keyboard accessibility.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    style_variant: ButtonStyle,
    label: Option<SharedString>,
    aria_label: Option<SharedString>,
    icon: Option<&'static [u8]>,
    icon_size: Pixels,
    icon_color: Option<Rgba>,
    text_size: TextSize,
    selected: bool,
    disabled: bool,
    occlude: bool,
    keep_focus: bool,
    tooltip: Option<Tooltip>,
    selector: Option<SharedString>,
    focus: Option<FocusHandle>,
    on_click: Option<ClickHandler>,
    style: StyleRefinement,
    children: Vec<AnyElement>,
}

impl Button {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            style_variant: ButtonStyle::Ghost,
            label: Some(label.into()),
            aria_label: None,
            icon: None,
            icon_size: IconSize::Small.px(),
            icon_color: None,
            text_size: TextSize::Small,
            selected: false,
            disabled: false,
            occlude: false,
            keep_focus: false,
            tooltip: None,
            selector: None,
            focus: None,
            on_click: None,
            style: StyleRefinement::default(),
            children: Vec::new(),
        }
    }

    pub fn unlabeled(id: impl Into<ElementId>, aria_label: impl Into<SharedString>) -> Self {
        let mut button = Self::new(id, "");
        button.label = None;
        button.aria_label = Some(aria_label.into());
        button
    }

    pub fn button_style(mut self, variant: ButtonStyle) -> Self {
        self.style_variant = variant;
        self
    }

    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = Some(label.into());
        self
    }

    pub fn icon(mut self, icon: &'static [u8]) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn icon_size(mut self, size: Pixels) -> Self {
        self.icon_size = size;
        self
    }

    pub fn icon_color(mut self, color: Rgba) -> Self {
        self.icon_color = Some(color);
        self
    }

    pub fn text_size(mut self, size: TextSize) -> Self {
        self.text_size = size;
        self
    }

    /// Highlights the button as active (e.g. while its popover is open).
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn occlude(mut self) -> Self {
        self.occlude = true;
        self
    }

    /// Stops mouse-down propagation so clicking a toolbar button does not
    /// steal focus from the active composer.
    pub fn keep_focus(mut self) -> Self {
        self.keep_focus = true;
        self
    }

    pub fn tooltip(mut self, tooltip: Tooltip) -> Self {
        self.tooltip = Some(tooltip);
        self
    }

    pub fn debug_selector(mut self, selector: impl Into<SharedString>) -> Self {
        self.selector = Some(selector.into());
        self
    }

    pub fn track_focus(mut self, handle: &FocusHandle) -> Self {
        self.focus = Some(handle.clone());
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// Accessible name announced for this button.
    pub fn accessible_label(&self) -> SharedString {
        self.aria_label
            .clone()
            .or_else(|| self.label.clone())
            .unwrap_or_default()
    }
}

impl Styled for Button {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for Button {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Button {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::global();
        let actionable = !self.disabled && self.on_click.is_some();
        let a11y_label = self.accessible_label();

        let (base_bg, hover_fill, text_color, border_color) = match self.style_variant {
            ButtonStyle::Ghost => {
                if self.selected {
                    (accent_tint_bg(), accent_tint_bg(), theme.ACCENT, None)
                } else {
                    (
                        gpui::Rgba {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 0.0,
                        },
                        hover_bg(),
                        theme.TEXT,
                        None,
                    )
                }
            }
            ButtonStyle::Subtle => {
                let bg = if self.selected {
                    selected_bg()
                } else {
                    theme.wash(Ink::Text, 0.06)
                };
                (bg, selected_bg(), theme.TEXT, None)
            }
            ButtonStyle::Outlined => {
                let bg = if self.selected {
                    accent_tint_bg()
                } else {
                    theme.wash(Ink::Text, 0.03)
                };
                let fg = if self.selected {
                    theme.ACCENT
                } else {
                    theme.TEXT
                };
                (bg, hover_bg(), fg, Some(theme.PANEL_BORDER))
            }
            ButtonStyle::Accent => (
                accent_tint_bg(),
                theme.wash(Ink::Accent, 0.24),
                theme.ACCENT,
                Some(theme.wash(Ink::Accent, 0.35)),
            ),
            ButtonStyle::Primary => (theme.ACCENT, theme.wash(Ink::Accent, 0.86), theme.BG, None),
            ButtonStyle::Danger => (
                theme.wash(Ink::Error, 0.14),
                theme.wash(Ink::Error, 0.22),
                theme.ERROR,
                Some(theme.wash(Ink::Error, 0.35)),
            ),
        };

        let effective_text = if self.disabled {
            theme.TEXT_FAINT
        } else {
            text_color
        };
        let effective_icon = if self.disabled {
            theme.TEXT_FAINT
        } else {
            self.icon_color.unwrap_or(effective_text)
        };

        let mut el = div()
            .id(self.id)
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .h(px(24.0))
            .px(px(6.0))
            .rounded(Radius::MD)
            .bg(base_bg)
            .text_size(self.text_size.px())
            .text_color(effective_text)
            .whitespace_nowrap()
            .role(Role::Button)
            .aria_label(a11y_label);

        if let Some(border) = border_color {
            el = el.border_1().border_color(border);
        }

        if let Some(selector) = self.selector {
            el = el.debug_selector(move || selector.to_string());
        }

        if self.occlude {
            el = el.occlude();
        }

        if self.keep_focus {
            el = el.on_mouse_down(MouseButton::Left, |_, window, _| {
                window.prevent_default();
            });
        }

        if !self.disabled {
            el = match &self.focus {
                Some(handle) => el.track_focus(&handle.clone().tab_index(0).tab_stop(true)),
                None => el.tab_index(0),
            }
            .focus_visible(focus_ring);
        }

        if actionable {
            el = el
                .cursor_pointer()
                .hover(move |s| s.bg(hover_fill));
            if let Some(handler) = self.on_click {
                el = el.on_click(move |event, window, cx| handler(event, window, cx));
            }
        } else if self.disabled {
            el = el.opacity(0.55);
        }

        if let Some(tooltip) = self.tooltip {
            if let Some(hint) = tooltip.key_hint_text() {
                el = el.aria_keyshortcuts(hint);
            }
            el = el.tooltip(tooltip.builder());
        }

        if let Some(icon_bytes) = self.icon {
            let size = self.icon_size;
            el = el.child(
                svg()
                    .data(icon_bytes)
                    .size(size)
                    .flex_none()
                    .text_color(effective_icon),
            );
        }

        if let Some(label) = self.label {
            el = el.child(label);
        }

        el = el.children(self.children);
        el.style().refine(&self.style);
        el
    }
}

/// Two adjacent controls joined by a subtle vertical divider (for example, an
/// icon action paired with a dropdown trigger).
#[derive(IntoElement)]
pub struct SplitButton {
    left: AnyElement,
    right: AnyElement,
    style: StyleRefinement,
}

impl SplitButton {
    pub fn new(left: impl IntoElement, right: impl IntoElement) -> Self {
        Self {
            left: left.into_any_element(),
            right: right.into_any_element(),
            style: StyleRefinement::default(),
        }
    }
}

impl Styled for SplitButton {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for SplitButton {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::global();
        let mut el = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .child(self.left)
            .child(
                div()
                    .w(px(1.0))
                    .h(px(12.0))
                    .bg(theme.wash(Ink::Text, 0.14)),
            )
            .child(self.right);
        el.style().refine(&self.style);
        el
    }
}
