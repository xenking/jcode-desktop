use super::*;
use crate::harness::Command;

/// An MCP approval as the harness sends it, with `text` as its long argument.
fn approval_event(request_id: &str, text: &str) -> ApiEvent {
    serde_json::from_value(serde_json::json!({
        "ev": "ask_request", "session_id": "session-a", "kind": "mcp_approval",
        "request_id": request_id, "tool_call_id": "", "revision": 0,
        "body": {"type":"input","bind":"approval_note","field":{"label":"Note to the agent (optional)"}},
        "questions": [{
            "header": "MCP approval",
            "question": "Allow MCP tool \"slack_post\" on server \"xdev\" with arguments {...} ... (truncated, 2516 chars total)?",
            "options": [
                {"label": "Deny"}, {"label": "Allow once"},
                {"label": "Always allow this tool"},
                {"label": "Always allow every tool on this server"}
            ],
            "approval": {
                "server": "xdev", "tool": "slack_post",
                "arguments": {"dryRun": true, "ref": "@vlad", "text": text},
                "choices": ["deny", "allow_once", "always_allow_tool", "always_allow_server"]
            }
        }]
    }))
    .unwrap()
}

fn answers(commands: &std::sync::mpsc::Receiver<Command>) -> Vec<Vec<String>> {
    commands
        .try_iter()
        .filter_map(|command| match command {
            Command::AskResponse { response, .. } => Some(
                response
                    .answers
                    .unwrap_or_default()
                    .into_iter()
                    .flat_map(|answer| answer.selected)
                    .collect(),
            ),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn five_grouped_approvals_accept_mixed_and_bulk_hotkeys(cx: &mut gpui::TestAppContext) {
    cx.update(crate::bind_workspace_keys);
    let (bridge, commands) = crate::harness::spawn_recording();
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.set_test_bridge(bridge);
        workspace.push_test_panel("session-a", cx);
        workspace
    });
    let panel = workspace.read_with(vcx, |w, _| w.test_panel(0)).unwrap();
    panel.update(vcx, |panel, cx| {
        panel.load_history(vec![], vec![], cx);
        panel.test_settled_conversation(1, cx);
    });
    vcx.update(|window, cx| panel.update(cx, |panel, cx| panel.focus_input(window, cx)));
    vcx.run_until_parked();
    panel.update(vcx, |panel, cx| {
        for index in 0..4 {
            panel.apply(
                &approval_event(&format!("approval-{index}"), "short note from agent"),
                cx,
            );
        }
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("approval-group").is_some());
    assert!(vcx.debug_bounds("approval-note").is_some());
    let composer = vcx.debug_bounds("composer-text-slot").unwrap();
    assert!(vcx.debug_bounds("approval-group").unwrap().bottom() <= composer.top());
    for selector in [
        "approval-row-approval-0",
        "approval-row-approval-1",
        "approval-row-approval-2",
        "approval-row-approval-3",
    ] {
        assert!(vcx.debug_bounds(selector).is_some());
    }
    vcx.simulate_input("123");
    panel.read_with(vcx, |panel, cx| {
        assert_eq!(panel.input.read(cx).text_owned(), "123");
    });
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let submissions = commands.try_iter().collect::<Vec<_>>();
    assert!(
        !submissions
            .iter()
            .any(|cmd| matches!(cmd, Command::AskResponse { .. }))
    );
    assert!(submissions.iter().any(|cmd| match cmd {
        Command::Send { content, .. } => content == "123",
        Command::QueuePrompt { prompt, .. } => prompt.content == "123",
        _ => false,
    }));
    assert!(vcx.debug_bounds("approval-group").is_some());

    let note_center = vcx.debug_bounds("approval-note").unwrap().center();
    vcx.simulate_click(note_center, gpui::Modifiers::default());
    vcx.simulate_input("note2");
    panel.update(vcx, |panel, cx| {
        panel.apply(&approval_event("approval-4", "new row"), cx)
    });
    vcx.run_until_parked();
    vcx.simulate_input(" y");
    assert!(vcx.debug_bounds("approval-row-approval-4").is_some());
    assert!(answers(&commands).is_empty());
    vcx.simulate_keystrokes("ctrl-shift-k");
    vcx.run_until_parked();
    vcx.simulate_keystrokes("down");
    vcx.run_until_parked();
    vcx.simulate_keystrokes("1");
    let (request, attempt) = commands
        .try_iter()
        .find_map(|command| match command {
            Command::AskResponse {
                request_id,
                attempt_id,
                response,
                ..
            } => {
                assert_eq!(response.approval_note(), Some("note2 y"));
                assert_eq!(response.answers.unwrap()[0].selected, ["Deny"]);
                Some((request_id, attempt_id))
            }
            _ => None,
        })
        .expect("row shortcut submits a decision");
    assert_eq!(request, "approval-1");
    panel.update(vcx, |panel, cx| {
        panel.ask_response_settled(&request, attempt, Ok(()), cx)
    });
    vcx.run_until_parked();
    vcx.simulate_keystrokes("shift-2");
    assert_eq!(answers(&commands), vec![vec!["Allow once".to_owned()]; 4]);
}

#[gpui::test]
fn an_approval_closed_elsewhere_says_whether_it_was_answered_or_withdrawn(
    cx: &mut gpui::TestAppContext,
) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.set_test_bridge(bridge);
        workspace.push_test_panel("session-a", cx);
        workspace
    });
    let panel = workspace.read_with(vcx, |w, _| w.test_panel(0)).unwrap();
    panel.update(vcx, |panel, cx| panel.test_settled_conversation(1, cx));
    let withdrawn = "This approval was withdrawn because the turn stopped before anyone answered.";
    for (request_id, closure, expected) in [
        (
            "ask-mcp-approval-answered",
            serde_json::json!({"outcome": "answered", "by": "the terminal"}),
            "This approval was answered from the terminal.",
        ),
        (
            "ask-mcp-approval-withdrawn",
            serde_json::json!({"outcome": "withdrawn", "reason": withdrawn}),
            withdrawn,
        ),
    ] {
        let event = approval_event(request_id, "short");
        panel.update(vcx, |panel, cx| panel.apply(&event, cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("approval-group").is_some());
        let closed = serde_json::from_value(serde_json::json!({
            "ev": "ask_closed", "session_id": "session-a", "request_id": request_id,
            "closure": closure,
        }))
        .unwrap();
        panel.update(vcx, |panel, cx| panel.apply(&closed, cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("approval-group").is_none());
        panel.read_with(vcx, |panel, _| {
            assert!(panel.items.iter().any(|item| matches!(item,
                Item::SwarmWorkerNotice(text) if text == expected)));
        });
        panel.update(vcx, |panel, cx| panel.apply(&event, cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("approval-group").is_none());
    }
    assert!(
        answers(&commands).is_empty(),
        "nothing was answered from here"
    );
}
