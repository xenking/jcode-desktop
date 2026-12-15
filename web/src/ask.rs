//! A decision is sent only from a button bound to the current revision.
use gpui::{App, ClickEvent, Div, Window, div, prelude::*, px, rgb};
use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct Question {
    question: String,
    options: Vec<Choice>,
    #[serde(default)]
    multi_select: bool,
}

#[derive(Deserialize)]
struct Choice {
    label: String,
    description: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Card {
    request_id: String,
    revision: u64,
    requester_label: Option<String>,
    questions: Vec<Question>,
    #[serde(skip)]
    choices: Vec<Vec<usize>>,
    #[serde(skip)]
    pending: bool,
    #[serde(skip)]
    failed: bool,
}

pub(super) enum Action {
    Choose(usize, usize),
    Submit,
    Decline,
}

#[derive(Default)]
pub(super) struct Questions(Vec<Card>);

impl Questions {
    pub fn open(&mut self, mut card: Card) {
        card.choices = vec![Vec::new(); card.questions.len()];
        if let Some(current) = self.0.iter_mut().find(|c| c.request_id == card.request_id) {
            if current.revision < card.revision {
                *current = card;
            }
        } else {
            self.0.push(card);
        }
    }

    pub fn close(&mut self, id: &str) {
        self.0.retain(|card| card.request_id != id);
    }

    pub fn failed(&mut self, id: &str) {
        if let Some(card) = self.0.iter_mut().find(|card| card.request_id == id) {
            card.pending = false;
            card.failed = true;
        }
    }

    pub fn act(&mut self, id: &str, revision: u64, action: &Action) -> Option<String> {
        let card = self.0.iter_mut().find(|card| !card.questions.is_empty())?;
        if card.pending
            || card.request_id != id
            || card.revision != revision
            || card.questions.is_empty()
        {
            return None;
        }
        let answer = match *action {
            Action::Choose(question, index) => {
                let q = card.questions.get(question)?;
                q.options.get(index)?;
                let selected = &mut card.choices[question];
                if selected.contains(&index) {
                    selected.retain(|i| *i != index);
                } else {
                    if !q.multi_select {
                        selected.clear();
                    }
                    selected.push(index);
                }
                return None;
            }
            Action::Submit if card.choices.iter().all(|row| !row.is_empty()) => Some(&card.choices),
            Action::Submit => return None,
            Action::Decline => None,
        };
        card.pending = true;
        card.failed = false;
        Some(
            serde_json::json!({"request_id":id, "revision":revision, "choices":answer}).to_string(),
        )
    }

    pub fn render<F>(&self, listener: impl Fn(String, u64, Action) -> F) -> Option<Div>
    where
        F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    {
        let card = self
            .0
            .iter()
            .find(|card| !card.questions.is_empty())
            .or_else(|| self.0.first())?;
        let bind = |action| listener(card.request_id.clone(), card.revision, action);
        let mut panel = div()
            .w_full()
            .flex_none()
            .p_3()
            .rounded_md()
            .bg(rgb(0x232323))
            .flex()
            .flex_col()
            .gap_2();
        if card.questions.is_empty() {
            return Some(
                panel.child(
                    "A decision needs the native client. Open the session there to respond.",
                ),
            );
        }
        if let Some(from) = &card.requester_label {
            panel = panel.child(
                div()
                    .text_color(rgb(0xbcbcbc))
                    .child(format!("From {from}")),
            );
        }
        let mut rows = div()
            .id("question-list")
            .max_h(px(250.))
            .overflow_y_scroll();
        for (i, question) in card.questions.iter().enumerate() {
            let mut row = div()
                .flex()
                .flex_col()
                .gap_1()
                .pb_2()
                .child(question.question.clone());
            if question.multi_select {
                row = row.child(div().text_color(rgb(0xbcbcbc)).child("Select one or more"));
            }
            for (j, choice) in question.options.iter().enumerate() {
                let selected = card.choices[i].contains(&j);
                row = row.child(
                    div()
                        .id(format!("answer-{i}-{j}"))
                        .w_full()
                        .rounded_md()
                        .px_2()
                        .py_1()
                        .bg(rgb(if selected { 0x354664 } else { 0x2d2d2d }))
                        .child(format!(
                            "{} {}",
                            if selected { "✓" } else { " " },
                            choice.label
                        ))
                        .when_some(choice.description.clone(), |row, text| {
                            row.child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(rgb(0xbbbbbb))
                                    .child(text),
                            )
                        })
                        .when(!card.pending, |el| {
                            el.cursor_pointer().on_click(bind(Action::Choose(i, j)))
                        }),
                );
            }
            rows = rows.child(row);
        }
        let valid = !card.pending && card.choices.iter().all(|c| !c.is_empty());
        let buttons = div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .id("submit-ask")
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .bg(rgb(if valid { 0xe0e0e0 } else { 0x373737 }))
                    .text_color(rgb(if valid { 0x151515 } else { 0xbcbcbc }))
                    .child(if card.pending {
                        "Submitting…"
                    } else {
                        "Submit"
                    })
                    .when(valid, |button| {
                        button.cursor_pointer().on_click(bind(Action::Submit))
                    }),
            )
            .child(
                div()
                    .id("decline-ask")
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .child("Decline")
                    .when(!card.pending, |button| {
                        button.cursor_pointer().on_click(bind(Action::Decline))
                    }),
            )
            .when(self.0.len() > 1, |el| {
                el.child(format!("{} pending", self.0.len()))
            })
            .when(card.failed, |el| {
                el.child(
                    div()
                        .text_color(rgb(0xf28b8b))
                        .child("Answer not confirmed. Check the current question."),
                )
            });
        Some(panel.child(rows).child(buttons))
    }
}
