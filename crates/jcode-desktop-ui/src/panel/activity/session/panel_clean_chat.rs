use super::chrome::pretty_model_label;
use super::*;

pub(super) fn conversation_item(item: &Item) -> bool {
    match item {
        Item::User(prompt) => classify::is_pinnable_prompt(item) || !prompt.files().is_empty(),
        Item::Assistant(text) | Item::AssistantOutput { text, .. } => !text.trim().is_empty(),
        Item::Image(image) => match &image.source {
            jcode_sdk::RenderedImageSource::UserInput => true,
            jcode_sdk::RenderedImageSource::ToolResult { .. } => false,
            jcode_sdk::RenderedImageSource::Other { role } => role == "assistant",
        },
        Item::Applet(_) => true,
        // Pending asks already live in the interactive card. A successful
        // open/update/list call is only a receipt, not another decision.
        // A resolved AskRecord (including a decline) or a failure belongs
        // in the conversation; full history still contains every trace row.
        Item::Tool {
            name,
            done: true,
            ask,
            input,
            error,
            ..
        } if name == "ask" => {
            ask.is_some() || error.is_some() || !decision::management_receipt(input)
        }
        // The agent's answer travels as a tool call, yet it is the reply itself.
        Item::Tool {
            name,
            input,
            output,
            done,
            error,
            ..
        } if name == "user_response" => {
            user_response::answer(name, input, output, *done, error.as_deref()).is_some()
        }
        Item::AgentMessage {
            is_prompt, message, ..
        } => *is_prompt || classify::is_external(message),
        Item::SideQuestion(_) => true,
        Item::Tool { .. }
        | Item::Reasoning(_)
        | Item::BackgroundTask { .. }
        | Item::Todos(_)
        | Item::ResponseStats(_)
        | Item::Error(_)
        | Item::Stopped(_)
        | Item::ProviderGuardrailRetry { .. }
        | Item::Compaction(_)
        | Item::ModelSwitch(_)
        | Item::Memory(_)
        | Item::Wake(_)
        | Item::CacheMiss(_) => false,
        // Mode announcements share the generic notice row in live and restored history.
        Item::SwarmWorkerNotice(message) => {
            !message.starts_with("Mode loaded: /") && !message.starts_with("Modes loaded: /")
        }
        Item::AutoPokeNotice(_) | Item::ClientDecision(_) | Item::InterruptionNotice { .. } => true,
    }
}

pub(super) fn active_error(items: &[Item]) -> Option<usize> {
    for (index, item) in items.iter().enumerate().rev() {
        match item {
            // A dismissed error is gone from the pinned blockers too.
            item if item.dismissed() => {}
            Item::Error(_) | Item::Stopped(_) => return Some(index),
            Item::User(_) if conversation_item(item) => break,
            item if item
                .assistant_text()
                .is_some_and(|text| !markdown::public_transcript(text).trim().is_empty()) =>
            {
                break;
            }
            _ => {}
        }
    }
    None
}

/// An answered `ask` is the person's reply, not assistant work.
fn is_user_reply(item: &Item) -> bool {
    matches!(
        item,
        Item::Tool {
            name,
            done: true,
            ask,
            error,
            ..
        } if name == "ask" && classify::answered(ask.as_deref(), error.as_deref())
    )
}

/// Visible answer rows carry the assistant heading in both display modes.
fn is_assistant_row(item: &Item) -> bool {
    matches!(item, Item::Assistant(_) | Item::AssistantOutput { .. })
}

/// A row that ends the previous turn and starts the next one.
fn is_turn_boundary(item: &Item) -> bool {
    is_user_reply(item)
        || matches!(
            item,
            Item::User(_)
                | Item::AutoPokeNotice(_)
                | Item::InterruptionNotice { .. }
                | Item::SwarmWorkerNotice(_)
                | Item::Error(_)
                | Item::Stopped(_)
                | Item::CacheMiss(_)
                | Item::ProviderGuardrailRetry { .. }
                | Item::ClientDecision(_)
                | Item::AgentMessage { .. }
                | Item::SideQuestion(_)
        )
}

/// The assistant row that opens its turn: no visible assistant row has
/// rendered since the last prompt or notice. Hidden reasoning and tool rows
/// are not in the rendered rows, so they cannot consume the turn header.
fn assistant_turn_start(
    rows: &[TranscriptRenderRow],
    row_index: usize,
    items: &Transcript,
    current: Option<&Item>,
) -> bool {
    let is_assistant = match current {
        Some(item) => is_assistant_row(item),
        None => rows
            .get(row_index)
            .is_some_and(|row| is_assistant_row(row.source.item(items))),
    };
    if !is_assistant {
        return false;
    }
    for previous in rows[..row_index.min(rows.len())].iter().rev() {
        let item = previous.source.item(items);
        if is_assistant_row(item) {
            return false;
        }
        if is_turn_boundary(item) {
            return true;
        }
    }
    true
}

impl Panel {
    /// The model serving this session, phrased like the composer's chip. Unknown
    /// before the runtime reports an identity, so the boundary can still show.
    fn turn_model_label(&self) -> Option<String> {
        let model = self.model.as_deref().or_else(|| {
            self.worker_record
                .as_ref()
                .and_then(|record| record.model.as_deref())
        })?;
        let model = pretty_model_label(Some(model));
        Some(
            match self
                .provider
                .as_deref()
                .map(str::trim)
                .filter(|provider| !provider.is_empty())
            {
                Some(provider) => format!("{provider}/{model}"),
                None => model,
            },
        )
    }

    /// Boundaries belong to the following turn, not the preceding message.
    pub(super) fn turn_header(
        &self,
        rows: &[TranscriptRenderRow],
        row_index: usize,
        items: &Transcript,
        current: Option<&Item>,
    ) -> Option<gpui::AnyElement> {
        let row = rows.get(row_index)?;
        let item = current.unwrap_or_else(|| row.source.item(items));
        let owner = matches!(item, Item::User(_)) && classify::is_pinnable_prompt(item);
        if !owner && !assistant_turn_start(rows, row_index, items, current) {
            return None;
        }
        let label = if owner {
            "Me".to_owned()
        } else {
            self.turn_model_label()
                .unwrap_or_else(|| "Assistant".to_owned())
        };
        let time = if owner {
            self.user_clock(row.index)
        } else {
            items
                .iter()
                .enumerate()
                .skip(row.index.min(items.len()))
                .take_while(|(_, item)| !is_turn_boundary(item))
                .filter_map(|(index, item)| match item {
                    Item::ResponseStats(stats)
                        if index.checked_sub(1).and_then(|i| items.get(i)).is_some_and(
                            |item| {
                                matches!(item, Item::Assistant(_) | Item::AssistantOutput { .. })
                            },
                        ) =>
                    {
                        stats
                            .at_ms
                            .and_then(|ms| self.transcript_clock_label(ms, index))
                    }
                    _ => None,
                })
                .next()
        };
        let icon: Option<&'static [u8]> = if owner {
            None
        } else {
            match self.provider.as_deref() {
                Some("openai") => Some(include_bytes!("../../../../../../assets/icons/openai.svg")),
                Some("anthropic") | Some("claude") => Some(include_bytes!(
                    "../../../../../../assets/icons/anthropic.svg"
                )),
                Some("google") | Some("gemini") => {
                    Some(include_bytes!("../../../../../../assets/icons/google.svg"))
                }
                _ => Some(include_bytes!("../../../../../../assets/icons/jcode.svg")),
            }
        };
        let theme = Theme::global();
        Some(
            div()
                .debug_selector(|| "turn-header".into())
                .flex()
                .flex_col()
                .gap_1()
                .pb_2()
                .child(div().w_full().h(px(1.)).bg(theme.PANEL_BORDER))
                .child({
                    let selector_label = label.clone();
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .px_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .min_w_0()
                                .when_some(icon, |el, icon| {
                                    el.child(
                                        gpui::svg()
                                            .data(icon)
                                            .size(px(12.))
                                            .text_color(theme.TEXT_DIM),
                                    )
                                })
                                .child(
                                    crate::panel::response_stats::transcript_time()
                                        .debug_selector(move || {
                                            format!("turn-header-model:{selector_label}")
                                        })
                                        .child(label),
                                ),
                        )
                        .when_some(time, |el, time| {
                            el.child(
                                crate::panel::response_stats::transcript_time()
                                    .debug_selector(|| "turn-header-time".into())
                                    .child(crate::panel::response_stats::transcript_time_text(
                                        time,
                                    )),
                            )
                        })
                })
                .into_any_element(),
        )
    }
}

pub(super) fn screenshot_fixture() -> Vec<Item> {
    let reasoning = jcode_render_core::reasoning_line_markup("## Respecting the todo lane");
    let history = serde_json::from_value(serde_json::json!([
        {"role": "user", "content": "What did the earlier check cover?"},
        {"role": "assistant", "content": "Archived note. The previous check covered the original baseline only."},
        {"role": "user", "content": "Check the import again and give me the results."},
        {"role": "assistant", "content": format!("{reasoning}The import is running. I will compare the row counts before and after the retry, then check that the output is consistent.")},
        {"role": "tool", "content": "Internal tool output", "tool": {"id": "audit", "name": "read", "input": {}}},
        {"role": "tool", "content": "Ask withdrawn.", "tool": {"id": "closed", "name": "ask", "input": {"action":"withdraw"}}},
        {"role": "assistant", "response_stats": {"output_tokens": 64}, "content": "The import passed. Every source record appears once, and the second run produced the same output.\n\nNo records were dropped. The exported report matches the source totals."}
    ])).expect("valid clean chat history fixture");
    crate::panel::history_items::build(history, vec![]).0
}

pub(super) fn remap_anchor(
    old: &[TranscriptRenderRow],
    new: &[TranscriptRenderRow],
    offset: gpui::ListOffset,
) -> Option<gpui::ListOffset> {
    let positions: HashMap<usize, usize> = new
        .iter()
        .enumerate()
        .map(|(position, row)| (row.index, position))
        .collect();
    let start = offset.item_ix.min(old.len());
    let matched = (start..old.len())
        .chain((0..start).rev())
        .find_map(|index| Some((index, *positions.get(&old.get(index)?.index)?)))?;
    Some(gpui::ListOffset {
        item_ix: matched.1,
        offset_in_item: if matched.0 == offset.item_ix {
            offset.offset_in_item
        } else {
            px(0.)
        },
    })
}

pub(super) struct PendingApproval {
    pub tool_name: String,
    pub description: String,
}

impl Panel {
    pub(super) fn clean_chat_with_display(&self, display: &crate::config::DisplayConfig) -> bool {
        self.clean_chat_override
            .unwrap_or(display.clean_chat_default)
    }

    pub(crate) fn clean_chat_enabled(&self) -> bool {
        self.clean_chat_with_display(&crate::config::display())
    }

    pub(super) fn shows_transcript_activity(&self) -> bool {
        self.activity_active() && self.ask_card.is_none()
    }

    pub(super) fn set_clean_chat(&mut self, override_mode: Option<bool>, cx: &mut Context<Self>) {
        self.clean_chat_override = override_mode;
        cx.notify();
    }

    pub(super) fn toggle_clean_chat(&mut self, cx: &mut Context<Self>) {
        self.set_clean_chat(Some(!self.clean_chat_enabled()), cx);
    }

    /// The transcript display as two explicit modes: every event, or only
    /// the conversation. Ctrl+Shift+J still flips between them.
    pub(super) fn render_clean_chat_toggle(
        &self,
        cx: &mut Context<Self>,
    ) -> crate::components::ToggleButtonGroup {
        use crate::components::{ToggleButtonGroup, ToggleSegment, Tooltip};
        const ID: &str = "clean-chat-toggle";
        const KEYS: &str = "Ctrl+Shift+J";
        let clean = self.clean_chat_enabled();
        let segment = |id: &'static str, icon: &'static [u8], label: &'static str, on: bool| {
            ToggleSegment::new(id, icon, label)
                .selected(clean == on)
                .tooltip(Tooltip::text(label).key_hint(KEYS))
                .on_click(cx.listener(move |panel, _, _, cx| {
                    panel.set_clean_chat(Some(on), cx);
                    cx.stop_propagation();
                }))
        };
        ToggleButtonGroup::new(ID, "Transcript display")
            .debug_selector(ID)
            .relative()
            .h(px(chrome::TAB_HEIGHT))
            .segment(segment(
                "clean-chat-mode-full",
                include_bytes!("../../../../../../assets/icons/list.svg"),
                "Full transcript",
                false,
            ))
            .segment(segment(
                "clean-chat-mode-clean",
                include_bytes!("../../../../../../assets/icons/comment.svg"),
                "Clean chat",
                true,
            ))
            .children(crate::fixture_control_targets::marker(
                move || {
                    if clean {
                        "clean-chat-on"
                    } else {
                        "clean-chat-off"
                    }
                    .into()
                },
                || Some(self.session_id.clone()),
            ))
    }

    pub(super) fn render_chat_blockers(
        &self,
        error: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let approval = self.pending_approval.as_ref();
        if self.transcript_only || (approval.is_none() && error.is_none()) {
            return None;
        }
        Some(
            div()
                .id("chat-blockers")
                .debug_selector(|| "chat-blockers".into())
                .flex_none()
                .flex()
                .flex_col()
                .gap_1()
                .px_3()
                .pt_1()
                .max_h(window.viewport_size().height * 0.25)
                .overflow_y_scroll()
                .when_some(approval, |el, approval| {
                    let theme = Theme::global();
                    el.child(
                        div()
                            .debug_selector(|| "chat-pending-approval".into())
                            .rounded_xl()
                            .px_3()
                            .py_2()
                            .bg(theme.HEADER_BG)
                            .text_size(px(12.))
                            .child(format!("Approval needed: {}", approval.tool_name))
                            .child(
                                div()
                                    .text_color(theme.TEXT_DIM)
                                    .child(approval.description.clone()),
                            )
                            .child(
                                div().child("Review with `jcode permissions` on the runtime host."),
                            ),
                    )
                })
                .when_some(error, |el, index| {
                    el.child(self.render_item(
                        index,
                        &self.items[index],
                        &crate::config::display(),
                        false,
                        px(1.),
                        window,
                        cx,
                    ))
                })
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `debug_bounds` needs a `'static` selector; the label comes from the
    /// production formatting so the test cannot drift from it.
    fn model_selector() -> &'static str {
        Box::leak(
            format!(
                "turn-header-model:openai/{}",
                pretty_model_label(Some("gpt-5.6-sol"))
            )
            .into_boxed_str(),
        )
    }

    #[gpui::test]
    fn live_automation_prompt_never_gets_a_human_echo(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            Panel::new(
                "live-author".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            )
        });
        panel.update(vcx, |panel, cx| {
            panel.set_clean_chat(Some(false), cx);
            let inject = |client_id: &str, content: &str, author: serde_json::Value| {
                serde_json::from_value::<ApiEvent>(serde_json::json!({
                    "ev": "soft_interrupt_injected",
                    "session_id": "live-author",
                    "point": "turn_start",
                    "client_ids": [client_id],
                    "content": content,
                    "author": author,
                }))
                .unwrap()
            };
            panel.apply_event(
                &inject(
                    "review-1",
                    "Review the changes",
                    serde_json::json!({"kind": "automation", "source": "review-hub"}),
                ),
                cx,
            );
            panel.apply_event(
                &inject("human-1", "Start the review", serde_json::json!({"kind": "human"})),
                cx,
            );
            let rows = panel.transcript_render_rows_with_display(&crate::config::display());
            assert_eq!(rows.len(), 2, "automation and human input get one row each");
            assert!(matches!(&panel.items[rows[0].index], Item::AgentMessage { from_name: Some(name), message, .. }
                if name == "Automation review-hub" && message == "Review the changes"));
            assert!(matches!(&panel.items[rows[1].index], Item::User(text) if text == "Start the review"));
        });
    }

    #[gpui::test]
    fn clean_chat_keeps_automation_prompt_visible_after_reload(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            Panel::new(
                "history-author".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            )
        });
        panel.update(vcx, |panel, cx| {
            panel.set_clean_chat(Some(true), cx);
            let message = |content: &str, author| jcode_sdk::HistoryMessage {
                id: None,
                role: "user".into(),
                content: content.into(),
                author,
                timestamp_ms: None,
                attachments: Vec::new(),
                response_stats: None,
                tool: None,
                ask: None,
                memory: None,
            };
            let history = vec![
                message("DM from fox: Internal chatter", None),
                message(
                    "Review the changes",
                    Some(jcode_session_types::MessageAuthor::Automation { source: "review-hub".into() }),
                ),
            ];
            panel.load_history(history.clone(), vec![], cx);
            panel.load_history(history, vec![], cx);
            let rows = panel.transcript_render_rows_with_display(&crate::config::display());
            assert_eq!(rows.len(), 1, "show the typed prompt but not internal chatter");
            assert!(matches!(&panel.items[rows[0].index], Item::AgentMessage { from_name: Some(name), message, .. }
                if name == "Automation review-hub" && message == "Review the changes"));
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("agent-message-sender").is_some());
    }

    #[gpui::test]
    fn clean_chat_restores_automation_prompt_attachments(cx: &mut gpui::TestAppContext) {
        let (_, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new(
                "history-author-attachments".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            );
            panel.set_clean_chat(Some(true), cx);
            panel.load_history(
                vec![jcode_sdk::HistoryMessage {
                    id: None,
                    role: "user".into(),
                    content: format!("Review the changes\n{}", jcode_session_types::paste_marker(1)),
                    author: Some(jcode_session_types::MessageAuthor::Automation {
                        source: "review-hub".into(),
                    }),
                    attachments: vec![jcode_session_types::StoredAttachment::PastedText {
                        text: "A pasted review note".into(),
                        anchor: Some(1),
                    }],
                    timestamp_ms: None,
                    response_stats: None,
                    tool: None,
                    ask: None,
                    memory: None,
                }],
                vec![jcode_sdk::RenderedImage {
                    session_image: None,
                    history_message_index: None,
                    media_type: "image/png".into(),
                    data: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=".into(),
                    label: Some("review.png".into()),
                    source: jcode_sdk::RenderedImageSource::UserInput,
                    anchor: Some(jcode_sdk::RenderedImageAnchor::UserPrompt { ordinal: 0 }),
                }],
                cx,
            );
            assert!(matches!(panel.items.first(), Some(Item::AgentMessage { from_name: Some(name), .. })
                if name == "Automation review-hub"));
            panel
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("agent-message-sender").is_some());
        let summary = vcx
            .debug_bounds("agent-message-summary")
            .expect("automation prompt");
        vcx.simulate_click(summary.center(), Default::default());
        vcx.run_until_parked();
        let paste = vcx.debug_bounds("sent-paste-0-0");
        let image = vcx.debug_bounds("transcript-user-image-chip");
        assert!(
            paste.is_some() && image.is_some(),
            "restored paste: {}, image: {}",
            paste.is_some(),
            image.is_some()
        );
        vcx.simulate_click(paste.unwrap().center(), Default::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("sent-paste-content-0-0").is_some());
        assert!(vcx.debug_bounds("transcript-fallback-thumbnail").is_some());
        let image = vcx.debug_bounds("transcript-user-image-chip").unwrap();
        vcx.simulate_click(image.center(), Default::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("image-preview-full").is_some());
    }

    #[gpui::test]
    fn clean_chat_shows_work_and_confirmed_interruption_without_trace(
        cx: &mut gpui::TestAppContext,
    ) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new(
                "clean-status".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            );
            panel.set_clean_chat(Some(true), cx);
            panel.items.push(Item::User("Run a check".into()));
            panel
        });
        panel.update(vcx, |panel, cx| {
            panel.apply(
                &ApiEvent::SessionStatus {
                    session_id: "clean-status".into(),
                    status: "thinking".into(),
                    pending_soft_interrupts: None,
                },
                cx,
            );
            panel.apply(
                &ApiEvent::ToolStart {
                    session_id: "clean-status".into(),
                    call_id: "check".into(),
                    name: "read".into(),
                },
                cx,
            );
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("transcript-activity").is_some());
        assert!(vcx.debug_bounds("tool-header").is_none());
        assert!(vcx.debug_bounds("prompt-number-0-1").is_some());
        panel.update(vcx, |panel, cx| {
            panel.apply(
                &ApiEvent::SessionStatus {
                    session_id: "clean-status".into(),
                    status: "cancelled".into(),
                    pending_soft_interrupts: None,
                },
                cx,
            )
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("transcript-activity").is_none());
        assert!(vcx.debug_bounds("response-stop-notice").is_some());
        assert!(vcx.debug_bounds("tool-header").is_none());
    }

    #[gpui::test]
    fn clean_chat_ask_lifecycle_keeps_the_answer_not_the_management_calls(
        cx: &mut gpui::TestAppContext,
    ) {
        let row = |action: &str, output: &str| Item::Tool {
            call_id: format!("call-{action}"),
            name: "ask".into(),
            input: format!(r#"{{"action":"{action}","request_id":"request-1"}}"#),
            output: output.into(),
            done: true,
            error: None,
            ask: ask::resolve_record("ask", None, output),
        };
        let rows = [
            row("open", "Waiting for you"),
            row("update", "Question updated"),
            row("list", "Pending questions checked"),
            row("withdraw", "Ask withdrawn."),
            row(
                "wait",
                "User answers:\n1. Corrected question? -> B (comment: my note)",
            ),
        ];
        let Item::Tool {
            ask: Some(record), ..
        } = &rows[4]
        else {
            panic!("missing answer")
        };
        let displayed = decision::selection_segments(4, Some(record), "", "", None, false);
        assert_eq!(displayed[0].1, "Corrected question?");
        assert!(displayed[1].1.contains("my note"));
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new(
                "clean-ask-updates".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            );
            panel.set_clean_chat(Some(true), cx);
            *panel.items = rows.into();
            panel
        });
        vcx.run_until_parked();
        panel.read_with(vcx, |panel, _| {
            let visible: Vec<_> = panel
                .transcript_render_rows_with_display(&crate::config::display())
                .iter()
                .map(|r| r.index)
                .collect();
            assert_eq!(
                visible,
                [4],
                "a tool receipt is not a second owner decision"
            );
            assert_eq!(
                panel.items.len(),
                5,
                "the full event history must be retained"
            );
        });
    }

    #[gpui::test]
    fn clean_chat_numbers_prompts_and_decisions_together(cx: &mut gpui::TestAppContext) {
        let (_, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new("clean-numbers".into(), None, None, crate::harness::spawn_inert(), cx);
            panel.set_clean_chat(Some(true), cx);
            *panel.items = vec![
                Item::User("First".into()),
                Item::Tool { call_id: "ask-1".into(), name: "ask".into(),
                    input: r#"{"questions":[{"question":"Which?","options":[{"label":"A"},{"label":"B"}]}]}"#.into(),
                    output: "User answers:\n1. Which? -> B".into(), done: true, error: None,
                    ask: ask::resolve_record("ask", None, "User answers:\n1. Which? -> B") },
                Item::User("Next".into()),
            ];
            panel
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("prompt-number-0-1").is_some());
        assert!(vcx.debug_bounds("decision-number-2").is_some());
        assert!(vcx.debug_bounds("prompt-number-2-3").is_some());
        assert!(vcx.debug_bounds("tool-header").is_none());
    }

    #[gpui::test]
    fn clean_chat_keeps_failure_and_force_stop_action_visible(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new(
                "clean-stop".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            );
            panel.set_clean_chat(Some(true), cx);
            panel.items.push(Item::User("Run".into()));
            panel.items.push(Item::error("System error".into()));
            panel
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("recovery-error").is_some());
        panel.update(vcx, |panel, cx| {
            panel.items.push(Item::User("Retry".into()));
            let mut notice = turn::StopNotice::cancel_requested();
            notice.title = "Stop not confirmed".into();
            panel.items.push(Item::Stopped(notice));
            cx.notify();
        });
        vcx.run_until_parked();
        let button = vcx
            .debug_bounds("force-stop-button")
            .expect("force stop is available");
        vcx.simulate_click(button.center(), Default::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("response-stop-notice").is_some());
        panel.read_with(vcx, |panel, _| assert!(matches!(panel.items.last(), Some(Item::Stopped(notice)) if notice.title == "Force stop requested")));
    }

    fn text(id: &str, text: &str) -> ApiEvent {
        ApiEvent::TextDelta {
            session_id: "clean-phases".into(),
            text: text.into(),
            message_id: Some(id.into()),
        }
    }

    fn text_done(id: &str) -> ApiEvent {
        ApiEvent::TextDone {
            session_id: "clean-phases".into(),
            message_id: Some(id.into()),
        }
    }

    fn turn_done() -> ApiEvent {
        jcode_desktop_harness::synthetic_turn_done("clean-phases")
    }

    #[gpui::test]
    fn clean_chat_paints_stream_and_final_without_toggling(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new(
                "clean-phases".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            );
            panel.set_clean_chat(Some(true), cx);
            panel.model = Some("gpt-5.6-sol".into());
            panel.provider = Some("openai".into());
            panel.items.push(Item::User("Running".into()));
            panel
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("assistant-response").is_none());
        assert!(vcx.debug_bounds(model_selector()).is_none());
        panel.update(vcx, |panel, cx| {
            panel.apply(&text("reply", "Live answer"), cx)
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("assistant-response").is_some());
        let model = model_selector();
        assert!(vcx.debug_bounds(model).is_some());
        panel.update(vcx, |panel, cx| {
            panel.apply(&text_done("reply"), cx);
            panel.apply(&turn_done(), cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds(model).is_some());
        assert!(vcx.debug_bounds("clean-chat-final").is_none());
    }

    #[gpui::test]
    fn an_assistant_turn_after_a_prompt_has_a_model_separator(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new(
                "turn-sep-user".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            );
            panel.set_clean_chat(Some(true), cx);
            panel.model = Some("gpt-5.6-sol".into());
            panel.provider = Some("openai".into());
            *panel.items = vec![Item::User("Explain".into()), Item::Assistant("Done".into())];
            panel
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("turn-header").is_some());
        assert!(vcx.debug_bounds(model_selector()).is_some());
        assert!(vcx.debug_bounds("clean-chat-user").is_none());
        assert!(vcx.debug_bounds("clean-chat-final").is_none());
    }

    #[gpui::test]
    fn turn_headers_precede_content_at_wide_and_narrow_widths(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new(
                "turn-layout".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            );
            panel.model = Some("gpt-5.6-sol".into());
            panel.provider = Some("openai".into());
            *panel.items = vec![Item::User("Explain".into()), Item::Assistant("Done".into())];
            panel
        });
        for clean in [false, true] {
            panel.update(vcx, |panel, cx| panel.set_clean_chat(Some(clean), cx));
            for width in [900., 420.] {
                vcx.simulate_resize(gpui::size(px(width), px(800.)));
                vcx.run_until_parked();
                let owner = vcx
                    .debug_bounds("turn-header-model:Me")
                    .expect("owner header");
                let model = vcx
                    .debug_bounds(model_selector())
                    .expect("assistant header");
                let answer = vcx.debug_bounds("assistant-response").expect("answer");
                assert!(owner.bottom() < model.top());
                assert!(model.bottom() <= answer.top());
                assert!(
                    vcx.debug_bounds("turn-header-time").is_none(),
                    "replayed messages without timestamps must not acquire a clock"
                );
            }
        }
    }

    #[test]
    fn answered_ask_is_a_turn_boundary() {
        let answer = "User answers:\n1. Which? -> B";
        let items: Transcript = vec![
            Item::User("Ask".into()),
            Item::Assistant("Before".into()),
            Item::Tool {
                call_id: "ask-1".into(),
                name: "ask".into(),
                input: r#"{"questions":[]}"#.into(),
                output: answer.into(),
                done: true,
                error: None,
                ask: ask::resolve_record("ask", None, answer),
            },
            Item::Assistant("After".into()),
        ]
        .into();
        let rows: Vec<TranscriptRenderRow> = (0..items.len())
            .map(|index| TranscriptRenderRow {
                index,
                source: TranscriptRowSource::Settled(index),
                role: None,
                show_label: false,
            })
            .collect();
        assert!(assistant_turn_start(&rows, 3, &items, None));
    }

    #[gpui::test]
    fn hidden_tool_work_does_not_consume_the_model_separator(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new(
                "turn-sep-hidden-tool".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            );
            panel.set_clean_chat(Some(true), cx);
            panel.model = Some("gpt-5.6-sol".into());
            panel.provider = Some("openai".into());
            *panel.items = vec![
                Item::User("Check the build".into()),
                Item::Tool {
                    call_id: "check".into(),
                    name: "bash".into(),
                    input: r#"{"command":"cargo check"}"#.into(),
                    output: "ok".into(),
                    done: true,
                    error: None,
                    ask: None,
                },
                Item::Assistant("The build passed.".into()),
            ];
            panel
        });
        vcx.run_until_parked();
        // Clean chat hides ordinary tool rows, so the visible answer is the
        // first rendered assistant row of the turn.
        assert!(vcx.debug_bounds("turn-header").is_some());
        assert!(vcx.debug_bounds(model_selector()).is_some());
    }

    #[gpui::test]
    fn an_assistant_turn_after_a_notice_has_a_model_separator(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new(
                "turn-sep-notice".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            );
            panel.set_clean_chat(Some(true), cx);
            panel.model = Some("gpt-5.6-sol".into());
            panel.provider = Some("openai".into());
            *panel.items = vec![
                Item::User("Explain".into()),
                Item::InterruptionNotice {
                    notices: 1,
                    skipped_tools: 2,
                },
                Item::Assistant("Done".into()),
            ];
            panel
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("interruption-notice-1").is_some());
        assert!(vcx.debug_bounds("turn-header").is_some());
        assert!(vcx.debug_bounds(model_selector()).is_some());
    }

    #[gpui::test]
    fn clean_chat_turn_header_survives_text_updates_and_reload(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new(
                "clean-phases".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            );
            panel.set_clean_chat(Some(true), cx);
            panel.model = Some("gpt-5.6-sol".into());
            panel.provider = Some("openai".into());
            panel
                .items
                .push(Item::User("Compare chronological results".into()));
            for event in [
                text("commentary", "Final is a word, not a phase."),
                text_done("commentary"),
                ApiEvent::ReasoningDelta {
                    session_id: "clean-phases".into(),
                    text: "## Respecting the todo lane\nPrivate reasoning".into(),
                },
                text("report", "Uncorrected report"),
            ] {
                panel.apply(&event, cx);
            }
            panel
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("clean-chat-user").is_none());
        assert!(vcx.debug_bounds("clean-chat-update").is_none());
        assert!(vcx.debug_bounds("clean-chat-responding").is_none());
        assert!(vcx.debug_bounds("clean-chat-final").is_none());
        assert!(vcx.debug_bounds("turn-header").is_some());
        assert!(vcx.debug_bounds("reasoning-inline").is_none());
        panel.update(vcx, |panel, cx| {
            panel.apply(
                &ApiEvent::TextReplace {
                    session_id: "clean-phases".into(),
                    text: "Corrected report.".into(),
                    message_id: Some("report".into()),
                },
                cx,
            );
            panel.apply(&text_done("report"), cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("turn-header").is_some());

        let snapshot = panel.read_with(vcx, |panel, cx| {
            serde_json::to_vec(&panel.snapshot_for_reload(cx)).unwrap()
        });
        let (restored, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new(
                "clean-phases".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            );
            panel.restore_snapshot(serde_json::from_slice(&snapshot).unwrap(), cx);
            panel
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("clean-chat-final").is_none());
        restored.update(vcx, |panel, cx| panel.apply(&turn_done(), cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("turn-header").is_some());
        assert!(vcx.debug_bounds("reasoning-inline").is_none());
        restored.read_with(vcx, |panel, _| {
            assert!(panel.items.iter().any(|item| matches!(item, Item::AssistantOutput { text, phase: AssistantOutputPhase::Final, .. } if text == "Corrected report.")));
        });
    }

    #[gpui::test]
    fn clean_chat_does_not_promote_tool_prefaces_retracted_or_stopped_text(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new("clean-phases".into(), None, None, crate::harness::spawn_inert(), cx);
            panel.set_clean_chat(Some(true), cx);
            panel.items.push(Item::User("Check tool output".into()));
            for value in [
                serde_json::json!({"ev":"text_delta", "message_id":"tool-preface", "text":"Started checking."}),
                serde_json::json!({"ev":"text_done", "message_id":"tool-preface"}),
                serde_json::json!({"ev":"tool_start", "call_id":"check", "name":"read"}),
                serde_json::json!({"ev":"tool_done", "call_id":"check", "name":"read", "output":"private"}),
                serde_json::json!({"ev":"text_delta", "message_id":"retracted", "text":"Retracted answer"}),
                serde_json::json!({"ev":"text_done", "message_id":"retracted"}),
                serde_json::json!({"ev":"text_replace", "message_id":"retracted", "text":""}),
                serde_json::json!({"ev":"turn_done"}),
                serde_json::json!({"ev":"text_delta", "message_id":"stopped", "text":"Partial answer"}),
                serde_json::json!({"ev":"text_done", "message_id":"stopped"}),
                serde_json::json!({"ev":"session_status", "status":"cancelled"}),
                serde_json::json!({"ev":"turn_done"}),
            ] {
                let mut value = value;
                value["session_id"] = "clean-phases".into();
                panel.apply(&serde_json::from_value(value).unwrap(), cx);
            }
            panel
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("turn-header").is_some());
        assert!(vcx.debug_bounds("clean-chat-update").is_none());
        assert!(vcx.debug_bounds("clean-chat-final").is_none());
        assert!(vcx.debug_bounds("tool-header").is_none());
    }

    #[gpui::test]
    fn clean_chat_keeps_anchor_draft_and_live_text_through_reload(cx: &mut gpui::TestAppContext) {
        cx.update(crate::bind_workspace_keys);
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new(
                "clean-anchor".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            );
            for turn in 0..40 {
                panel
                    .items
                    .push(Item::User(format!("Question {turn}").into()));
                panel
                    .items
                    .push(Item::Reasoning(format!("Reasoning {turn}")));
                panel
                    .items
                    .push(Item::Assistant(format!("Public response {turn}")));
            }
            panel
        });
        vcx.update(|window, cx| {
            let input = panel.read(cx).input.clone();
            input.update(cx, |input, cx| {
                input.set_content("Unsent draft".into(), cx);
                input.set_caret(4, cx);
                window.focus(&input.editor_focus(), cx);
            });
            panel.update(cx, |panel, cx| {
                panel.stick_to_bottom = false;
                panel.transcript_list.scroll_to(gpui::ListOffset {
                    item_ix: 41,
                    offset_in_item: px(3.),
                });
                cx.notify();
            });
        });
        vcx.run_until_parked();
        let before = vcx.debug_bounds("selectable-text-41-0").unwrap().top();
        let draft = panel.read_with(vcx, |panel, cx| panel.input.read(cx).snapshot());
        vcx.simulate_keystrokes(shortcuts::CLEAN_CHAT_CHORD);
        vcx.run_until_parked();
        let after = vcx.debug_bounds("selectable-text-41-0").unwrap().top();
        assert!(
            (after - before).abs() <= px(1.),
            "anchor moved from {before:?} to {after:?}"
        );
        panel.read_with(vcx, |panel, cx| {
            assert_eq!(panel.input.read(cx).snapshot(), draft);
            assert_eq!(panel.clean_chat_override, Some(true));
            assert!(!panel.stick_to_bottom);
        });
        vcx.update(|window, cx| {
            assert!(panel.read(cx).input.read(cx).is_focused(window));
        });

        panel.update(vcx, |panel, cx| {
            panel.apply_event(
                &ApiEvent::ReasoningDelta {
                    session_id: "clean-anchor".into(),
                    text: "Hidden live reasoning".into(),
                },
                cx,
            );
            panel.apply_event(
                &ApiEvent::TextDelta {
                    session_id: "clean-anchor".into(),
                    text: "Public live answer".into(),
                    message_id: None,
                },
                cx,
            );
            panel.jump_to_latest(cx);
        });
        vcx.run_until_parked();
        let live = format!("selectable-text-{}-0", usize::MAX).leak();
        assert!(vcx.debug_bounds(live).is_some());
        let snapshot = panel.read_with(vcx, |panel, cx| {
            serde_json::to_vec(&panel.snapshot_for_reload(cx)).unwrap()
        });
        let (restored, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new(
                "clean-anchor".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            );
            panel.restore_snapshot(serde_json::from_slice(&snapshot).unwrap(), cx);
            panel
        });
        vcx.run_until_parked();
        assert!(
            vcx.debug_bounds(live).is_some(),
            "reloaded public stream must paint"
        );
        restored.read_with(vcx, |panel, cx| {
            assert_eq!(panel.input.read(cx).snapshot(), draft);
            assert_eq!(panel.clean_chat_override, Some(true));
            assert_eq!(
                panel.items.len(),
                121,
                "private reasoning settles into unmodified history"
            );
        });
    }

    #[gpui::test]
    fn clean_chat_leaves_active_decisions_and_recovery_outside_the_stream(
        cx: &mut gpui::TestAppContext,
    ) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new(
                "clean-blockers".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            );
            panel.items.push(Item::error("Already handled".into()));
            panel.items.push(Item::User("Can we begin?".into()));
            panel.items.push(Item::Assistant("Ready".into()));
            panel.set_clean_chat(Some(true), cx);
            panel
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("recovery-error").is_none());
        panel.update(vcx, |panel, cx| {
            panel.items.push(Item::error("Current failure".into()));
            let event = serde_json::from_value(serde_json::json!({
                "ev":"ask_request", "session_id":"clean-blockers", "tool_call_id":"ask-test",
                "request_id":"ask-test", "questions":[{"question":"Proceed?", "options":[
                    {"label":"Yes"},{"label":"No"}
                ]}]
            }))
            .unwrap();
            panel.apply_event(&event, cx);
            panel.apply_event(
                &ApiEvent::PermissionRequest {
                    session_id: "clean-blockers".into(),
                    request_id: "approval-test".into(),
                    tool_name: "test-tool".into(),
                    description: "Approval fixture".into(),
                },
                cx,
            );
        });
        vcx.run_until_parked();
        let blockers = vcx.debug_bounds("chat-blockers").unwrap();
        assert!(blockers.intersects(&vcx.debug_bounds("recovery-error").unwrap()));
        assert!(blockers.intersects(&vcx.debug_bounds("chat-pending-approval").unwrap()));
        assert!(vcx.debug_bounds("transcript-row-2").is_none());
        let option = vcx
            .debug_bounds("ask-option-0-1")
            .expect("active Ask remains actionable");
        vcx.simulate_click(option.center(), Default::default());
        panel.read_with(vcx, |panel, _| {
            assert!(panel.ask_card.as_ref().unwrap().chosen[0].contains(&1))
        });
    }
}
