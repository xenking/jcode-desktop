//! The pinned plan uses the shared task view inside Desktop's resizable dock.
use super::*;
use jcode_gpui_components::pinned_todo::{Decorations, PinnedTodo, Task};
use jcode_sdk::todo::canonical_todo_status;

struct DesktopText<'a> {
    items: &'a [TodoCardItem],
    selection: &'a Entity<TextSelection>,
    window: &'a Window,
    cx: &'a App,
}

impl Decorations for DesktopText<'_> {
    fn text(&self, key: String, text: &str) -> gpui::AnyElement {
        text_selection::plain(
            self.selection.clone(),
            format!("pinned-todo-{key}"),
            text.to_owned(),
            self.window,
            self.cx,
        )
    }

    fn marker(&self, index: usize, mark: gpui::Div) -> gpui::AnyElement {
        let Some(label) = todo_card::todo_confidence_label(&self.items[index]) else {
            return mark.into_any_element();
        };
        mark.id(("pinned-todo-confidence", index))
            .debug_selector(|| "todo-row-confidence".into())
            .tooltip(move |_, cx| {
                cx.new(|_| meter::MeterTooltip(format!("Confidence: {label}")))
                    .into()
            })
            .into_any_element()
    }
}

pub(super) fn render(
    payload: &TodoCardPayload,
    expanded: bool,
    body_max: f32,
    selection: &Entity<TextSelection>,
    window: &Window,
    cx: &App,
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
            owner: item.assigned_to.as_deref().or(item.lane_owner.as_deref()),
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
    .render(&DesktopText {
        items: &payload.todos,
        selection,
        window,
        cx,
    });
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
        .when(expanded, |el| {
            el.children(payload.goals.iter().map(todo_card::render_todo_gate_row))
        });
    card.into_any_element()
}
