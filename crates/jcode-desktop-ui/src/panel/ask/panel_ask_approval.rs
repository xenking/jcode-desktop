//! The approval card: a tool call waiting on a person's permission, drawn from
//! the typed approval the harness sends, never from the question's prose.
//! Answering picks one of the question's options, so the wire answer is the
//! same one the generic card would send.
use super::*;
use crate::components::{Pill, PillVariant, Tooltip};
use crate::tool_approval::{ArgumentRow, ArgumentValue, FOLDED_LINES, argument_rows};

/// Height of one folded line of an argument value.
const FOLDED_LINE_HEIGHT: f32 = 22.;
/// Keys of one-line values share a column, so short values line up.
const KEY_COLUMN: f32 = 72.;

impl Panel {
    /// A note for the asks waiting behind the card on screen, so several
    /// pending items read as one card and a count instead of a tab strip.
    pub(super) fn ask_queue_note(&self) -> Option<gpui::Div> {
        let waiting = self.queued_asks.len();
        (waiting > 0).then(|| {
            div()
                .debug_selector(|| "ask-queue-note".into())
                .flex_none()
                .text_size(px(11.))
                .text_color(Theme::global().TEXT_DIM)
                .child(format!("{waiting} more waiting"))
        })
    }
}

impl AskCard {
    /// The approval this card asks for. An approval always arrives as the
    /// only question of its request.
    pub(super) fn approval(&self) -> Option<&ToolApproval> {
        match self.questions.as_slice() {
            [question] => question.approval.as_ref(),
            _ => None,
        }
    }

    /// The option a choice answers with, by its label.
    fn approval_option(&self, choice: ApprovalChoice) -> Option<usize> {
        self.questions
            .first()?
            .options
            .iter()
            .position(|option| option.label == choice.label())
    }

    /// Keep a Mac-wide permission from being the default keyboard action.
    pub(super) fn approval_landing(&self) -> Option<usize> {
        self.approval()?;
        self.approval_option(ApprovalChoice::NotNow)
            .or_else(|| self.approval_option(ApprovalChoice::AllowOnce))
    }

    fn toggle_argument(&mut self, key: &str) {
        if !self.expanded_arguments.remove(key) {
            self.expanded_arguments.insert(key.to_owned());
        }
    }

    /// Put the cursor on an option of the first question and choose it.
    fn pick(&mut self, option: usize) {
        self.cursor_option = option;
        self.select(0, option);
    }

    /// The approval card's header, argument rows and answer pills, inside
    /// the ask card's frame `body`.
    pub(super) fn render_approval(
        &self,
        panel: &Panel,
        body: gpui::Stateful<gpui::Div>,
        approval: &ToolApproval,
        window: &mut Window,
        cx: &mut Context<Panel>,
    ) -> gpui::AnyElement {
        let mut arguments = div()
            .id("ask-scroll")
            .debug_selector(|| "ask-scroll".into())
            .flex()
            .flex_col()
            .gap_1p5()
            .min_w_0()
            .min_h_0()
            .px_1();
        let rows = argument_rows(&approval.arguments);
        if rows.is_empty() {
            arguments = arguments.child(
                div()
                    .text_size(px(12.))
                    .text_color(Theme::global().TEXT_DIM)
                    .child("No arguments"),
            );
        }
        for (index, row) in rows.into_iter().enumerate() {
            arguments = arguments.child(self.argument_row(panel, index, row, window, cx));
        }
        if let Some(context) = panel.ask_native_body(self, window, cx) {
            arguments = arguments
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(Theme::global().TEXT_DIM)
                        .child("Agent context"),
                )
                .child(context);
        }
        let enabled = !self.submitting();
        let focused = panel.focus_handle.is_focused(window);
        let always: Vec<_> = [
            ApprovalChoice::AlwaysAllowTool,
            ApprovalChoice::AlwaysAllowServer,
        ]
        .into_iter()
        .filter(|choice| approval.choices.contains(choice))
        .filter_map(|choice| self.answer_pill(choice, approval, enabled, focused, cx))
        .collect();
        let answer_pills = [
            ApprovalChoice::NotNow,
            ApprovalChoice::Deny,
            ApprovalChoice::AllowOnce,
            ApprovalChoice::AllowForSession,
        ]
        .into_iter()
        .filter_map(|choice| self.answer_pill(choice, approval, enabled, focused, cx))
        .collect::<Vec<_>>();
        body.child(Self::approval_header(
            panel,
            approval,
            self.kind == AskKind::ComputerUse,
        ))
        .child(
            div()
                .relative()
                .flex()
                .flex_col()
                .min_h_0()
                .py_1()
                .child(crate::transcript_scroll::tracked_vertical(
                    arguments,
                    &self.scroll,
                ))
                .child(crate::scrollbar::vertical(&self.scroll, "ask-scrollbar")),
        )
        .child(
            div()
                .id("ask-reply-row")
                .debug_selector(|| "approval-actions".into())
                .flex_none()
                .relative()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .children(always)
                .child(div().flex_1())
                .children(answer_pills)
                .when(!enabled, |el| {
                    el.child(div().absolute().inset_0().occlude())
                }),
        )
        .into_any_element()
    }

    /// "Run <tool> on <server>?" and who is asking.
    fn approval_header(panel: &Panel, approval: &ToolApproval, computer: bool) -> gpui::Div {
        let theme = Theme::global();
        let subtitle = match &approval.worker {
            Some(worker) => format!("Worker \"{worker}\" needs your permission for this MCP call"),
            None if computer => {
                "This permission applies only to the named Mac and session".to_owned()
            }
            None => "The agent needs your permission for this MCP call".to_owned(),
        };
        div()
            .debug_selector(|| "approval-header".into())
            .flex_none()
            .flex()
            .items_start()
            .gap_2()
            .px_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .debug_selector(|| "approval-title".into())
                            .flex()
                            .flex_wrap()
                            .items_baseline()
                            .gap_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if computer { "Allow" } else { "Run" })
                            .child(
                                div()
                                    .when(!computer, |tool| tool.font_family(theme.FONT_MONO))
                                    .child(approval.tool.clone()),
                            )
                            .child(format!("on {}?", approval.server)),
                    )
                    .child(
                        div()
                            .debug_selector(|| "approval-subtitle".into())
                            .text_size(px(12.))
                            .text_color(theme.TEXT_DIM)
                            .child(subtitle),
                    ),
            )
            .children(panel.ask_queue_note())
    }

    /// One argument: a short value beside its key, a long one under it,
    /// folded behind "Show all N lines".
    fn argument_row(
        &self,
        panel: &Panel,
        index: usize,
        row: ArgumentRow,
        window: &mut Window,
        cx: &mut Context<Panel>,
    ) -> gpui::Div {
        let theme = Theme::global();
        let key_label = div()
            .flex_none()
            .font_family(theme.FONT_MONO)
            .text_size(px(12.))
            .text_color(theme.TEXT_DIM)
            .child(row.key.clone());
        let selector = format!("approval-argument-{}", row.key);
        let value = match row.value {
            ArgumentValue::Inline(value) => {
                return div()
                    .debug_selector(move || selector)
                    .flex()
                    .items_baseline()
                    .gap_2()
                    .min_w_0()
                    .child(key_label.min_w(px(KEY_COLUMN)))
                    .child(
                        div()
                            .min_w_0()
                            .font_family(theme.FONT_MONO)
                            .text_size(px(12.))
                            .child(value),
                    );
            }
            value => value,
        };
        let folds = value.folds();
        let expanded = self.expanded_arguments.contains(&row.key);
        let content = match &value {
            ArgumentValue::Text {
                text,
                markdown: true,
            } => panel.ask_markdown(self, text, format!("argument-{index}"), window, cx),
            ArgumentValue::Text { text, .. } | ArgumentValue::Json(text) => div()
                .when(matches!(value, ArgumentValue::Json(_)), |el| {
                    el.font_family(theme.FONT_MONO).text_size(px(12.))
                })
                .child(text_selection::plain(
                    panel.applet_selection.clone(),
                    format!("approval-{}-{index}", self.request_id),
                    text.clone(),
                    window,
                    cx,
                ))
                .into_any_element(),
            ArgumentValue::Inline(_) => unreachable!("returned above"),
        };
        let key = row.key;
        div()
            .debug_selector(move || selector)
            .flex()
            .flex_col()
            .gap_0p5()
            .min_w_0()
            .child(key_label)
            .child(
                div()
                    .min_w_0()
                    .px_2()
                    .py_1()
                    .rounded_xl()
                    .bg(theme.QUOTE_BG)
                    .when(folds && !expanded, |el| {
                        el.max_h(px(FOLDED_LINES as f32 * FOLDED_LINE_HEIGHT))
                            .overflow_hidden()
                    })
                    .child(content),
            )
            .when(folds, |el| {
                let label = if expanded {
                    "Show less".to_owned()
                } else {
                    format!("Show all {} lines", value.line_count())
                };
                el.child(
                    div().flex().child(
                        Pill::compact(("approval-fold", index), label)
                            .debug_selector(format!("approval-fold-{key}"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(card) = this.ask_card.as_mut() {
                                    card.toggle_argument(&key);
                                }
                                cx.stop_propagation();
                                cx.notify();
                            })),
                    ),
                )
            })
    }

    /// The affirmative answer is the filled pill.
    fn answer_pill(
        &self,
        choice: ApprovalChoice,
        approval: &ToolApproval,
        enabled: bool,
        focused: bool,
        cx: &mut Context<Panel>,
    ) -> Option<Pill> {
        let option = self.approval_option(choice)?;
        if !approval.choices.contains(&choice) {
            return None;
        }
        let (label, tip, selector) = match choice {
            ApprovalChoice::AllowOnce => (
                "Allow once".to_owned(),
                "Run this one call",
                "approval-allow-once",
            ),
            ApprovalChoice::Deny => ("Deny".into(), "Do not run this call", "approval-deny"),
            ApprovalChoice::NotNow => (
                choice.label().into(),
                "Skip this call without remembering a decision",
                "approval-not-now",
            ),
            ApprovalChoice::AllowForSession => (
                choice.label().into(),
                if self.kind == AskKind::ComputerUse {
                    "Allow computer use on this Mac for this session"
                } else {
                    "Run this tool without asking for the rest of this session"
                },
                "approval-allow-session",
            ),
            ApprovalChoice::AlwaysAllowTool => (
                format!("Always allow {}", approval.tool),
                "Run it now and never ask for this tool again",
                "approval-always-tool",
            ),
            ApprovalChoice::AlwaysAllowServer => (
                format!("Always allow all {} tools", approval.server),
                "Run it now and never ask for this server again",
                "approval-always-server",
            ),
        };
        let variant = if matches!(
            choice,
            ApprovalChoice::AllowOnce | ApprovalChoice::AllowForSession
        ) {
            PillVariant::Primary
        } else {
            PillVariant::Secondary
        };
        let on_cursor = focused && self.cursor_option == option;
        let snapshot = self.snapshot_key();
        Some(
            Pill::new(variant, ("approval-choice", option), label)
                .debug_selector(selector)
                .disabled(!enabled)
                .tooltip(Tooltip::text(tip).key_hint((option + 1).to_string()))
                .border_1()
                .border_color(if on_cursor {
                    Theme::global().ACCENT
                } else {
                    gpui::rgba(0x0000_0000)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    if let Some(card) = this
                        .ask_card
                        .as_mut()
                        .filter(|card| card.is_snapshot(&snapshot))
                    {
                        card.pick(option);
                        this.advance_ask(window, cx);
                    }
                })),
        )
    }
}

#[cfg(test)]
#[path = "panel_ask_approval_tests.rs"]
mod tests;
