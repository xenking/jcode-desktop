use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, Pixels, Rgba, SharedString, StyleRefinement, Window, px};

use super::Tooltip;
use super::button::{Button, ButtonStyle};

/// A compact Delta-style square icon-only control for a toolbar or header.
///
/// Floats above the row it sits on (`occlude` + `keep_focus`), so clicking it
/// neither triggers whatever is behind it nor steals keyboard focus from the
/// active composer.
#[derive(IntoElement)]
pub struct IconButton {
    button: Button,
}

impl IconButton {
    pub fn new(id: impl Into<SharedString>, aria_label: impl Into<SharedString>) -> Self {
        let id = id.into();
        let button = Button::unlabeled(id.clone(), aria_label)
            .button_style(ButtonStyle::Ghost)
            .debug_selector(id)
            .size(px(26.0))
            .p_0()
            .occlude()
            .keep_focus();
        Self { button }
    }

    pub fn reveal_file(path: &std::path::Path) -> Self {
        let label = if cfg!(target_os = "macos") {
            "Reveal in Finder"
        } else if cfg!(target_os = "windows") {
            "Show in File Explorer"
        } else {
            "Show in file manager"
        };
        let path = path.to_owned();
        Self::new("reveal-local-file", label)
            .icon(
                include_bytes!("../../../../assets/icons/files/folder-open.svg"),
                15.,
            )
            .tooltip(Tooltip::text(label))
            .flex_none()
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                cx.reveal_path(&path);
            })
    }

    pub fn button_style(mut self, style: ButtonStyle) -> Self {
        self.button = self.button.button_style(style);
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.button = self.button.selected(selected);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.button = self.button.disabled(disabled);
        self
    }

    /// A leading SVG icon, `size` pixels square, drawn in the button's text color.
    pub fn icon(mut self, icon: &'static [u8], size: f32) -> Self {
        self.button = self.button.icon(icon).icon_size(px(size));
        self
    }

    pub fn icon_color(mut self, color: Rgba) -> Self {
        self.button = self.button.icon_color(color);
        self
    }

    pub fn icon_px(mut self, size: Pixels) -> Self {
        self.button = self.button.icon_size(size);
        self
    }

    /// A hover [`Tooltip`], whose key hint is also the accessible shortcut.
    pub fn tooltip(mut self, tooltip: Tooltip) -> Self {
        self.button = self.button.tooltip(tooltip);
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.button = self.button.on_click(handler);
        self
    }
}

impl Styled for IconButton {
    fn style(&mut self) -> &mut StyleRefinement {
        self.button.style()
    }
}

impl ParentElement for IconButton {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.button.extend(elements);
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        self.button.render(window, cx)
    }
}
