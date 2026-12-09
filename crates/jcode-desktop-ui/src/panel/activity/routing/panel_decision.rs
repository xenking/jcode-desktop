//! Completed ask results are user decisions, not tool output.
use super::classify::answered;
use super::*;
use jcode_session_types::{AskAnswer, AskRecord};

#[derive(Hash)]
pub(super) struct DecisionQuestion {
    title: String,
    answer: String,
}

pub(super) fn questions(
    ask: Option<&AskRecord>,
    input: &str,
    output: &str,
    error: Option<&str>,
    screenshot_mode: bool,
) -> Vec<DecisionQuestion> {
    if let Some(record) = ask.filter(|record| record.answered()) {
        if record.questions.is_empty()
            && let Some(fields) = &record.response.fields
        {
            if fields.is_empty() {
                return vec![DecisionQuestion {
                    title: "Form submitted".into(),
                    answer: "No fields filled".into(),
                }];
            }
            return fields
                .iter()
                .map(|(id, value)| DecisionQuestion {
                    title: id.clone(),
                    answer: match value {
                        serde_json::Value::String(text) => text.clone(),
                        serde_json::Value::Array(items) => items
                            .iter()
                            .map(|item| item.as_str().unwrap_or_default())
                            .collect::<Vec<_>>()
                            .join(", "),
                        value => value.to_string(),
                    },
                })
                .collect();
        }
        let answers = record.response.answers.as_deref().unwrap_or_default();
        let skipped = AskAnswer::default();
        return record
            .questions
            .iter()
            .enumerate()
            .map(|(i, question)| DecisionQuestion {
                title: question.question.clone(),
                answer: answer_text(answers.get(i).unwrap_or(&skipped)),
            })
            .collect();
    }
    // Nothing was answered: every question shows how the ask ended.
    let status = terminal_status(ask, input, output, error, screenshot_mode);
    let asked: Vec<String> = match ask.filter(|record| !record.questions.is_empty()) {
        Some(record) => record
            .questions
            .iter()
            .map(|q| q.question.clone())
            .collect(),
        None => serde_json::from_str::<serde_json::Value>(input)
            .ok()
            .and_then(|v| v.get("questions")?.as_array().cloned())
            .into_iter()
            .flatten()
            .filter_map(|q| Some(q.get("question")?.as_str()?.to_owned()))
            .collect(),
    };
    if asked.is_empty() {
        return vec![DecisionQuestion {
            title: "Decision".into(),
            answer: status,
        }];
    }
    asked
        .into_iter()
        .map(|title| DecisionQuestion {
            title,
            answer: status.clone(),
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Ask,
    Open,
    Wait,
    Update,
    Withdraw,
    List,
}

fn action(input: &str) -> Option<Action> {
    #[derive(Deserialize)]
    struct Args {
        action: Action,
    }
    serde_json::from_str::<Args>(input)
        .ok()
        .map(|args| args.action)
}

/// Receipts for successful management calls are not owner replies. Unknown
/// legacy actions may carry a real answer without a structured AskRecord.
pub(super) fn management_receipt(input: &str) -> bool {
    matches!(
        action(input),
        Some(Action::Open | Action::Update | Action::List)
    )
}

/// A successful wait echoes the settled open identified by its request ID.
pub(super) fn duplicate_waits(items: &[Item]) -> std::collections::HashSet<usize> {
    fn request_id(json: &str) -> Option<String> {
        let value: serde_json::Value = serde_json::from_str(json).ok()?;
        value
            .get("request_id")?
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
    }
    let settled: std::collections::HashSet<_> = items
        .iter()
        .filter_map(|item| match item {
            Item::Tool {
                name,
                input,
                output,
                ask: Some(_),
                done: true,
                error: None,
                ..
            } if name == "ask" && matches!(action(input), Some(Action::Open)) => request_id(output),
            _ => None,
        })
        .collect();
    items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| match item {
            Item::Tool {
                name,
                input,
                done: true,
                error: None,
                ..
            } if name == "ask"
                && matches!(action(input), Some(Action::Wait))
                && request_id(input).is_some_and(|id| settled.contains(&id)) =>
            {
                Some(index)
            }
            _ => None,
        })
        .collect()
}

fn terminal_status(
    ask: Option<&AskRecord>,
    input: &str,
    output: &str,
    error: Option<&str>,
    screenshot_mode: bool,
) -> String {
    if let Some(reason) = ask.and_then(|record| record.withdrawal_reason.as_deref()) {
        return if screenshot_mode {
            "Withdrawn".into()
        } else {
            format!("Withdrawn: {reason}")
        };
    }
    if ask.is_some_and(AskRecord::declined) {
        return "declined".into();
    }
    let result = error.unwrap_or(output).to_ascii_lowercase();
    if result.starts_with("error:") || error.is_some() {
        return if result.contains("cancel") {
            "cancelled".into()
        } else if result.contains("timeout") {
            "Timed out".into()
        } else {
            "Question could not be completed".into()
        };
    }
    match action(input) {
        Some(Action::Open) => "Waiting for you",
        Some(Action::Wait) => "Answer unavailable",
        Some(Action::Update) => "Question updated",
        Some(Action::Withdraw) => "Question withdrawn",
        Some(Action::List) => "Pending questions checked",
        Some(Action::Ask) | None => "Status unavailable",
    }
    .into()
}

pub(super) fn selection_segments(
    index: usize,
    ask: Option<&AskRecord>,
    input: &str,
    output: &str,
    error: Option<&str>,
    screenshot_mode: bool,
) -> Vec<(String, String)> {
    questions(ask, input, output, error, screenshot_mode)
        .into_iter()
        .enumerate()
        .flat_map(|(i, entry)| {
            [
                (format!("decision-question-{index}-{i}"), entry.title),
                (format!("decision-answer-{index}-{i}"), entry.answer),
            ]
        })
        .collect()
}

pub(super) const BLOCKED_HEADING: &str = "Question blocked before display";

pub(super) fn visible_blocked_reason(reason: &str, screenshot_mode: bool) -> Option<&str> {
    (!screenshot_mode && !reason.is_empty()).then_some(reason)
}

/// The selectable text of a client decision row, keyed as it renders.
pub(super) fn client_selection_segments(
    index: usize,
    record: &AskRecord,
    screenshot_mode: bool,
) -> Vec<(String, String)> {
    questions(Some(record), "", "", None, screenshot_mode)
        .into_iter()
        .enumerate()
        .flat_map(|(i, entry)| {
            [
                (format!("client-decision-question-{index}-{i}"), entry.title),
                (format!("client-decision-answer-{index}-{i}"), entry.answer),
            ]
        })
        .collect()
}

/// One question's answer as shown on the card: chosen options marked, their
/// comments and the free text labelled, or a skip.
fn answer_text(answer: &AskAnswer) -> String {
    let mut lines: Vec<String> = Vec::new();
    for label in &answer.selected {
        lines.push(format!("✓ {label}"));
        if let Some(comment) = answer
            .comments
            .get(label)
            .map(|c| c.trim())
            .filter(|c| !c.is_empty())
        {
            lines.push(format!("User comment: {comment}"));
        }
    }
    match answer
        .other
        .as_deref()
        .map(str::trim)
        .filter(|o| !o.is_empty())
    {
        Some(other) => lines.push(format!("User answer: {other}")),
        None if !answer.other_images.is_empty() => {
            lines.push("User answer: (image attached)".into())
        }
        None => {}
    }
    if lines.is_empty() {
        "Unanswered (user skipped)".into()
    } else {
        lines.join("\n")
    }
}

impl Panel {
    /// A decision an attached client asked in this session: who asked, the
    /// question, the answer and where it was given. Not numbered as a prompt.
    pub(super) fn render_client_decision(
        &self,
        index: usize,
        record: &AskRecord,
        screenshot_mode: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = Theme::global();
        let client = record
            .opened_by
            .as_ref()
            .map_or("a client", |opener| opener.client.as_str());
        let summary = if record.declined() { "Dismissed" } else { "" };
        let mut card = div()
            .id(("client-decision", index))
            .debug_selector(|| "client-decision".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap_1()
            .px_3()
            .py_2()
            .rounded_xl()
            .bg(theme.USER_BG)
            .text_color(theme.TEXT_USER)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .items_center()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Decision"))
                    .child(
                        div()
                            .debug_selector(|| "client-decision-origin".into())
                            .px_2()
                            .rounded_full()
                            .bg(theme.PANEL_BG)
                            .text_size(px(11.))
                            .text_color(theme.TEXT_DIM)
                            .child(format!("Asked by {client}")),
                    )
                    .when(!summary.is_empty(), |row| {
                        row.child(div().text_color(theme.TEXT_DIM).child(summary))
                    }),
            );
        for (i, entry) in questions(Some(record), "", "", None, screenshot_mode)
            .into_iter()
            .enumerate()
        {
            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(text_selection::plain(
                                self.transcript_selection.clone(),
                                format!("client-decision-question-{index}-{i}"),
                                entry.title,
                                window,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .debug_selector(|| "client-decision-choice".into())
                            .min_w_0()
                            .text_color(theme.USER_ACCENT)
                            .child(text_selection::plain(
                                self.transcript_selection.clone(),
                                format!("client-decision-answer-{index}-{i}"),
                                entry.answer,
                                window,
                                cx,
                            )),
                    ),
            );
        }
        if let Some(by) = &record.answered_by {
            card = card.child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.TEXT_FAINT)
                    .child(format!("Answered from {by}")),
            );
        }
        div()
            .flex()
            .flex_none()
            .w_full()
            .min_w_0()
            .child(card)
            .into_any_element()
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "rendering needs decision data and GPUI context"
    )]
    pub(super) fn render_decision(
        &self,
        index: usize,
        call_id: &str,
        ask: Option<&AskRecord>,
        input: &str,
        output: &str,
        error: Option<&str>,
        screenshot_mode: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let entries = questions(ask, input, output, error, screenshot_mode);
        let summary = if answered(ask, error) {
            ""
        } else if ask.is_some_and(AskRecord::declined) {
            "Declined"
        } else if ask.is_some_and(|record| record.withdrawal_reason.is_some()) {
            "Withdrawn"
        } else {
            ""
        };
        let blocking = matches!(action(input), Some(Action::Ask) | None);
        let mut card = div()
            .id(("decision-card", index))
            .debug_selector(|| "decision-card".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap_1()
            .px_3()
            .py_2()
            .rounded_xl()
            .bg(Theme::global().USER_BG)
            .text_color(Theme::global().TEXT_USER)
            .child(
                div()
                    .id(("decision-header", index))
                    .debug_selector(|| "decision-header".into())
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Decision"))
                    .child(div().text_color(Theme::global().TEXT_DIM).child(summary))
                    .when(blocking, |header| {
                        header.children(self.render_tool_clock(index, call_id, true, cx))
                    }),
            );
        card = card.when(blocking, |card| {
            card.children(self.tool_timing_detail(call_id).map(|finished| {
                div()
                    .text_size(px(11.0))
                    .text_color(Theme::global().TEXT_FAINT)
                    .child(finished)
            }))
        });
        {
            let count = entries.len();
            let mut image_offset = 0;
            for (i, entry) in entries.into_iter().enumerate() {
                let marker_count = crate::image_chip::image_marker_ranges(&entry.answer).len();
                let answer = entry.answer;
                let question_selector = format!("decision-question-{}", entry.title);
                let answer_selector = format!("decision-answer-{answer}");
                let question = text_selection::plain(
                    self.transcript_selection.clone(),
                    format!("decision-question-{index}-{i}"),
                    entry.title,
                    window,
                    cx,
                );
                let answer_element =
                    if marker_count == 0 && self.ask_result_images(call_id).is_empty() {
                        text_selection::plain(
                            self.transcript_selection.clone(),
                            format!("decision-answer-{index}-{i}"),
                            answer,
                            window,
                            cx,
                        )
                    } else {
                        self.render_ask_answer_part(
                            call_id,
                            answer,
                            image_offset,
                            i + 1 == count,
                            Some((
                                self.transcript_selection.clone(),
                                format!("decision-answer-{index}-{i}"),
                            )),
                            cx,
                        )
                    };
                card = card.child(
                    div()
                        .debug_selector(|| "decision-detail".into())
                        .flex()
                        .flex_col()
                        .gap_1()
                        .min_w_0()
                        .child(
                            div()
                                .debug_selector(move || question_selector.clone())
                                .font_weight(FontWeight::MEDIUM)
                                .child(question),
                        )
                        .child(
                            div()
                                .debug_selector(move || answer_selector.clone())
                                .min_w_0()
                                .text_color(Theme::global().USER_ACCENT)
                                .child(
                                    div()
                                        .debug_selector(|| "decision-choice".into())
                                        .child(answer_element),
                                ),
                        ),
                );
                image_offset += marker_count;
            }
        }
        div()
            .flex()
            .flex_none()
            .w_full()
            .min_w_0()
            .items_start()
            .gap(px(6.))
            .when_some(self.absolute_prompt_number(index), |row, number| {
                row.child(
                    div()
                        .debug_selector(move || format!("decision-number-{number}"))
                        .mt(px(4.))
                        .px_2()
                        .h(px(20.))
                        .rounded_full()
                        .bg(Theme::global().USER_BG)
                        .text_size(px(10.))
                        .line_height(px(20.))
                        .text_color(Theme::global().TEXT_DIM)
                        .child(number.to_string()),
                )
            })
            .child(card)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jcode_session_types::{AskOption, AskQuestion, AskResponse};

    fn question(text: &str, labels: &[&str]) -> AskQuestion {
        AskQuestion {
            question: text.into(),
            header: None,
            options: labels
                .iter()
                .map(|label| AskOption {
                    label: (*label).into(),
                    description: None,
                })
                .collect(),
            multi_select: true,
            allow_other: true,
            approval: None,
        }
    }

    fn typed_record() -> AskRecord {
        let first = AskAnswer {
            selected: vec!["A".into(), "B".into()],
            other: Some("custom".into()),
            comments: [("A".to_owned(), "first; second\nthird".to_owned())].into(),
            ..Default::default()
        };
        let second = AskAnswer {
            selected: vec!["Later".into()],
            ..Default::default()
        };
        AskRecord::new(
            vec![
                question("Which?", &["A", "B"]),
                question("When?", &["Now", "Later"]),
            ],
            AskResponse {
                fields: None,
                revision: None,
                answers: Some(vec![first, second]),
            },
        )
    }

    #[test]
    fn administrative_results_never_become_selectable_card_text() {
        for (action, result, expected) in [
            (
                "open",
                r#"{"request_id":"internal","revision":0}"#,
                "Waiting for you",
            ),
            (
                "update",
                r#"{"request_id":"internal","revision":1}"#,
                "Question updated",
            ),
            (
                "list",
                r#"{"pending":[{"request_id":"internal","revision":1}]}"#,
                "Pending questions checked",
            ),
            ("withdraw", "Ask withdrawn.", "Question withdrawn"),
            (
                "wait",
                r#"{"request_id":"internal","revision":1}"#,
                "Answer unavailable",
            ),
        ] {
            let input = serde_json::json!({"action":action,"request_id":"internal"}).to_string();
            let segments = selection_segments(0, None, &input, result, None, false);
            assert_eq!(segments[1].1, expected, "{action}");
            assert!(segments.iter().all(|(_, text)| !text.contains("internal")));
        }
        let record = AskRecord::withdrawn(vec![question("Which?", &["A", "B"])], "Obsolete".into());
        let entries = questions(Some(&record), r#"{"action":"open"}"#, "", None, false);
        assert_eq!(entries[0].answer, "Withdrawn: Obsolete");
    }

    #[test]
    fn screenshot_mode_keeps_the_decision_status_without_the_withdrawal_reason() {
        let record = AskRecord::withdrawn(
            vec![question("Which?", &["A", "B"])],
            "Private withdrawal reason".into(),
        );
        let entries = questions(Some(&record), "", &record.model_text(), None, true);
        assert_eq!(entries[0].title, "Which?");
        assert_eq!(entries[0].answer, "Withdrawn");
        assert_eq!(
            client_selection_segments(0, &record, true)[1].1,
            "Withdrawn"
        );
    }

    #[test]
    fn typed_answer_marks_choices_and_keeps_multiline_comments() {
        let record = typed_record();
        let entries = questions(Some(&record), "", "", None, false);
        assert_eq!(entries[0].title, "Which?");
        assert_eq!(
            entries[0].answer,
            "✓ A\nUser comment: first; second\nthird\n✓ B\nUser answer: custom"
        );
        assert_eq!(entries[1].answer, "✓ Later");
    }

    #[test]
    fn session_saved_before_records_renders_like_its_typed_twin() {
        // The prose a session stored before answers were typed.
        let prose = "User answers:\n1. Which? -> A (comment: first; second\nthird); B; Other: custom\n2. When? -> Later\n";
        let legacy = ask::resolve_record("ask", None, prose).expect("legacy prose resolves");
        let typed = typed_record();
        assert_eq!(
            questions(Some(&legacy), "", prose, None, false)
                .into_iter()
                .map(|e| (e.title, e.answer))
                .collect::<Vec<_>>(),
            questions(Some(&typed), "", "", None, false)
                .into_iter()
                .map(|e| (e.title, e.answer))
                .collect::<Vec<_>>(),
        );
    }

    #[test]
    fn declined_and_unanswered_asks_show_how_they_ended_not_a_choice() {
        let input = r#"{"questions":[{"question":"Which?"}]}"#;
        let declined = ask::resolve_record("ask", None, jcode_session_types::ASK_DECLINED_MESSAGE);
        let entries = questions(
            declined.as_deref(),
            input,
            jcode_session_types::ASK_DECLINED_MESSAGE,
            None,
            false,
        );
        assert_eq!(
            (entries[0].title.as_str(), entries[0].answer.as_str()),
            ("Which?", "declined")
        );
        assert!(!answered(declined.as_deref(), None));
        let cancelled = questions(None, input, "", Some("cancelled by the user"), false);
        assert_eq!(cancelled[0].answer, "cancelled");
        let skipped = AskRecord::new(
            vec![question("Which?", &["A", "B"])],
            AskResponse {
                fields: None,
                revision: None,
                answers: Some(vec![AskAnswer::default()]),
            },
        );
        assert_eq!(
            questions(Some(&skipped), "", "", None, false)[0].answer,
            "Unanswered (user skipped)"
        );
    }
}
