//! The paired machine's session catalog. Both hosts supply the same normalized row labels.
use gpui::{AnyElement, App, ClickEvent, Rgba, Window, div, prelude::*};

#[derive(Clone, Copy)]
pub(super) struct Colors {
    pub text: Rgba,
    pub error: Rgba,
    pub background: Rgba,
    pub hover: Rgba,
}

pub(super) fn sessions<S, F>(
    result: Option<Result<&[S], &str>>,
    colors: Colors,
    row: impl Fn(&S) -> (Option<&str>, Option<&str>),
    open: impl Fn(&S) -> F,
) -> AnyElement
where
    F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
{
    let content = div()
        .pl_3()
        .flex()
        .flex_col()
        .gap_1()
        .text_color(colors.text);
    match result {
        None => content.child("Loading sessions…"),
        Some(Err(error)) => content.child(div().text_color(colors.error).child(error.to_owned())),
        Some(Ok([])) => content.child("No sessions on this machine"),
        Some(Ok(sessions)) => {
            content.children(sessions.iter().enumerate().map(|(index, session)| {
                let (title, working_dir) = row(session);
                let title = title
                    .or(working_dir)
                    .unwrap_or("Untitled session")
                    .to_owned();
                div()
                    .id(("cloud-open-session", index))
                    .debug_selector(move || format!("cloud-open-session-{index}"))
                    .px_3()
                    .py_1()
                    .rounded_full()
                    .cursor_pointer()
                    .truncate()
                    .bg(colors.background)
                    .hover(|el| el.bg(colors.hover))
                    .on_click(open(session))
                    .child(title)
            }))
        }
    }
    .into_any_element()
}
