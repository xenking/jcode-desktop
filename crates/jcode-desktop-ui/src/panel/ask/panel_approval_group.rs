use super::*;
use crate::components::{Pill, PillVariant};
use crate::harness::AskResponseError;
use gpui::StyledText;
use jcode_session_types::APPROVAL_NOTE_FIELD;
use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};

pub(in crate::panel) struct ApprovalGroup {
    focus: gpui::FocusHandle,
    editor: Entity<PromptInput>,
    selected: Option<String>,
    expanded: HashSet<String>,
    scroll: gpui::ScrollHandle,
    /// Each approval's own command viewport, so a long call scrolls without
    /// moving another card's command or the card's fact list.
    command: RefCell<HashMap<String, gpui::ScrollHandle>>,
    attempts: HashMap<String, u64>,
    error: Option<String>,
    /// What each fact painted, so a test reads the layout the owner reads.
    #[cfg(test)]
    pub(super) fact_layouts: std::rc::Rc<std::cell::RefCell<HashMap<String, gpui::TextLayout>>>,
}

impl ApprovalGroup {
    /// The command viewport belonging to one approval. Two expanded hooks
    /// never share a handle, so their offsets and geometry stay independent.
    pub(super) fn command_scroll(&self, id: &str) -> gpui::ScrollHandle {
        self.command
            .borrow_mut()
            .entry(id.to_owned())
            .or_default()
            .clone()
    }

    #[cfg(test)]
    pub(super) fn expand(&mut self, id: &str) {
        self.expanded.insert(id.to_owned());
    }

    pub(super) fn forget(&mut self, id: &str) {
        self.attempts.remove(id);
        self.expanded.remove(id);
        self.command.get_mut().remove(id);
    }

    pub(super) fn reconnect(&mut self) {
        if !self.attempts.is_empty() {
            self.attempts.clear();
            self.error = Some(ASK_CONNECTION_CHANGED.into());
        }
    }
}

type Snapshot = Rc<[(String, Option<u64>)]>;

struct Row<'a> {
    id: &'a str,
    revision: Option<u64>,
    kind: AskKind,
    question: &'a AskQuestion,
    note: bool,
}

impl<'a> Row<'a> {
    fn new(
        id: &'a str,
        revision: Option<u64>,
        kind: AskKind,
        questions: &'a [AskQuestion],
        body: Option<&jcode_applet_types::View>,
    ) -> Option<Self> {
        let [question] = questions else { return None };
        if !kind.is_human_approval() {
            return None;
        }
        let fields = body
            .and_then(|body| jcode_applet_types::form::fields(body).ok())
            .unwrap_or_default();
        if fields.iter().any(|field| field.id != APPROVAL_NOTE_FIELD) {
            return None;
        }
        Some(Self {
            id,
            revision,
            kind,
            question,
            note: !fields.is_empty(),
        })
    }

    fn label(&self, choice: ApprovalChoice) -> Option<&str> {
        if let Some(approval) = &self.question.approval
            && !approval.choices.contains(&choice)
        {
            return None;
        }
        self.question.options.iter().find_map(|option| {
            let known = ApprovalChoice::from_label(&option.label).or_else(|| match self.kind {
                AskKind::ColdWake if option.label == "Queue without waking (Recommended)" => {
                    Some(ApprovalChoice::NotNow)
                }
                AskKind::ColdWake if option.label == "Allow for this sending session" => {
                    Some(ApprovalChoice::AllowForSession)
                }
                AskKind::PremiumSpawn if option.label == "Allow this worker" => {
                    Some(ApprovalChoice::AllowOnce)
                }
                _ => None,
            });
            (known == Some(choice)).then_some(option.label.as_str())
        })
    }

    fn label_for(&self, choice: ApprovalChoice) -> Option<&str> {
        self.label(choice).or_else(|| {
            (choice == ApprovalChoice::Deny)
                .then(|| self.label(ApprovalChoice::NotNow))
                .flatten()
        })
    }

    fn title(&self) -> String {
        match &self.question.approval {
            Some(approval) if self.kind == AskKind::ComputerUse => {
                format!("Allow {} on {}?", approval.tool, approval.server)
            }
            Some(approval) if approval.tool == approval.server => format!("Run {}?", approval.tool),
            Some(approval) => format!("Run {} on {}?", approval.tool, approval.server),
            None => self
                .question
                .header
                .clone()
                .unwrap_or_else(|| "Approval".into()),
        }
    }
}

const CHOICES: [(ApprovalChoice, &str, &str); 6] = [
    (ApprovalChoice::Deny, "Deny", "1"),
    (ApprovalChoice::AllowOnce, "Allow once", "2"),
    (ApprovalChoice::AllowForSession, "This session", "3"),
    (ApprovalChoice::AlwaysAllowTool, "Always tool", "4"),
    (ApprovalChoice::AlwaysAllowServer, "Always server", "5"),
    (ApprovalChoice::NotNow, "Not now", "0"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    Decide(ApprovalChoice, bool),
    Step(isize),
    Expand,
    ReturnToComposer,
}

fn key(chord: Chord<'_>) -> Option<Key> {
    if chord.other_modifier {
        return None;
    }
    if chord.shift {
        return match chord.key {
            "1" | "!" => Some(Key::Decide(ApprovalChoice::Deny, true)),
            "2" | "@" => Some(Key::Decide(ApprovalChoice::AllowOnce, true)),
            "3" | "#" => Some(Key::Decide(ApprovalChoice::AllowForSession, true)),
            "4" | "$" => Some(Key::Decide(ApprovalChoice::AlwaysAllowTool, true)),
            "5" | "%" => Some(Key::Decide(ApprovalChoice::AlwaysAllowServer, true)),
            _ => None,
        };
    }
    match chord.key {
        "up" => Some(Key::Step(-1)),
        "down" => Some(Key::Step(1)),
        "space" => Some(Key::Expand),
        "escape" => Some(Key::ReturnToComposer),
        digit => CHOICES
            .iter()
            .find(|(_, _, hint)| *hint == digit)
            .map(|(choice, _, _)| Key::Decide(*choice, false)),
    }
}

fn wide_choice(choice: ApprovalChoice) -> bool {
    matches!(
        choice,
        ApprovalChoice::AllowForSession
            | ApprovalChoice::AlwaysAllowTool
            | ApprovalChoice::AlwaysAllowServer
    )
}

fn common_choice(rows: &[Row<'_>], choice: ApprovalChoice) -> bool {
    if rows.len() < 2 || rows.iter().any(|row| row.label_for(choice).is_none()) {
        return false;
    }
    if !wide_choice(choice) {
        return true;
    }
    let Some(first) = rows[0].question.approval.as_ref() else {
        return false;
    };
    rows.iter().all(|row| {
        row.note
            && row.kind == AskKind::McpApproval
            && row.question.approval.as_ref().is_some_and(|approval| {
                approval.server == first.server
                    && (choice == ApprovalChoice::AlwaysAllowServer || approval.tool == first.tool)
            })
    })
}

impl Panel {
    fn approval_rows(&self) -> Vec<Row<'_>> {
        self.ask_card
            .iter()
            .filter_map(|card| {
                Row::new(
                    &card.request_id,
                    card.revision,
                    card.kind,
                    &card.questions,
                    card.body.as_deref(),
                )
            })
            .chain(self.queued_asks.iter().filter_map(|ask| {
                Row::new(
                    &ask.request_id,
                    ask.revision,
                    ask.kind,
                    &ask.questions,
                    ask.body.as_deref(),
                )
            }))
            .collect()
    }

    pub(in crate::panel) fn ask_head_is_grouped(&self) -> bool {
        self.ask_card.as_ref().is_some_and(|card| {
            Row::new(
                &card.request_id,
                card.revision,
                card.kind,
                &card.questions,
                card.body.as_deref(),
            )
            .is_some()
        })
    }

    pub(in crate::panel) fn sync_approval_group(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.approval_rows().is_empty() {
            if let Some(group) = self.approval_group.take()
                && group.focus.contains_focused(window, cx)
            {
                self.focus_input(window, cx);
            }
        } else if self.approval_group.is_none() {
            self.approval_group = Some(ApprovalGroup {
                focus: cx.focus_handle().tab_index(0).tab_stop(true),
                editor: cx.new(|cx| {
                    PromptInput::embedded_editor(cx, "Note to the agent (optional)").text_only()
                }),
                selected: None,
                expanded: HashSet::new(),
                scroll: gpui::ScrollHandle::new(),
                command: RefCell::new(HashMap::new()),
                attempts: HashMap::new(),
                error: None,
                #[cfg(test)]
                fact_layouts: Default::default(),
            });
        }
    }

    pub(super) fn settle_approval(
        &mut self,
        id: &str,
        attempt: u64,
        result: &Result<(), AskResponseError>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(group) = self
            .approval_group
            .as_mut()
            .filter(|group| group.attempts.get(id) == Some(&attempt))
        else {
            return false;
        };
        group.forget(id);
        match result {
            Ok(()) | Err(AskResponseError::Stale) => {
                if result.is_ok() {
                    self.answered_asks.insert(id.to_owned());
                } else {
                    self.unavailable_asks
                        .insert(id.to_owned(), self.ask_attachment_id);
                }
                self.queued_asks.retain(|ask| ask.request_id != id);
                if self
                    .ask_card
                    .as_ref()
                    .is_some_and(|card| card.request_id == id)
                {
                    self.close_ask_card(cx);
                }
            }
            Err(AskResponseError::ConnectionChanged) => {
                group.error = Some(ASK_CONNECTION_CHANGED.into())
            }
            Err(AskResponseError::Failed(error)) => group.error = Some(error.clone()),
        }
        cx.notify();
        true
    }

    fn decide_approval(
        &mut self,
        id: Option<&str>,
        visible: &[(String, Option<u64>)],
        choice: ApprovalChoice,
        cx: &mut Context<Self>,
    ) {
        let Some(group) = self.approval_group.as_ref() else {
            return;
        };
        let mut rows = self.approval_rows();
        rows.retain(|row| {
            visible
                .iter()
                .any(|(id, revision)| id == row.id && *revision == row.revision)
        });
        if id.is_none() && !common_choice(&rows, choice) {
            return;
        }
        let note = group.editor.read(cx).text_owned();
        let decisions: Vec<_> = rows
            .into_iter()
            .filter(|row| !group.attempts.contains_key(row.id) && id.is_none_or(|id| id == row.id))
            .filter_map(|row| {
                Some((
                    row.id.to_owned(),
                    AskResponse {
                        revision: row.revision,
                        answers: Some(vec![AskAnswer {
                            selected: vec![row.label_for(choice)?.to_owned()],
                            ..AskAnswer::default()
                        }]),
                        fields: (row.note && !note.is_empty()).then(|| {
                            [(
                                APPROVAL_NOTE_FIELD.into(),
                                serde_json::Value::String(note.clone()),
                            )]
                            .into()
                        }),
                    },
                ))
            })
            .take(if id.is_none() && wide_choice(choice) {
                1
            } else {
                usize::MAX
            })
            .collect();
        let Some(group) = self.approval_group.as_mut() else {
            return;
        };
        static NEXT: AtomicU64 = AtomicU64::new(1);
        group.error = None;
        for (request_id, response) in decisions {
            let attempt_id = NEXT.fetch_add(1, Ordering::Relaxed);
            group.attempts.insert(request_id.clone(), attempt_id);
            self.bridge.send(Command::AskResponse {
                session_id: self.session_id.clone(),
                request_id,
                attachment_id: self.ask_attachment_id,
                attempt_id,
                response,
            });
        }
        cx.notify();
    }

    pub(in crate::panel) fn focus_approval_shortcut(
        &self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let modifiers = event.keystroke.modifiers;
        let focus = self.approval_group.as_ref().map(|group| &group.focus);
        if let Some(focus) = focus
            && !self.approval_rows().is_empty()
            && event.keystroke.key == "k"
            && modifiers.control
            && modifiers.shift
            && !modifiers.alt
            && !modifiers.platform
            && !modifiers.function
        {
            window.focus(focus, cx);
            cx.notify();
            return true;
        }
        false
    }

    fn approval_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        visible: &[(String, Option<u64>)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(group) = self
            .approval_group
            .as_ref()
            .filter(|group| group.focus.is_focused(window))
        else {
            return false;
        };
        let modifiers = event.keystroke.modifiers;
        let Some(action) = key(Chord {
            key: &event.keystroke.key,
            shift: modifiers.shift,
            other_modifier: modifiers.platform
                || modifiers.control
                || modifiers.alt
                || modifiers.function,
        }) else {
            return false;
        };
        let rows = self.approval_rows();
        let index = group
            .selected
            .as_deref()
            .and_then(|id| rows.iter().position(|row| row.id == id))
            .unwrap_or(0);
        let Some(selected) = rows.get(index).map(|row| row.id.to_owned()) else {
            return false;
        };
        match action {
            Key::Decide(choice, all) => {
                self.decide_approval((!all).then_some(selected.as_str()), visible, choice, cx)
            }
            Key::Step(step) => {
                let index = index.saturating_add_signed(step).min(rows.len() - 1);
                let selected = rows[index].id.to_owned();
                if let Some(group) = self.approval_group.as_mut() {
                    group.selected = Some(selected);
                    group.scroll.scroll_to_item(index);
                }
            }
            Key::Expand => self.toggle_approval_row(&selected),
            Key::ReturnToComposer => self.focus_input(window, cx),
        }
        cx.notify();
        true
    }

    fn toggle_approval_row(&mut self, id: &str) {
        if let Some(group) = self.approval_group.as_mut() {
            group.selected = Some(id.to_owned());
            if !group.expanded.remove(id) {
                group.expanded.insert(id.to_owned());
            }
        }
    }

    pub(in crate::panel) fn render_approval_group(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let group = self.approval_group.as_ref()?;
        let rows = self.approval_rows();
        let first = rows.first()?;
        let visible: Snapshot = rows
            .iter()
            .map(|row| (row.id.to_owned(), row.revision))
            .collect();
        let theme = Theme::global();
        let focused = group.focus.is_focused(window);
        let selected = group
            .selected
            .as_deref()
            .filter(|id| rows.iter().any(|row| row.id == *id))
            .unwrap_or(first.id);
        let multiple = rows.len() > 1;
        let title = if multiple {
            format!("{} approvals", rows.len())
        } else {
            first.title()
        };
        let mut list = div()
            .id("approval-group-scroll")
            .flex()
            .flex_col()
            .gap_1()
            .min_h_0()
            .min_w_0();
        for row in &rows {
            let id = row.id.to_owned();
            let expanded = group.expanded.contains(row.id);
            let approval = row.question.approval.as_ref();
            // One hook approval is a card of its own: the facts are the card,
            // not a summary that hides them and a JSON copy of the same call.
            if row.kind == AskKind::HookApproval && !multiple {
                list = list.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .min_w_0()
                        .px_1()
                        .child(hook_facts(self, group, row, window, cx)),
                );
                continue;
            }
            let summary = approval.map(|approval| argument_summary(&approval.arguments));
            let description = approval
                .and_then(|approval| approval.worker.clone())
                .map(|worker| format!("Worker {worker}"))
                .unwrap_or_default();
            let mut line = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .min_w_0()
                .px_1()
                .py_0p5()
                .rounded_full()
                .bg(if focused && row.id == selected {
                    theme.chip_active_background()
                } else {
                    theme.QUOTE_BG
                });
            let display = match (&approval, multiple) {
                (Some(approval), true) if approval.tool != approval.server => {
                    format!("{} · {}", approval.tool, approval.server)
                }
                (Some(approval), true) => approval.tool.clone(),
                (Some(_), false) => summary
                    .clone()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "Arguments".into()),
                (None, _) => row.title(),
            };
            line = line.child(
                Pill::compact(
                    gpui::SharedString::from(format!("approval-row-{id}")),
                    display,
                )
                .debug_selector(format!("approval-row-{id}"))
                .on_click(cx.listener(move |panel, _, window, cx| {
                    panel.toggle_approval_row(&id);
                    if let Some(group) = &panel.approval_group {
                        group.focus.focus(window, cx);
                    }
                    cx.notify();
                })),
            );
            if multiple && let Some(summary) = summary.filter(|s| !s.is_empty()) {
                line = line.child(
                    div()
                        .flex_1()
                        .min_w(px(70.))
                        .truncate()
                        .text_size(px(11.))
                        .text_color(theme.TEXT_DIM)
                        .child(summary),
                );
            } else {
                line = line.child(div().flex_1());
            }
            if !description.is_empty() {
                line = line.child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.TEXT_DIM)
                        .child(description),
                );
            }
            // A single approval decides from the action row under the card.
            if multiple {
                let selected_options = if row.id == selected {
                    &CHOICES[..]
                } else {
                    &CHOICES[..2]
                };
                if !group.attempts.contains_key(row.id) {
                    for &(choice, label, hint) in selected_options {
                        if choice == ApprovalChoice::NotNow
                            && row.label(ApprovalChoice::Deny).is_none()
                        {
                            continue;
                        }
                        if row.label_for(choice).is_some() {
                            line = line.child(choice_pill(
                                Some(row.id),
                                visible.clone(),
                                choice,
                                choice_label(row, choice, label),
                                if row.id == selected { hint } else { "" },
                                format!("approval-{}-{choice:?}", row.id),
                                cx,
                            ));
                        }
                    }
                } else {
                    line = line.child(
                        div()
                            .px_2()
                            .text_size(px(11.))
                            .text_color(theme.TEXT_DIM)
                            .child("Sending…"),
                    );
                }
            }
            let mut item = div().flex().flex_col().min_w_0().flex_none().child(line);
            if let Some(approval) = approval
                && expanded
            {
                item = item.child(if row.kind == AskKind::HookApproval {
                    hook_facts(self, group, row, window, cx)
                } else {
                    div()
                        .px_2()
                        .font_family(theme.FONT_MONO)
                        .text_size(px(11.))
                        .child(text_selection::plain(
                            self.applet_selection.clone(),
                            format!("approval-full-{}", row.id),
                            serde_json::to_string_pretty(&approval.arguments).unwrap_or_default(),
                            window,
                            cx,
                        ))
                });
            }
            if approval.is_none() || row.kind == AskKind::ComputerUse {
                item = item.child(
                    div()
                        .px_2()
                        .whitespace_normal()
                        .text_size(px(11.))
                        .text_color(theme.TEXT_DIM)
                        .child(row.question.question.clone()),
                );
            }
            list = list.child(item);
        }
        let mut group_actions = div().flex().flex_wrap().items_center().gap_1().min_w_0();
        if multiple && group.attempts.is_empty() {
            for (choice, label, hint) in [
                (ApprovalChoice::Deny, "Deny all", "⇧1"),
                (ApprovalChoice::AllowOnce, "Allow all", "⇧2"),
                (ApprovalChoice::AllowForSession, "This session", "⇧3"),
                (ApprovalChoice::AlwaysAllowTool, "Always tool", "⇧4"),
                (ApprovalChoice::AlwaysAllowServer, "Always server", "⇧5"),
            ] {
                if common_choice(&rows, choice) {
                    group_actions = group_actions.child(approval_pill(
                        None,
                        visible.clone(),
                        choice,
                        label,
                        hint,
                        cx,
                    ));
                }
            }
        }
        let mut decisions = div()
            .id("approval-decisions")
            .debug_selector(|| "approval-decisions".into())
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap_1()
            .min_w_0();
        if !multiple {
            if group.attempts.contains_key(first.id) {
                decisions = decisions.child(
                    div()
                        .px_2()
                        .text_size(px(11.))
                        .text_color(theme.TEXT_DIM)
                        .child("Sending…"),
                );
            } else {
                decisions = decisions.children(
                    CHOICES
                        .iter()
                        .filter(|(choice, _, _)| {
                            !(*choice == ApprovalChoice::NotNow
                                && first.label(ApprovalChoice::Deny).is_none())
                        })
                        .filter(|(choice, _, _)| first.label_for(*choice).is_some())
                        .map(|&(choice, label, hint)| {
                            choice_pill(
                                Some(first.id),
                                visible.clone(),
                                choice,
                                choice_label(first, choice, label),
                                hint,
                                format!("approval-decision-{}", choice_slug(choice)),
                                cx,
                            )
                        })
                        .collect::<Vec<_>>(),
                );
            }
        }
        Some(
            super::ask_frame::frame("approval-group")
                .track_focus(&group.focus)
                .debug_selector(|| "approval-group".into())
                .on_key_down(cx.listener(move |panel, event, window, cx| {
                    if panel.approval_key(event, &visible, window, cx) {
                        cx.stop_propagation();
                    }
                }))
                .px_2()
                .py_1p5()
                .gap_1()
                .child(
                    div()
                        .id("approval-group-title")
                        .debug_selector(|| "approval-group-title".into())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(13.))
                        .child(title)
                        .child(
                            div()
                                .text_size(px(10.))
                                .font_weight(FontWeight::NORMAL)
                                .text_color(theme.TEXT_DIM)
                                .child("Ctrl+Shift+K to focus"),
                        )
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|panel, _, window, cx| {
                                if let Some(group) = &panel.approval_group {
                                    group.focus.focus(window, cx);
                                }
                            }),
                        ),
                )
                .child(
                    div()
                        .relative()
                        .flex()
                        .flex_col()
                        .min_h_0()
                        .debug_selector(|| "approval-group-viewport".into())
                        .max_h(px(230.).min(window.viewport_size().height * 0.36))
                        .child(crate::transcript_scroll::tracked_vertical(
                            list,
                            &group.scroll,
                        ))
                        .child(crate::scrollbar::vertical(
                            &group.scroll,
                            "approval-group-scrollbar",
                        )),
                )
                .child(decisions)
                .child(group_actions)
                .children(group.error.as_ref().map(|message| {
                    div()
                        .text_size(px(11.))
                        .text_color(theme.TEXT_DIM)
                        .child(message.clone())
                }))
                .when(rows.iter().any(|row| row.note), |card| {
                    card.child(
                        embedded_reply_frame(&group.editor, false, window, cx)
                            .flex_none()
                            .debug_selector(|| "approval-note".into()),
                    )
                })
                .into_any_element(),
        )
    }
}

fn argument_summary(args: &serde_json::Value) -> String {
    let Some(args) = args.as_object() else {
        return String::new();
    };
    let mut args = args.iter().collect::<Vec<_>>();
    args.sort_by_key(|(key, value)| {
        let identity = key.as_str() == "id" || key.ends_with("_id") || key.ends_with("_key");
        let simple = !value.is_object() && !value.is_array();
        (!identity, !simple)
    });
    args.into_iter()
        .take(2)
        .map(|(key, value)| {
            let text = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned);
            let short = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let mut chars = short.chars();
            let prefix: String = chars.by_ref().take(34).collect();
            let suffix = if chars.next().is_some() { "…" } else { "" };
            format!("{key}: {prefix}{suffix}")
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn approval_pill(
    id: Option<&str>,
    visible: Snapshot,
    choice: ApprovalChoice,
    label: &'static str,
    hint: &'static str,
    cx: &mut Context<Panel>,
) -> Pill {
    let key = format!("approval-{}-{choice:?}", id.unwrap_or("all"));
    choice_pill(id, visible, choice, label, hint, key, cx)
}

/// One decision as a pill: its shortcut hint rides inside the label.
fn choice_pill(
    id: Option<&str>,
    visible: Snapshot,
    choice: ApprovalChoice,
    label: &'static str,
    hint: &'static str,
    selector: String,
    cx: &mut Context<Panel>,
) -> Pill {
    let id = id.map(str::to_owned);
    let variant = if choice == ApprovalChoice::AllowOnce {
        PillVariant::Primary
    } else {
        PillVariant::Compact
    };
    Pill::new(
        variant,
        gpui::SharedString::from(format!(
            "approval-{}-{choice:?}",
            id.as_deref().unwrap_or("all")
        )),
        label,
    )
    .debug_selector(selector)
    .h(px(22.))
    .px_1p5()
    .text_size(px(11.))
    .child(div().opacity(0.7).text_size(px(9.)).child(hint))
    .on_click(cx.listener(move |panel, _, window, cx| {
        if let Some(group) = &panel.approval_group {
            group.focus.focus(window, cx);
        }
        panel.decide_approval(id.as_deref(), &visible, choice, cx);
    }))
}

/// A shared decision says "Queue" on a cold wake, where Deny would drop it.
fn choice_label(row: &Row<'_>, choice: ApprovalChoice, label: &'static str) -> &'static str {
    if choice == ApprovalChoice::Deny && row.kind == AskKind::ColdWake {
        "Queue"
    } else {
        label
    }
}

/// The selector a decision's pill carries: its label, in kebab case.
fn choice_slug(choice: ApprovalChoice) -> String {
    choice.label().to_lowercase().replace(' ', "-")
}

/// The facts a hook approval shows, in the order a person decides from: why
/// the call was stopped, what it runs, where, and why the agent asks for it.
const HOOK_FACTS: [(&str, &str); 4] = [
    ("hook reason", "Hook reason"),
    ("command", "Command"),
    ("cwd", "Working directory"),
    ("agent justification", "Agent justification"),
];

/// Height the command shows before it scrolls inside its own viewport.
const COMMAND_HEIGHT: f32 = 132.;

/// A hook approval's arguments as readable rows, each laid out once and in
/// full: nothing is cut to a summary the owner would have to expand again.
/// Every value is selectable, so the guarded command and its working
/// directory can be copied for inspection before deciding.
fn hook_facts(
    panel: &Panel,
    group: &ApprovalGroup,
    row: &Row<'_>,
    window: &Window,
    cx: &App,
) -> gpui::Div {
    let theme = Theme::global();
    let mut facts = div()
        .debug_selector(|| "approval-facts".into())
        .flex()
        .flex_col()
        .gap_1p5()
        .min_w_0();
    let Some(arguments) = row
        .question
        .approval
        .as_ref()
        .and_then(|approval| approval.arguments.as_object())
    else {
        return facts.child(
            div()
                .text_size(px(12.))
                .text_color(theme.TEXT_DIM)
                .child("No arguments"),
        );
    };
    let known = HOOK_FACTS
        .iter()
        .filter_map(|(key, label)| arguments.get(*key).map(|value| (*key, *label, value)));
    let rest = arguments
        .iter()
        .filter(|(key, _)| !HOOK_FACTS.iter().any(|(known, _)| known == &key.as_str()))
        .map(|(key, value)| (key.as_str(), key.as_str(), value));
    for (key, label, value) in known.chain(rest) {
        let text = value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| serde_json::to_string_pretty(value).unwrap_or_default());
        let command = key == "command";
        let (leaf, layout) = selectable_fact(
            panel.applet_selection.clone(),
            format!("approval-fact-{}-{key}", row.id),
            text,
            command,
            window,
            cx,
        );
        #[cfg(test)]
        group.record_fact(key, &layout);
        #[cfg(not(test))]
        let _ = layout;
        let mut block = div()
            .min_w_0()
            .whitespace_normal()
            .rounded_md()
            .bg(theme.QUOTE_BG)
            .px_2()
            .py_1()
            .child(leaf);
        if command {
            let viewport = format!("approval-command-{}", row.id);
            let handle = group.command_scroll(row.id);
            block = div()
                .debug_selector(move || viewport)
                .relative()
                .flex()
                .flex_col()
                .min_w_0()
                .max_h(px(COMMAND_HEIGHT))
                .child(crate::transcript_scroll::tracked_vertical(
                    div()
                        .id(format!("approval-command-scroll-{}", row.id))
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(block),
                    &handle,
                ))
                .child(crate::scrollbar::vertical(
                    &handle,
                    "approval-command-scrollbar",
                ));
        }
        let selector = format!("approval-fact-{}", fact_slug(key));
        facts = facts.child(
            div()
                .debug_selector(move || selector)
                .flex()
                .flex_col()
                .gap_0p5()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(theme.TEXT_DIM)
                        .child(label.to_owned()),
                )
                .child(block),
        );
    }
    facts
}

/// A fact leaf drawn through the selection controller, so dragging or
/// double-clicking copies exactly the guarded text the owner sees.
fn selectable_fact(
    selection: gpui::Entity<crate::text_selection::TextSelection>,
    key: String,
    text: String,
    monospace: bool,
    window: &Window,
    cx: &App,
) -> (gpui::AnyElement, gpui::TextLayout) {
    let theme = Theme::global();
    let mut style = window.text_style();
    if monospace {
        style.font_family = theme.FONT_MONO.into();
    }
    style.font_size = px(12.).into();
    style.color = crate::theme::to_hsla(theme.TEXT);
    let mut highlights = Vec::new();
    if let Some(highlight) = selection.read(cx).highlight(&key, text.len()) {
        highlights.push(highlight);
    }
    let styled = StyledText::new(text.clone()).with_default_highlights(&style, highlights);
    let layout = styled.layout().clone();
    let leaf = text_selection::selectable(selection, key, text, layout.clone(), styled, cx);
    (leaf, layout)
}

fn fact_slug(key: &str) -> String {
    key.to_lowercase().replace([' ', '_'], "-")
}

#[cfg(test)]
impl ApprovalGroup {
    /// What one fact painted, so its test reads the layout the owner reads.
    fn record_fact(&self, key: &str, layout: &gpui::TextLayout) {
        self.fact_layouts
            .borrow_mut()
            .insert(key.to_owned(), layout.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_kinds_offer_only_the_grants_the_daemon_sent() {
        let fixture = |kind, choices: &[ApprovalChoice]| {
            let question = AskQuestion {
                question: "Approve?".into(),
                header: None,
                allow_other: false,
                multi_select: false,
                approval: Some(ToolApproval {
                    server: "fixture".into(),
                    tool: "fixture".into(),
                    arguments: serde_json::Value::Null,
                    worker: None,
                    choices: choices.to_vec(),
                }),
                options: choices
                    .iter()
                    .map(|choice| jcode_sdk::AskOption {
                        label: choice.label().into(),
                        description: None,
                    })
                    .collect(),
            };
            let questions = [question];
            let row = Row::new("r", Some(0), kind, &questions, None).unwrap();
            assert_eq!(
                row.title(),
                if kind == AskKind::ComputerUse {
                    "Allow fixture on fixture?"
                } else {
                    "Run fixture?"
                }
            );
            let available = CHOICES
                .iter()
                .filter_map(|(choice, _, _)| row.label(*choice).map(|_| *choice))
                .collect::<Vec<_>>();
            assert_eq!(available, choices);
        };
        use ApprovalChoice::*;
        fixture(
            AskKind::McpApproval,
            &[
                Deny,
                AllowOnce,
                AllowForSession,
                AlwaysAllowTool,
                AlwaysAllowServer,
            ],
        );
        fixture(AskKind::WorkerMcpApproval, &[Deny, AllowOnce]);
        fixture(AskKind::ComputerUse, &[Deny, AllowForSession, NotNow]);
        let legacy = serde_json::from_value::<Vec<AskQuestion>>(serde_json::json!([{
            "question":"Wake?", "options":[{"label":"Queue without waking (Recommended)"},{"label":"Allow for this sending session"}]
        }])).unwrap();
        let wake = Row::new("wake", Some(0), AskKind::ColdWake, &legacy, None).unwrap();
        assert_eq!(
            wake.label_for(Deny),
            Some("Queue without waking (Recommended)")
        );
        assert_eq!(
            wake.label(AllowForSession),
            Some("Allow for this sending session")
        );
        assert_eq!(wake.label(AllowOnce), None);
        assert_eq!(wake.label(AlwaysAllowServer), None);
    }

    #[test]
    fn keys_match_the_rungs_and_distinguish_group_actions() {
        for (choice, _, hint) in CHOICES {
            assert_eq!(
                key(Chord {
                    key: hint,
                    shift: false,
                    other_modifier: false
                }),
                Some(Key::Decide(choice, false))
            );
        }
        for (digit, choice) in [
            ("!", ApprovalChoice::Deny),
            ("2", ApprovalChoice::AllowOnce),
        ] {
            assert_eq!(
                key(Chord {
                    key: digit,
                    shift: true,
                    other_modifier: false
                }),
                Some(Key::Decide(choice, true))
            );
            assert_eq!(
                key(Chord {
                    key: digit,
                    shift: true,
                    other_modifier: true
                }),
                None
            );
        }
        assert_eq!(
            key(Chord {
                key: "down",
                shift: false,
                other_modifier: false
            }),
            Some(Key::Step(1))
        );
    }
}
