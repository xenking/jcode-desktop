//! Shared composer frame for interactive questions and routing decisions.
use super::*;

pub(super) fn frame(id: &'static str) -> gpui::Stateful<gpui::Div> {
    let theme = Theme::global();
    div()
        .id(id)
        .occlude()
        .flex_none()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .rounded_lg()
        .border_1()
        .border_color(theme.INPUT_BORDER)
        .bg(theme.INPUT_BG)
        .text_size(px(crate::markdown::CHAT_TEXT_SIZE))
        .text_color(theme.TEXT)
}
