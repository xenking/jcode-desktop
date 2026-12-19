//! The pinned plan uses the shared task view inside Desktop's resizable dock.
use super::*;
use jcode_gpui_components::pinned_todo::{Decorations, PinnedTodo, Task};
use jcode_sdk::todo::canonical_todo_status;

pub(super) fn render(
    payload: &TodoCardPayload,
    expanded: bool,
    body_max: f32,
    decorations: &impl Decorations,
    gates: impl IntoIterator<Item = gpui::AnyElement>,
) -> gpui::AnyElement {
    let paper = Theme::global().prompt_background(0);
    let tasks: Vec<_> = payload
        .todos
        .iter()
        .map(|item| Task {
            text: &item.content,
            status: canonical_todo_status(&item.status).unwrap_or("pending"),
            phase: item.stage,
            lane: item.group.as_deref(),
            owner: item.lane_owner.as_deref(),
            auth: item
                .requires_user_auth
                .as_ref()
                .map(|auth| auth.reason.as_str()),
            waiting: !item.waiting_on.is_empty(),
            waiting_reason: item.waiting_reason.as_deref(),
            blocked_by: &item.blocked_by,
        })
        .collect();
    let plan = &payload.plan;
    let card = PinnedTodo {
        title: plan.title.as_deref(),
        intention: plan.user_intention.as_deref(),
        understanding: plan.understands_user_intent.map(|state| state.as_str()),
        tasks: &tasks,
        expanded,
        dark: gpui::Hsla::from(paper).l < 0.5,
        font_size: px,
    }
    .render(decorations);
    let card = div()
        .id("shared-pinned-todo")
        .debug_selector(|| "pinned-todo-details-paper".into())
        .w_full()
        .min_w_0()
        .rounded(px(8.))
        .bg(paper)
        .px_2()
        .py_1p5()
        .when(expanded, |el| {
            el.max_h(px(body_max + 40.)).overflow_y_scroll()
        })
        .child(card)
        .when(expanded, |el| el.children(gates));
    card.into_any_element()
}
