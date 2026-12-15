use super::{Panel, TranscriptImage, items::UserPrompt};
use crate::components::{Button, ButtonStyle, Tooltip};
use crate::theme::Theme;
use gpui::{AnyElement, Context, div, prelude::*, px};

impl Panel {
    pub(super) fn render_tool_attachment(
        &self,
        index: usize,
        image: &TranscriptImage,
        redacted: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let label = if redacted {
            "Image from tool".into()
        } else {
            format!("Tool attachment · {}", image.display_label("Image"))
        };
        let button = Button::new(("tool-attachment", index), super::condense(&label, 64))
            .button_style(ButtonStyle::Subtle)
            .debug_selector("transcript-tool-attachment");
        let button = if redacted {
            button
        } else {
            let image = image.clone();
            button.tooltip(Tooltip::text(label)).on_click(cx.listener(
                move |panel, _, window, cx| {
                    panel.open_image_preview(image.clone(), window, cx);
                    cx.stop_propagation();
                },
            ))
        };
        div().flex().child(button).into_any_element()
    }

    pub(super) fn with_file_attachments(
        &self,
        index: usize,
        prompt: &UserPrompt,
        body: AnyElement,
        redacted: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        if prompt.files().is_empty() {
            return body;
        }
        let theme = Theme::global();
        let chips = prompt.files().iter().enumerate().map(|(slot, file)| {
            let key = format!("file-attachment:{index}:{slot}");
            let expanded = !redacted && self.expanded_regions.contains(&key);
            let label = if redacted {
                "Attached file"
            } else {
                file.label()
            };
            let button = Button::new(key.clone(), super::condense(label, 64))
                .button_style(ButtonStyle::Subtle)
                .debug_selector("transcript-file-attachment")
                .selected(expanded);
            let button = if redacted {
                button
            } else {
                button
                    .tooltip(Tooltip::text(label.to_owned()))
                    .on_click(cx.listener(move |panel, _, _, cx| {
                        if !panel.expanded_regions.remove(&key) {
                            panel.expanded_regions.insert(key.clone());
                        }
                        panel.transcript_measurements.note_changed_tool(index);
                        cx.stop_propagation();
                        cx.notify();
                    }))
            };
            div()
                .flex()
                .flex_col()
                .items_start()
                .min_w_0()
                .child(button)
                .when(expanded, |element| {
                    element.child(
                        div()
                            .debug_selector(|| "transcript-file-metadata".into())
                            .px_1()
                            .text_size(px(11.))
                            .text_color(theme.TEXT_DIM)
                            .child(file.detail()),
                    )
                })
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(body)
            .child(div().flex().flex_wrap().gap_1().px_1().children(chips))
            .into_any_element()
    }
}
