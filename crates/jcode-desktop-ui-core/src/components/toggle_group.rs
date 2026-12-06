//! Delta-style segmented control: a few mutually exclusive icon options in one
//! recessed track, the chosen one filled.

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, ElementId, MouseButton, Pixels, Role, SharedString,
    StyleRefinement, Toggled, Window, div, px, svg,
};

use super::styles::{Radius, hover_bg, selected_bg};
use super::{Tooltip, focus_ring};
use crate::theme::{Ink, Theme};

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Inset between the track and its segments.
const TRACK_INSET: Pixels = px(2.0);
/// Space between neighbouring segments.
const SEGMENT_GAP: Pixels = px(1.0);

/// One option of a [`ToggleButtonGroup`]: an icon whose tooltip names it.
pub struct ToggleSegment {
    id: SharedString,
    icon: &'static [u8],
    label: SharedString,
    tooltip: Option<Tooltip>,
    selected: bool,
    on_click: Option<ClickHandler>,
}

impl ToggleSegment {
    /// `id` is both the element id and the debug selector; `label` is the
    /// accessible name and the default tooltip.
    pub fn new(
        id: impl Into<SharedString>,
        icon: &'static [u8],
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            icon,
            label: label.into(),
            tooltip: None,
            selected: false,
            on_click: None,
        }
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn tooltip(mut self, tooltip: Tooltip) -> Self {
        self.tooltip = Some(tooltip);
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

/// A compact segmented control (`Radius::MD` track, `Radius::SM` segments)
/// for toolbars. Segments are radio buttons: the selected one carries a
/// neutral fill and full-strength ink, the rest stay quiet until hovered.
///
/// Pressing a segment never takes keyboard focus from the active editor, and
/// does not reach the row behind it. [`ParentElement`] children are appended
/// to the track (for example, positioned markers).
#[derive(IntoElement)]
pub struct ToggleButtonGroup {
    id: ElementId,
    aria_label: SharedString,
    selector: Option<SharedString>,
    segment_width: Pixels,
    icon_size: Pixels,
    segments: Vec<ToggleSegment>,
    style: StyleRefinement,
    children: Vec<AnyElement>,
}

impl ToggleButtonGroup {
    pub fn new(id: impl Into<ElementId>, aria_label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            aria_label: aria_label.into(),
            selector: None,
            segment_width: px(20.0),
            icon_size: px(13.0),
            segments: Vec::new(),
            style: StyleRefinement::default(),
            children: Vec::new(),
        }
    }

    pub fn debug_selector(mut self, selector: impl Into<SharedString>) -> Self {
        self.selector = Some(selector.into());
        self
    }

    pub fn segment(mut self, segment: ToggleSegment) -> Self {
        self.segments.push(segment);
        self
    }

    pub fn segment_width(mut self, width: Pixels) -> Self {
        self.segment_width = width;
        self
    }

    pub fn icon_size(mut self, size: Pixels) -> Self {
        self.icon_size = size;
        self
    }

    /// The track's laid-out width, so a row that squeezes its neighbours can
    /// keep room for every segment.
    pub fn width(&self) -> Pixels {
        let count = self.segments.len() as f32;
        TRACK_INSET * 2.0 + self.segment_width * count + SEGMENT_GAP * (count - 1.0).max(0.0)
    }
}

impl Styled for ToggleButtonGroup {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for ToggleButtonGroup {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for ToggleButtonGroup {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::global();
        let width = self.width();
        let quiet = theme.composer_secondary();
        let segments = self.segments.into_iter().map(|segment| {
            let selector = segment.id.clone();
            let selected = segment.selected;
            let tooltip = segment
                .tooltip
                .unwrap_or_else(|| Tooltip::text(segment.label.clone()));
            let mut el = div()
                .id(ElementId::Name(segment.id))
                .debug_selector(move || selector.to_string())
                .flex_none()
                .h_full()
                .w(self.segment_width)
                .flex()
                .items_center()
                .justify_center()
                .rounded(Radius::SM)
                .role(Role::RadioButton)
                .aria_label(segment.label)
                .aria_toggled(if selected {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .tab_index(0)
                .focus_visible(focus_ring)
                .cursor_pointer()
                .when(selected, |el| el.bg(selected_bg()))
                .when(!selected, |el| el.hover(|el| el.bg(hover_bg())))
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .child(
                    svg()
                        .data(segment.icon)
                        .size(self.icon_size)
                        .flex_none()
                        .text_color(if selected { theme.TEXT } else { quiet }),
                );
            if let Some(hint) = tooltip.key_hint_text() {
                el = el.aria_keyshortcuts(hint);
            }
            el = el.tooltip(tooltip.builder());
            if let Some(handler) = segment.on_click {
                el = el.on_click(move |event, window, cx| handler(event, window, cx));
            }
            el
        });
        let mut el = div()
            .id(self.id)
            .flex_none()
            .w(width)
            .flex()
            .items_center()
            .gap(SEGMENT_GAP)
            .p(TRACK_INSET)
            .rounded(Radius::MD)
            .bg(theme.wash(Ink::Text, 0.05))
            .role(Role::RadioGroup)
            .aria_label(self.aria_label)
            .children(segments)
            .children(self.children);
        if let Some(selector) = self.selector {
            el = el.debug_selector(move || selector.to_string());
        }
        el.style().refine(&self.style);
        el
    }
}
