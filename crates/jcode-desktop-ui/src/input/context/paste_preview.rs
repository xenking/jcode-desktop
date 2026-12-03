//! Full-size preview for a composer image chip.
use super::*;
use std::{cell::Cell, rc::Rc};

pub(super) const PREVIEW_ERROR: &str =
    "Cannot preview this image. The file may be damaged or in an unsupported format.";

pub(super) type MeasuredBounds = Rc<Cell<Option<Bounds<Pixels>>>>;

pub(super) struct Preview {
    pub index: usize,
    dimensions: std::cell::OnceCell<Option<(u32, u32)>>,
}

impl Preview {
    pub fn new(index: usize) -> Self {
        Self {
            index,
            dimensions: std::cell::OnceCell::new(),
        }
    }
}

pub(super) fn bounds_marker(bounds: MeasuredBounds) -> gpui::AnyElement {
    gpui::canvas(|_, _, _| (), move |rect, _, _, _| bounds.set(Some(rect)))
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element()
}

impl PromptInput {
    pub(super) fn close_attachment_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.attachment_preview = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(crate) fn paste_preview_panel_marker(&self) -> gpui::AnyElement {
        bounds_marker(self.preview_panel_bounds.clone())
    }

    pub(super) fn render_paste_preview(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let preview = self.attachment_preview.as_ref()?;
        let index = preview.index;
        let attachment = self.attachments.get(index)?;
        let (image, encoded) = match &attachment.payload {
            AttachmentPayload::Image {
                preview, encoded, ..
            } => (preview, encoded),
            AttachmentPayload::File {
                image: Some(image), ..
            } => (&image.preview, &image.encoded),
            _ => return None,
        };
        let image = image.clone();
        let viewport = window.viewport_size();
        let dimensions = *preview
            .dimensions
            .get_or_init(|| crate::image_modal::dimensions(encoded));
        let dialog_size = crate::image_modal::dialog_size(viewport, dimensions);
        let dialog = div()
            .id("paste-image-preview-dialog")
            .debug_selector(|| "paste-image-preview-dialog".into())
            .w(dialog_size.width)
            .h(dialog_size.height)
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(Theme::global().PANEL_BG)
            .rounded_lg()
            .border_1()
            .border_color(Theme::global().PANEL_BORDER_FOCUS)
            .shadow_lg()
            .occlude()
            .key_context(crate::menu::CONTEXT)
            .on_action(cx.listener(|this, _: &crate::menu::Cancel, window, cx| {
                this.close_attachment_preview(window, cx);
            }))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if crate::keyboard::tab_direction(event).is_some() {
                    let next = if this.preview_close_focus.is_focused(window) {
                        &this.preview_remove_focus
                    } else {
                        &this.preview_close_focus
                    };
                    window.focus(next, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_color(Theme::global().TEXT_DIM)
                    .child("Image preview")
                    .child(
                        crate::keyboard::tracked_button(
                            div().id("paste-image-preview-remove"),
                            &self.preview_remove_focus,
                        )
                        .debug_selector(|| "paste-image-preview-remove".into())
                        .px_3()
                        .py_1()
                        .cursor_pointer()
                        .hover(|style| style.bg(Theme::global().QUOTE_BG))
                        .child("Remove")
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.remove_attachment(index, cx);
                                window.focus(&this.focus_handle, cx);
                                cx.stop_propagation();
                            },
                        )),
                    )
                    .child(
                        crate::keyboard::tracked_button(
                            div().id("paste-image-preview-close"),
                            &self.preview_close_focus,
                        )
                        .debug_selector(|| "paste-image-preview-close".into())
                        .rounded_full()
                        .px_3()
                        .py_1()
                        .cursor_pointer()
                        .hover(|style| style.bg(Theme::global().QUOTE_BG))
                        .child("Close ×")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_attachment_preview(window, cx);
                            cx.stop_propagation();
                        })),
                    ),
            )
            .child(
                img(crate::image_cache::source(image))
                    .debug_selector(|| "paste-image-preview-content".into())
                    .with_fallback(|| {
                        div()
                            .debug_selector(|| "paste-image-preview-error".into())
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_center()
                            .text_color(Theme::global().TEXT_DIM)
                            .child(PREVIEW_ERROR)
                            .into_any_element()
                    })
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .object_fit(gpui::ObjectFit::Contain),
            );
        let overlay = div()
            .id("paste-image-preview")
            .debug_selector(|| "paste-image-preview".into())
            .w(viewport.width)
            .h(viewport.height)
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::black().opacity(0.6))
            .occlude()
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, window, cx| {
                this.close_attachment_preview(window, cx);
                cx.stop_propagation();
            }))
            .child(dialog);
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(point(px(0.), px(0.)))
                    .child(overlay),
            )
            .with_priority(90)
            .into_any_element(),
        )
    }
}
