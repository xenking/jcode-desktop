//! Protocol history to transcript items. A pure translation: it reads no
//! panel, so the paged-in history, the provisional prefix and the demo
//! fixtures all build rows the same way.
use super::*;

/// Causes older daemons wrote for settings the user changed himself, deferred
/// forms included ("you chose it while the agent was busy; …"). A current
/// daemon never stores or sends such rows; a prefix keeps older sessions quiet.
const LEGACY_USER_SETTING_CAUSES: [&str; 3] = [
    "you chose it",
    "you changed the mode",
    "chosen during the previous turn, applied at the next request",
];

fn is_user_setting_row(content: &str) -> bool {
    content
        .strip_suffix(')')
        .and_then(|row| row.rsplit_once(" ("))
        .is_some_and(|(_, cause)| {
            LEGACY_USER_SETTING_CAUSES
                .iter()
                .any(|user| cause.starts_with(user))
        })
}

/// Whether the notice rows ending the transcript already say `message`.
pub(super) fn notice_in_trailing_run(items: &[Item], message: &str) -> bool {
    items
        .iter()
        .rev()
        .take_while(|item| matches!(item, Item::SwarmWorkerNotice(_)))
        .any(|item| matches!(item, Item::SwarmWorkerNotice(held) if held == message))
}

/// One quiet row for skipped-tool notices, merging a run of them. The daemon
/// tags new records; sessions written before that tag carry the same line as
/// user text, so the parsed text covers both.
const INTERRUPTION_NOTICE_PREFIX: &str = "[User interrupted: ";
const INTERRUPTION_NOTICE_SUFFIX: &str = " remaining tool(s) skipped]";

fn parse_interruption_notice(text: &str) -> Option<u32> {
    let inner = text
        .trim()
        .strip_prefix(INTERRUPTION_NOTICE_PREFIX)?
        .strip_suffix(INTERRUPTION_NOTICE_SUFFIX)?;
    match inner.trim().parse() {
        Ok(skipped) => Some(skipped),
        Err(_) => None,
    }
}

fn push_interruption_notice(items: &mut Vec<Item>, skipped_tools: u32) {
    if let Some(Item::InterruptionNotice {
        notices,
        skipped_tools: total,
    }) = items.last_mut()
    {
        *notices += 1;
        *total += skipped_tools;
        return;
    }
    items.push(Item::InterruptionNotice {
        notices: 1,
        skipped_tools,
    });
}

/// Convert protocol history into transcript items. Shared by the
/// authoritative reply and the provisional on-disk prefix so both paint
/// identically.
pub(super) fn build(
    messages: Vec<jcode_sdk::HistoryMessage>,
    images: Vec<jcode_sdk::RenderedImage>,
) -> (Vec<Item>, HashMap<usize, i64>) {
    let mut user_times = HashMap::new();
    let mut images_by_prompt: HashMap<usize, Vec<jcode_sdk::RenderedImage>> = HashMap::new();
    let mut images_by_message: HashMap<usize, Vec<jcode_sdk::RenderedImage>> = HashMap::new();
    let mut trailing_images = Vec::new();
    for image in images {
        if matches!(image.source, jcode_sdk::RenderedImageSource::UserInput) {
            if let Some(jcode_sdk::RenderedImageAnchor::UserPrompt { ordinal }) = image.anchor {
                images_by_prompt.entry(ordinal).or_default().push(image);
            }
            continue;
        }
        if let Some(index) = image.history_message_index {
            // The boundary counts protocol messages, including hidden tool
            // rows, rather than visible desktop transcript items.
            images_by_message
                .entry(index.min(messages.len()))
                .or_default()
                .push(image);
            continue;
        }
        match &image.anchor {
            Some(jcode_sdk::RenderedImageAnchor::UserPrompt { ordinal }) => {
                images_by_prompt.entry(*ordinal).or_default().push(image);
            }
            _ => trailing_images.push(image),
        }
    }
    let mut items = Vec::with_capacity(messages.len() + trailing_images.len());
    let mut user_ordinal = 0;
    let mut assistant_before_tool = None;
    let message_count = messages.len();
    for (index, message) in messages.into_iter().enumerate() {
        if let Some(images) = images_by_message.remove(&index) {
            items.extend(
                images
                    .into_iter()
                    .map(|image| Item::Image(TranscriptImage::from_rendered(image))),
            );
        }
        if let Some(row) =
            compaction::WakeRow::new(&message.role, &message.content, message.timestamp_ms)
        {
            items.push(Item::Wake(row));
            assistant_before_tool = None;
            continue;
        }
        // The harness notice for skipped tools is user-role text for the
        // model. A typed role marks new records; the parsed line covers
        // sessions stored before that marker existed.
        if matches!(message.role.as_str(), "interruption_notice" | "user")
            && let Some(skipped) = parse_interruption_notice(&message.content)
        {
            assistant_before_tool = None;
            // Image anchors count user-role history messages, so a legacy
            // notice still advances the prompt ordinal even though it is not
            // a numbered prompt.
            if message.role == "user" {
                user_ordinal += 1;
            }
            push_interruption_notice(&mut items, skipped);
            continue;
        }
        match message.role.as_str() {
            "user" => {
                assistant_before_tool = None;
                let prompt = agent_message::history_user_item_with_attachments(
                    message.content,
                    message.attachments,
                    images_by_prompt.contains_key(&user_ordinal),
                    message.timestamp_ms,
                    message.author.as_ref(),
                );
                if let Some(at) = message.timestamp_ms
                    && matches!(prompt, Item::User(_))
                {
                    user_times.insert(items.len(), at);
                }
                let has_image_owner = classify::accepts_prompt_images(&prompt);
                items.push(prompt);
                if let Some(images) = images_by_prompt.remove(&user_ordinal)
                    && has_image_owner
                {
                    items.extend(
                        images
                            .into_iter()
                            .map(|image| Item::Image(TranscriptImage::from_rendered(image))),
                    );
                }
                user_ordinal += 1;
            }
            "assistant" => {
                assistant_before_tool = None;
                if !message.content.trim().is_empty() {
                    if message.response_stats.is_none() {
                        assistant_before_tool = Some(items.len());
                    }
                    items.push(Item::history_assistant(
                        message.content,
                        message.response_stats.is_some(),
                    ));
                }
                if message.response_stats.is_some() || message.timestamp_ms.is_some() {
                    let mut stats = message
                        .response_stats
                        .map(response_stats::ResponseStats::from)
                        .unwrap_or_default();
                    stats.at_ms = message.timestamp_ms;
                    if !stats.is_empty() {
                        items.push(Item::ResponseStats(stats));
                    }
                }
            }
            "tool" => {
                // The settled opener can live on a different history page.
                if message.tool.as_ref().is_some_and(|tool| tool.ask_receipt) {
                    continue;
                }
                if let Some(index) = assistant_before_tool.take()
                    && message.tool.is_some()
                    && let Item::Assistant(text) = &mut items[index]
                {
                    items[index] = Item::AssistantOutput {
                        text: std::mem::take(text),
                        phase: AssistantOutputPhase::Update,
                        stream_id: None,
                    };
                }
                if let Some(tool) = message.tool {
                    if tool.name == "ask"
                        && let Some(at) = message.timestamp_ms
                    {
                        user_times.insert(items.len(), at);
                    }
                    items.push(Item::Tool {
                        ask: ask::resolve_record(&tool.name, tool.ask.as_deref(), &message.content),
                        call_id: tool.id,
                        name: tool.name,
                        input: tool.input.to_string(),
                        // A stored failure reads like the live one: the
                        // daemon reported the result text as the error.
                        error: tool.is_error.then(|| message.content.clone()),
                        output: message.content,
                        done: true,
                    });
                }
            }
            // A stored compaction divider. Its body already carries the
            // label and the expandable detail, so it renders identically
            // before and after a reload.
            "compaction" => {
                if !message.content.trim().is_empty() {
                    items.push(Item::Compaction(compaction::CompactionRow::complete(
                        message.content,
                    )));
                }
            }
            // Setting changes share the compact notice row.
            "setting_change" if is_user_setting_row(&message.content) => {}
            "swarm_worker_notice" | "setting_change" | "mode_notice"
                if !message.content.trim().is_empty() =>
            {
                items.push(Item::SwarmWorkerNotice(message.content));
            }
            // A stored automatic memory injection. Like the compaction
            // divider, its body already carries the label and the
            // expandable detail, so the reloaded row matches the live one.
            "memory" => {
                if !message.content.trim().is_empty() {
                    items.push(Item::Memory(compaction::CompactionRow::auto_recalled(
                        message.content,
                        message.memory,
                    )));
                }
            }
            // The stored record of an ask an attached client opened.
            "system"
                if message
                    .ask
                    .as_ref()
                    .is_some_and(|ask| ask.opened_by.is_some()) =>
            {
                if let Some(record) = message.ask {
                    items.push(Item::ClientDecision(record));
                }
            }
            _ => {}
        }
    }
    if let Some(images) = images_by_message.remove(&message_count) {
        trailing_images.splice(0..0, images);
    }
    items.extend(
        trailing_images
            .into_iter()
            .map(|image| Item::Image(TranscriptImage::from_rendered(image))),
    );
    (items, user_times)
}

#[cfg(test)]
mod context_feed_tests {
    use super::*;

    #[gpui::test]
    fn context_feed_mode_notice_is_full_only_live_or_restored(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new("s".into(), None, None, crate::harness::spawn_inert(), cx);
            panel.set_clean_chat(Some(true), cx);
            panel
        });
        let notice = "Modes loaded: /review, /selfdev";
        let event = ApiEvent::SwarmWorkerNotice {
            session_id: "s".into(),
            message: notice.into(),
        };
        panel.update(vcx, |panel, cx| panel.apply(&event, cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("swarm-worker-notice").is_none());

        panel.update(vcx, |panel, cx| {
            let messages = serde_json::from_value(serde_json::json!([
                {"role": "user", "content": "Modes loaded: /review, /selfdev"},
                {"role": "assistant", "content": "The review is complete."},
                {"role": "mode_notice", "content": notice}
            ]))
            .unwrap();
            panel.load_history(messages, Vec::new(), cx);
            panel.apply(&event, cx);
            assert_eq!(
                panel.items.len(),
                3,
                "the replay must not duplicate the notice"
            );
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("swarm-worker-notice").is_none());
        assert!(vcx.debug_bounds("prompt-number-0-1").is_some());
        assert!(vcx.debug_bounds("assistant-response").is_some());

        panel.update(vcx, |panel, cx| panel.set_clean_chat(Some(false), cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("swarm-worker-notice").is_some());
    }

    #[test]
    fn context_feed_hides_restored_skill_tools_in_clean_chat() {
        let messages = serde_json::from_value(serde_json::json!([
            {"role": "tool", "content": "## Skill: tdd\n\nInstructions",
             "tool": {"id": "a", "name": "skill_manage", "input": {"action": "load", "name": "tdd"}}},
            {"role": "tool", "content": "Instructions",
             "tool": {"id": "b", "name": "read", "input": {"file_path": "/home/user/.jcode/skills/tdd/SKILL.md"}}},
            {"role": "tool", "content": "Not found",
             "tool": {"id": "c", "name": "read", "is_error": true, "input": {"file_path": "/home/user/.jcode/skills/missing/SKILL.md"}}},
            {"role": "tool", "content": "Source code",
             "tool": {"id": "d", "name": "read", "input": {"file_path": "src/main.rs"}}}
        ]))
        .unwrap();
        let (items, _) = build(messages, Vec::new());
        let visible: Vec<_> = items
            .iter()
            .filter(|item| clean_chat::conversation_item(item))
            .filter_map(|item| match item {
                Item::Tool { call_id, .. } => Some(call_id.as_str()),
                _ => None,
            })
            .collect();
        assert!(visible.is_empty(), "unexpected tool cards: {visible:?}");
    }

    #[test]
    fn context_feed_keeps_file_metadata_in_restored_prompt() {
        let message = serde_json::from_value(serde_json::json!({
            "role": "user", "content": "review this",
            "attachments": [{"type": "file", "name": "notes.txt", "mime": "text/plain", "size": 23}]
        }))
        .unwrap();
        let (items, _) = build(vec![message], Vec::new());
        let [Item::User(prompt)] = items.as_slice() else {
            panic!("expected exactly one prompt, got {items:?}");
        };
        assert_eq!(prompt.as_str(), "review this");
        assert!(serde_json::to_string(prompt).unwrap().contains("notes.txt"));
    }

    #[test]
    fn context_feed_keeps_file_metadata_without_live_payload() {
        let prompt = items::UserPrompt::from_wire(
            "review this".into(),
            vec![jcode_sdk::api::Attachment::File {
                name: "notes.txt".into(),
                mime: "text/plain".into(),
                size: 23,
                data: Some("PRIVATE_FILE_PAYLOAD".into()),
                path: None,
            }],
        );
        let stored = serde_json::to_string(&prompt).unwrap();
        assert!(!stored.contains("PRIVATE_FILE_PAYLOAD"));
        assert!(stored.contains("notes.txt"));
    }

    #[gpui::test]
    fn context_feed_file_attachment_paints_once_and_reveals_metadata(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new("s".into(), None, None, crate::harness::spawn_inert(), cx);
            panel.set_clean_chat(Some(true), cx);
            panel.items.push(Item::User(items::UserPrompt::from_wire(
                String::new(),
                vec![jcode_sdk::api::Attachment::File {
                    name: "notes.txt".into(),
                    mime: "text/plain".into(),
                    size: 23,
                    data: None,
                    path: Some("/client/notes.txt".into()),
                }],
            )));
            let messages = serde_json::from_value(serde_json::json!([{
                "role": "user", "content": "",
                "attachments": [{"type": "file", "name": "notes.txt", "mime": "text/plain", "size": 23, "path": "/other/notes.txt"}]
            }]))
            .unwrap();
            panel.load_history(messages, Vec::new(), cx);
            assert!(matches!(panel.items.as_slice(), [Item::User(_)]));
            panel
        });
        vcx.run_until_parked();
        let chip = vcx
            .debug_bounds("transcript-file-attachment")
            .expect("visible file chip");
        assert!(vcx.debug_bounds("transcript-file-metadata").is_none());
        vcx.simulate_click(chip.center(), Default::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("transcript-file-metadata").is_some());
    }

    #[gpui::test]
    fn context_feed_skill_call_is_full_only_even_when_expanded(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new("s".into(), None, None, crate::harness::spawn_inert(), cx);
            panel.set_clean_chat(Some(true), cx);
            panel
        });
        let input = serde_json::json!({"action": "load", "name": "tdd"});
        let output = "## Skill: tdd\n\nAgent instructions";
        let start = ApiEvent::ToolStart {
            session_id: "s".into(),
            call_id: "a".into(),
            name: "skill_manage".into(),
        };
        let delta = ApiEvent::ToolInputDelta {
            session_id: "s".into(),
            call_id: "a".into(),
            delta: input.to_string(),
        };
        let done = ApiEvent::ToolDone {
            session_id: "s".into(),
            call_id: "a".into(),
            name: "skill_manage".into(),
            output: output.into(),
            error: None,
            codemode: None,
            ask: None,
            memory: None,
        };
        panel.update(vcx, |panel, cx| {
            for event in [&start, &delta, &done] {
                panel.apply(event, cx);
            }
        });
        for restored in [false, true] {
            if restored {
                panel.update(vcx, |panel, cx| {
                    let messages = serde_json::from_value(serde_json::json!([{
                        "role": "tool", "content": output,
                        "tool": {"id": "a", "name": "skill_manage", "input": input}
                    }]))
                    .unwrap();
                    panel.load_history(messages, Vec::new(), cx);
                    for event in [&start, &delta, &done] {
                        panel.apply(event, cx);
                    }
                    assert_eq!(
                        panel.items.len(),
                        1,
                        "the replay must not duplicate the tool"
                    );
                });
            }
            vcx.run_until_parked();
            assert!(
                vcx.debug_bounds("tool-header").is_none(),
                "skill card in Chat (restored={restored})"
            );

            panel.update(vcx, |panel, cx| panel.set_clean_chat(Some(false), cx));
            vcx.run_until_parked();
            let header = vcx.debug_bounds("tool-header").expect("skill card in Full");
            if vcx.debug_bounds("tool-detail").is_none() {
                vcx.simulate_click(header.center(), Default::default());
                vcx.run_until_parked();
            }
            assert!(
                vcx.debug_bounds("tool-detail").is_some(),
                "expanded output in Full"
            );

            panel.update(vcx, |panel, cx| panel.set_clean_chat(Some(true), cx));
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("tool-header").is_none());
            assert!(vcx.debug_bounds("tool-detail").is_none());
        }
    }

    #[gpui::test]
    fn context_feed_tool_attachment_is_a_single_clickable_image(cx: &mut gpui::TestAppContext) {
        let (_, vcx) = cx.add_window_view(|_, cx| {
            let mut panel = Panel::new("s".into(), None, None, crate::harness::spawn_inert(), cx);
            panel.set_clean_chat(Some(true), cx);
            let image = jcode_sdk::RenderedImage {
                session_image: None,
                history_message_index: None,
                media_type: "image/png".into(),
                data: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=".into(),
                label: Some("diagram.png".into()),
                source: jcode_sdk::RenderedImageSource::ToolResult { tool_name: "read".into() },
                anchor: Some(jcode_sdk::RenderedImageAnchor::ToolCall { id: "image-call".into() }),
            };
            panel.apply(
                &ApiEvent::SidePaneImages {
                    session_id: "s".into(),
                    images: vec![image.clone()],
                },
                cx,
            );
            panel.load_history(Vec::new(), vec![image], cx);
            assert!(matches!(panel.items.as_slice(), [Item::Image(_)]));
            panel
        });
        vcx.run_until_parked();
        let chip = vcx
            .debug_bounds("transcript-tool-attachment")
            .expect("visible tool attachment");
        assert!(vcx.debug_bounds("image-preview-full").is_none());
        vcx.simulate_click(chip.center(), Default::default());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("image-preview-full").is_some());
    }
}

#[cfg(test)]
mod client_decision_tests {
    use super::*;

    fn system_row(ask: Option<Box<jcode_session_types::AskRecord>>) -> jcode_sdk::HistoryMessage {
        jcode_sdk::HistoryMessage { id: None, author: None,
            memory: None,
            timestamp_ms: None,
            response_stats: None,
            role: "system".into(),
            content: "[Decision asked by Review hub (an attached client, not you) in this session; key merge:1748]".into(),
            attachments: Vec::new(),
            tool: None,
            ask,
        }
    }

    #[test]
    fn a_stored_client_ask_record_becomes_a_decision_row_and_other_system_rows_stay_hidden() {
        let record = Box::new(crate::panel::ask_fixtures::client_record());
        let (items, prompt_times) = build(
            vec![system_row(Some(record.clone())), system_row(None)],
            Vec::new(),
        );
        assert_eq!(items, vec![Item::ClientDecision(record)]);
        assert!(prompt_times.is_empty(), "a decision is not a user prompt");
    }
}

#[cfg(test)]
mod interruption_notice_tests {
    use super::*;

    fn message(role: &str, content: &str) -> jcode_sdk::HistoryMessage {
        serde_json::from_value(serde_json::json!({"role": role, "content": content}))
            .expect("valid history message")
    }

    fn notice(skipped: u32) -> String {
        format!("{INTERRUPTION_NOTICE_PREFIX}{skipped}{INTERRUPTION_NOTICE_SUFFIX}")
    }

    #[test]
    fn a_typed_notice_is_a_system_row_and_not_a_user_prompt() {
        let (items, times) = build(
            vec![
                message("user", "run the tools"),
                message("interruption_notice", &notice(2)),
                message("assistant", "resumed"),
            ],
            Vec::new(),
        );
        assert_eq!(
            items[1],
            Item::InterruptionNotice {
                notices: 1,
                skipped_tools: 2,
            }
        );
        assert!(!classify::is_pinnable_prompt(&items[1]));
        assert_eq!(prompt::prompt_number(&items, 1), None);
        assert_eq!(prompt::prompt_number(&items, 0), Some(1));
        assert!(times.len() <= 1);
    }

    #[test]
    fn four_consecutive_notices_collapse_to_one_row() {
        let (items, _) = build(
            vec![
                message("interruption_notice", &notice(1)),
                message("interruption_notice", &notice(1)),
                message("interruption_notice", &notice(1)),
                message("interruption_notice", &notice(1)),
            ],
            Vec::new(),
        );
        assert_eq!(
            items,
            vec![Item::InterruptionNotice {
                notices: 4,
                skipped_tools: 4,
            }]
        );
    }

    #[test]
    fn a_legacy_user_notice_renders_as_a_system_row() {
        let (items, times) = build(vec![message("user", &notice(3))], Vec::new());
        assert_eq!(
            items,
            vec![Item::InterruptionNotice {
                notices: 1,
                skipped_tools: 3,
            }]
        );
        assert!(times.is_empty(), "a legacy notice is not a user prompt");
    }

    #[test]
    fn a_legacy_notice_keeps_later_prompt_image_anchors() {
        let image: jcode_sdk::RenderedImage = serde_json::from_value(serde_json::json!({
            "media_type": "image/png",
            "data": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=",
            "source": {"kind": "user_input"},
            "anchor": {"kind": "user_prompt", "ordinal": 1},
        }))
        .expect("valid rendered image");
        let (items, _) = build(
            vec![
                message("user", &notice(1)),
                message("user", "prompt with image"),
            ],
            vec![image],
        );
        assert!(matches!(items[0], Item::InterruptionNotice { .. }));
        assert!(matches!(items[1], Item::User(_)));
        assert!(
            matches!(items[2], Item::Image(_)),
            "the image stays on the second user-role message"
        );
    }
}
