//! Keyboard-navigable Delta-style context menu (`Render` + `Focusable`).
//!
//! Supports section headers, selectable entries with optional muted detail
//! (e.g. `(default)`), checkmark indicator, trailing keycap hint, separators,
//! and custom embedded blocks (such as the Context Window meter).

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, DismissEvent, EventEmitter, FocusHandle, Focusable, KeyDownEvent,
    Pixels, Rgba, SharedString, Window, div, px, svg,
};

use super::list::{Divider, KeybindingBadge, ListHeader, ListItem};
use super::popover::Popover;
use super::styles::{IconSize, TextSize};
use crate::theme::Theme;

type EntryHandler = Rc<dyn Fn(&mut Window, &mut App) + 'static>;
type CustomBuilder = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement + 'static>;

/// One entry in a [`ContextMenu`].
pub struct ContextMenuEntry {
    pub label: SharedString,
    pub detail: Option<SharedString>,
    pub icon: Option<&'static [u8]>,
    /// Ink for `icon`; the menu's dim chrome ink when unset.
    pub icon_color: Option<Rgba>,
    pub checked: bool,
    pub disabled: bool,
    pub keybinding: Option<SharedString>,
    pub debug_selector: Option<SharedString>,
    pub on_select: EntryHandler,
}

impl ContextMenuEntry {
    pub fn new(
        label: impl Into<SharedString>,
        on_select: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            detail: None,
            icon: None,
            icon_color: None,
            checked: false,
            disabled: false,
            keybinding: None,
            debug_selector: None,
            on_select: Rc::new(on_select),
        }
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn icon(mut self, icon: &'static [u8]) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Draw the icon in its own ink (e.g. a level's heat color).
    pub fn icon_color(mut self, color: Rgba) -> Self {
        self.icon_color = Some(color);
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn keybinding(mut self, keys: impl Into<SharedString>) -> Self {
        self.keybinding = Some(keys.into());
        self
    }

    /// Test selector on the entry's label, for clicking a specific row.
    pub fn debug_selector(mut self, selector: impl Into<SharedString>) -> Self {
        self.debug_selector = Some(selector.into());
        self
    }
}

/// Items that compose a [`ContextMenu`].
pub enum ContextMenuItem {
    Header(SharedString),
    Entry(ContextMenuEntry),
    Separator,
    Custom(CustomBuilder),
}

/// Delta-style keyboard-navigable menu rendered inside a [`Popover`].
pub struct ContextMenu {
    items: Vec<ContextMenuItem>,
    selected_index: Option<usize>,
    min_width: Pixels,
    debug_selector: Option<SharedString>,
    focus_handle: FocusHandle,
}

impl EventEmitter<DismissEvent> for ContextMenu {}

impl Focusable for ContextMenu {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ContextMenu {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            items: Vec::new(),
            selected_index: None,
            min_width: px(200.0),
            debug_selector: None,
            focus_handle: cx.focus_handle(),
        }
    }

    pub fn min_width(mut self, width: Pixels) -> Self {
        self.min_width = width;
        self
    }

    pub fn debug_selector(mut self, selector: impl Into<SharedString>) -> Self {
        self.debug_selector = Some(selector.into());
        self
    }

    /// Labels of the checked entries, in order.
    pub fn checked_labels(&self) -> Vec<String> {
        self.items
            .iter()
            .filter_map(|item| match item {
                ContextMenuItem::Entry(entry) if entry.checked => Some(entry.label.to_string()),
                _ => None,
            })
            .collect()
    }

    /// Pre-selects the first checked selectable entry (or the first selectable
    /// entry if none is checked), so arrow keys start from the active value.
    pub fn select_checked(mut self) -> Self {
        let checked = self.items.iter().enumerate().find_map(|(idx, item)| {
            matches!(item, ContextMenuItem::Entry(entry) if entry.checked && !entry.disabled)
                .then_some(idx)
        });
        self.selected_index =
            checked.or_else(|| (0..self.items.len()).find(|&idx| self.is_selectable(idx)));
        self
    }

    pub fn header(mut self, label: impl Into<SharedString>) -> Self {
        self.items.push(ContextMenuItem::Header(label.into()));
        self
    }

    pub fn entry(mut self, entry: ContextMenuEntry) -> Self {
        self.items.push(ContextMenuItem::Entry(entry));
        self
    }

    pub fn separator(mut self) -> Self {
        self.items.push(ContextMenuItem::Separator);
        self
    }

    pub fn custom(
        mut self,
        render: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.items.push(ContextMenuItem::Custom(Rc::new(render)));
        self
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.selected_index
    }

    fn is_selectable(&self, index: usize) -> bool {
        matches!(
            self.items.get(index),
            Some(ContextMenuItem::Entry(entry)) if !entry.disabled
        )
    }

    pub fn select_next(&mut self, cx: &mut Context<Self>) {
        if self.items.is_empty() {
            return;
        }
        let start = self.selected_index.map_or(0, |i| (i + 1) % self.items.len());
        for offset in 0..self.items.len() {
            let idx = (start + offset) % self.items.len();
            if self.is_selectable(idx) {
                self.selected_index = Some(idx);
                cx.notify();
                return;
            }
        }
    }

    pub fn select_prev(&mut self, cx: &mut Context<Self>) {
        if self.items.is_empty() {
            return;
        }
        let len = self.items.len();
        let start = self
            .selected_index
            .map_or(len - 1, |i| (i + len - 1) % len);
        for offset in 0..len {
            let idx = (start + len - offset) % len;
            if self.is_selectable(idx) {
                self.selected_index = Some(idx);
                cx.notify();
                return;
            }
        }
    }

    pub fn select_first(&mut self, cx: &mut Context<Self>) {
        if let Some(idx) = (0..self.items.len()).find(|&i| self.is_selectable(i)) {
            self.selected_index = Some(idx);
            cx.notify();
        }
    }

    pub fn select_last(&mut self, cx: &mut Context<Self>) {
        if let Some(idx) = (0..self.items.len()).rev().find(|&i| self.is_selectable(i)) {
            self.selected_index = Some(idx);
            cx.notify();
        }
    }

    pub fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(idx) = self.selected_index else {
            return;
        };
        let Some(ContextMenuItem::Entry(entry)) = self.items.get(idx) else {
            return;
        };
        if entry.disabled {
            return;
        }
        let handler = entry.on_select.clone();
        cx.emit(DismissEvent);
        handler(window, cx);
    }

    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "down" => {
                self.select_next(cx);
                cx.stop_propagation();
            }
            "up" => {
                self.select_prev(cx);
                cx.stop_propagation();
            }
            "home" => {
                self.select_first(cx);
                cx.stop_propagation();
            }
            "end" => {
                self.select_last(cx);
                cx.stop_propagation();
            }
            "enter" => {
                self.confirm(window, cx);
                cx.stop_propagation();
            }
            "escape" => {
                self.dismiss(cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }
}

impl Render for ContextMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::global();
        let mut content = Popover::new()
            .min_w(self.min_width)
            .p(px(4.0))
            .gap(px(1.0));

        for (idx, item) in self.items.iter().enumerate() {
            match item {
                ContextMenuItem::Header(label) => {
                    content = content.child(ListHeader::new(label.clone()));
                }
                ContextMenuItem::Separator => {
                    content = content.child(div().py(px(4.0)).child(Divider::horizontal()));
                }
                ContextMenuItem::Custom(builder) => {
                    content = content.child(builder(window, cx));
                }
                ContextMenuItem::Entry(entry) => {
                    let is_selected = self.selected_index == Some(idx);
                    let handler = entry.on_select.clone();
                    let entity = cx.entity().clone();
                    let mut row = ListItem::new(("context-menu-item", idx))
                        .selected(is_selected)
                        .disabled(entry.disabled);

                    if let Some(icon) = entry.icon {
                        row = row.start_slot(
                            svg()
                                .data(icon)
                                .size(IconSize::Small.px())
                                .flex_none()
                                .text_color(if entry.disabled {
                                    theme.TEXT_FAINT
                                } else {
                                    entry.icon_color.unwrap_or(theme.TEXT_DIM)
                                }),
                        );
                    }

                    let mut label_row = div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(entry.label.clone());
                    if let Some(selector) = entry.debug_selector.clone() {
                        label_row = label_row.debug_selector(move || selector.to_string());
                    }
                    if let Some(detail) = &entry.detail {
                        label_row = label_row.child(
                            div()
                                .text_size(TextSize::Small.px())
                                .text_color(theme.TEXT_DIM)
                                .child(detail.clone()),
                        );
                    }
                    row = row.child(label_row);

                    if entry.checked || entry.keybinding.is_some() {
                        let mut end = div().flex().flex_row().items_center().gap(px(8.0));
                        if let Some(keys) = &entry.keybinding {
                            end = end.child(KeybindingBadge::new(keys.clone()));
                        }
                        if entry.checked {
                            end = end.child(
                                div()
                                    .text_size(TextSize::Small.px())
                                    .text_color(theme.ACCENT)
                                    .child("✓"),
                            );
                        }
                        row = row.end_slot(end);
                    }

                    if !entry.disabled {
                        row = row.on_click(move |_, window, cx| {
                            entity.update(cx, |_, cx| cx.emit(DismissEvent));
                            handler(window, cx);
                        });
                    }

                    content = content.child(row);
                }
            }
        }

        let mut root = div()
            .key_context("menu")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .child(content);
        if let Some(selector) = self.debug_selector.clone() {
            root = root.debug_selector(move || selector.to_string());
        }
        root
    }
}
