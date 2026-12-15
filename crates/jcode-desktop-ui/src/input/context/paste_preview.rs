//! Full-size preview for a composer image chip.
use super::*;
use std::{cell::Cell, rc::Rc};

pub(super) const PREVIEW_ERROR: &str =
    "Cannot preview this image. The file may be damaged or in an unsupported format.";

pub(super) type MeasuredBounds = Rc<Cell<Option<Bounds<Pixels>>>>;

pub(super) struct Preview {
    pub index: usize,
    document: std::cell::OnceCell<String>,
    dimensions: std::cell::OnceCell<Option<(u32, u32)>>,
}

impl Preview {
    pub fn new(index: usize) -> Self {
        Self {
            index,
            dimensions: std::cell::OnceCell::new(),
            document: std::cell::OnceCell::new(),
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
        if let Some(text) = attachment.pasted_text() {
            return Some(self.render_text_preview(index, text, window, cx));
        }
        if let Some((_, data)) = attachment.document() {
            let text = preview.document.get_or_init(|| {
                use base64::Engine as _;
                let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) else {
                    return "Could not decode this attachment.".into();
                };
                let Ok(text) = String::from_utf8(bytes) else {
                    return "Binary file. The original bytes will be attached.".into();
                };
                if text.contains('\0') {
                    return "Binary file. The original bytes will be attached.".into();
                }
                if text.len() > 64 * 1024 {
                    return format!(
                        "{}\n\n… Preview truncated. The full file will be attached.",
                        &text[..text.floor_char_boundary(64 * 1024)]
                    );
                }
                text
            });
            return Some(self.render_text_preview(index, text, window, cx));
        }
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
            .on_scroll(|_, _, cx| cx.stop_propagation())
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
            .on_scroll(|_, _, cx| cx.stop_propagation())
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

    fn render_text_preview(
        &self,
        index: usize,
        text: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let viewport = window.viewport_size();
        let theme = Theme::global();
        let action = |id, label, focus| {
            crate::keyboard::tracked_button(div().id(id), focus)
                .rounded_full()
                .px_3()
                .py_1()
                .bg(theme.QUOTE_BG)
                .cursor_pointer()
                .child(label)
        };
        let filename = self.attachments[index]
            .document()
            .map(|(name, _)| name.to_owned());
        let document = filename.is_some();
        let dialog = div()
            .id("paste-text-preview-dialog")
            .debug_selector(|| "paste-text-preview-dialog".into())
            .w((viewport.width * 0.8).min(px(850.)))
            .max_h(viewport.height * 0.72)
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(theme.PANEL_BG)
            .rounded_xl()
            .border_1()
            .border_color(theme.PANEL_BORDER_FOCUS)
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
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(filename.unwrap_or_else(|| "Pasted text".into())),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                action(
                                    "paste-text-inline",
                                    if document { "Remove" } else { "Make inline" },
                                    &self.preview_remove_focus,
                                )
                                .debug_selector(|| "paste-text-inline".into())
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        if document {
                                            this.close_attachment_preview(window, cx);
                                            this.remove_attachment(index, cx);
                                            cx.stop_propagation();
                                            return;
                                        }
                                        let Some(attachment) = this.attachments.get(index) else {
                                            return;
                                        };
                                        let Some(range) = this.chip_range(attachment) else {
                                            return;
                                        };
                                        let Some(text) =
                                            attachment.pasted_text().map(str::to_owned)
                                        else {
                                            return;
                                        };
                                        this.close_attachment_preview(window, cx);
                                        this.replace_editor_text(range, &text, None, cx);
                                        cx.stop_propagation();
                                    },
                                )),
                            )
                            .child(
                                action("paste-text-close", "Close", &self.preview_close_focus)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_attachment_preview(window, cx);
                                        cx.stop_propagation();
                                    })),
                            ),
                    ),
            )
            .child(crate::transcript_scroll::vertical(
                div()
                    .id("paste-text-preview-content")
                    .max_h(viewport.height * 0.58)
                    .font_family(theme.FONT_MONO)
                    .child(text.to_owned()),
            ));
        gpui::deferred(
            gpui::anchored().position(point(px(0.), px(0.))).child(
                div()
                    .id("paste-text-preview")
                    .w(viewport.width)
                    .h(viewport.height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(gpui::black().opacity(0.6))
                    .occlude()
                    .on_click(
                        cx.listener(|this, _, window, cx| {
                            this.close_attachment_preview(window, cx)
                        }),
                    )
                    .child(dialog),
            ),
        )
        .with_priority(90)
        .into_any_element()
    }
}
