//! Compact list rows, section headers, dividers, keycap badges, and right-edge
//! gradient fades shared across pickers, menus, sidebars, and popovers.

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, ElementId, FocusHandle, Pixels, Rgba, SharedString,
    StyleRefinement, Window, div, linear_color_stop, linear_gradient, px,
};

use super::styles::{Radius, TextSize, hover_bg, selected_bg};
use crate::theme::{Ink, Theme};

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Compact interactive row for menus, pickers, and file/thread trees.
#[derive(IntoElement)]
pub struct ListItem {
    id: ElementId,
    selected: bool,
    disabled: bool,
    indent: Pixels,
    start_slot: Option<AnyElement>,
    end_slot: Option<AnyElement>,
    on_click: Option<ClickHandler>,
    focus: Option<FocusHandle>,
    style: StyleRefinement,
    children: Vec<AnyElement>,
}

impl ListItem {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            selected: false,
            disabled: false,
            indent: px(0.0),
            start_slot: None,
            end_slot: None,
            on_click: None,
            focus: None,
            style: StyleRefinement::default(),
            children: Vec::new(),
        }
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn indent(mut self, indent: Pixels) -> Self {
        self.indent = indent;
        self
    }

    pub fn start_slot(mut self, slot: impl IntoElement) -> Self {
        self.start_slot = Some(slot.into_any_element());
        self
    }

    pub fn end_slot(mut self, slot: impl IntoElement) -> Self {
        self.end_slot = Some(slot.into_any_element());
        self
    }

    /// Makes an actionable row a keyboard tab stop that Enter and Space click.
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
}

impl Styled for ListItem {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for ListItem {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for ListItem {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::global();
        let bg = if self.selected {
            selected_bg()
        } else {
            gpui::Rgba {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }
        };
        let hover = if self.selected {
            selected_bg()
        } else {
            hover_bg()
        };

        let mut el = div()
            .id(self.id)
            .w_full()
            .min_h(px(26.0))
            .pl(px(8.0) + self.indent)
            .pr(px(8.0))
            .py(px(3.0))
            .rounded(Radius::SM)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .bg(bg)
            .text_size(TextSize::Default.px())
            .text_color(if self.disabled {
                theme.TEXT_FAINT
            } else {
                theme.TEXT
            });

        if !self.disabled && self.on_click.is_some() {
            el = el.cursor_pointer().hover(move |s| s.bg(hover));
            if let Some(handle) = &self.focus {
                el = el
                    .track_focus(&handle.clone().tab_index(0).tab_stop(true))
                    .focus_visible(super::focus_ring);
            }
            if let Some(handler) = self.on_click {
                el = el.on_click(move |event, window, cx| handler(event, window, cx));
            }
        }

        let mut left = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .min_w_0()
            .flex_1();
        if let Some(start) = self.start_slot {
            left = left.child(start);
        }
        left = left.children(self.children);
        el = el.child(left);

        if let Some(end) = self.end_slot {
            el = el.child(div().flex_none().flex().items_center().child(end));
        }

        el.style().refine(&self.style);
        el
    }
}

/// Muted section label used above grouped rows in menus, pickers, and sidebars.
#[derive(IntoElement)]
pub struct ListHeader {
    label: SharedString,
    end_slot: Option<AnyElement>,
}

impl ListHeader {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            end_slot: None,
        }
    }

    pub fn end_slot(mut self, slot: impl IntoElement) -> Self {
        self.end_slot = Some(slot.into_any_element());
        self
    }
}

impl RenderOnce for ListHeader {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::global();
        div()
            .w_full()
            .px(px(8.0))
            .pt(px(6.0))
            .pb(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .text_size(TextSize::XSmall.px())
            .text_color(theme.TEXT_DIM)
            .child(self.label)
            .when_some(self.end_slot, |el, slot| el.child(slot))
    }
}

/// 1px hairline separator for menus, toolbars, and split panes.
#[derive(IntoElement)]
pub struct Divider {
    vertical: bool,
    length: Option<Pixels>,
}

impl Divider {
    pub fn horizontal() -> Self {
        Self {
            vertical: false,
            length: None,
        }
    }

    pub fn vertical() -> Self {
        Self {
            vertical: true,
            length: Some(px(12.0)),
        }
    }

    pub fn length(mut self, length: Pixels) -> Self {
        self.length = Some(length);
        self
    }

    /// Spans the parent's full height (vertical) or width (horizontal).
    pub fn full(mut self) -> Self {
        self.length = None;
        self
    }
}

impl RenderOnce for Divider {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let color = Theme::global().wash(Ink::Text, 0.12);
        if self.vertical {
            div()
                .flex_none()
                .w(px(1.0))
                .when_some(self.length, |el, len| el.h(len))
                .when(self.length.is_none(), |el| el.h_full())
                .bg(color)
        } else {
            div()
                .flex_none()
                .h(px(1.0))
                .when_some(self.length, |el, len| el.w(len))
                .when(self.length.is_none(), |el| el.w_full())
                .bg(color)
        }
    }
}

/// Compact keycap badge (e.g. `tab`, `⌘⇧E`) shown in menus and pickers.
#[derive(IntoElement)]
pub struct KeybindingBadge {
    keys: SharedString,
}

impl KeybindingBadge {
    pub fn new(keys: impl Into<SharedString>) -> Self {
        Self { keys: keys.into() }
    }
}

impl RenderOnce for KeybindingBadge {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::global();
        div()
            .flex_none()
            .px(px(5.0))
            .py(px(1.0))
            .rounded(Radius::SM)
            .bg(theme.wash(Ink::Text, 0.06))
            .border_1()
            .border_color(theme.wash(Ink::Text, 0.14))
            .font_family(theme.mono_family())
            .text_size(TextSize::XSmall.px())
            .text_color(theme.TEXT_DIM)
            .child(self.keys)
    }
}

/// Right-edge horizontal gradient overlay that fades clipped text smoothly into
/// `surface_bg` instead of truncating with a hard ellipsis.
#[derive(IntoElement)]
pub struct GradientFade {
    surface_bg: Rgba,
    width: Pixels,
}

impl GradientFade {
    pub fn new(surface_bg: Rgba) -> Self {
        Self {
            surface_bg,
            width: px(24.0),
        }
    }

    pub fn width(mut self, width: Pixels) -> Self {
        self.width = width;
        self
    }
}

impl RenderOnce for GradientFade {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let fade = linear_gradient(
            90.0,
            linear_color_stop(self.surface_bg.opacity(0.0), 0.0),
            linear_color_stop(self.surface_bg, 1.0),
        );
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(self.width)
            .bg(fade)
    }
}
