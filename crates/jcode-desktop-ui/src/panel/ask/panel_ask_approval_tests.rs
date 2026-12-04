use super::*;
use crate::harness::Command;

/// An MCP approval as the harness sends it, with `text` as its long argument.
fn approval_event(request_id: &str, text: &str) -> ApiEvent {
    serde_json::from_value(serde_json::json!({
        "ev": "ask_request", "session_id": "session-a", "kind": "mcp_approval",
        "request_id": request_id, "tool_call_id": "",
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
fn an_approval_reads_as_a_permission_with_its_arguments_as_rows(cx: &mut gpui::TestAppContext) {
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
    let text = "## Summary\n\n".to_owned() + &"- review finding\n".repeat(40);
    panel.update(vcx, |panel, cx| {
        panel.test_settled_conversation(1, cx);
        panel.apply(&approval_event("ask-mcp-approval-1", &text), cx);
    });
    vcx.run_until_parked();
    let title = vcx
        .debug_bounds("approval-title")
        .expect("a permission header");
    assert!(vcx.debug_bounds("approval-argument-dryRun").is_some());
    assert!(vcx.debug_bounds("approval-argument-ref").is_some());
    let long = vcx
        .debug_bounds("approval-argument-text")
        .expect("the long value");
    assert!(title.bottom() <= long.top());
    // Not a question: no tab strip, no free-text answer, no option list.
    for absent in [
        "ask-tabs",
        "ask-tab-0",
        "ask-other-editor-0",
        "ask-option-0-0",
    ] {
        assert!(vcx.debug_bounds(absent).is_none(), "{absent}");
    }
    // The long value folds behind a control, never a char count.
    let folded = long.size.height;
    let fold = vcx
        .debug_bounds("approval-fold-text")
        .expect("expand control");
    vcx.simulate_click(fold.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    let unfolded = vcx
        .debug_bounds("approval-argument-text")
        .unwrap()
        .size
        .height;
    assert!(unfolded > folded * 2., "{folded:?} -> {unfolded:?}");
    let allow = vcx.debug_bounds("approval-allow-once").unwrap();
    vcx.simulate_click(allow.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(answers(&commands), [vec!["Allow once".to_owned()]]);
}

#[gpui::test]
fn approval_keys_land_on_allow_once_and_digits_pick_by_option(cx: &mut gpui::TestAppContext) {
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
        panel.test_settled_conversation(1, cx);
        panel.apply(&approval_event("ask-mcp-approval-2", "short"), cx);
        assert_eq!(panel.ask_card.as_ref().unwrap().cursor_option, 1);
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        let focus = panel.read(cx).focus_handle.clone();
        window.focus(&focus, cx);
    });
    // Right walks the pills; there is no own-answer row past the last one.
    vcx.simulate_keystrokes("right right right");
    panel.read_with(vcx, |panel, _| {
        assert_eq!(panel.ask_card.as_ref().unwrap().cursor_option, 3)
    });
    vcx.simulate_keystrokes("1 enter");
    vcx.run_until_parked();
    assert_eq!(answers(&commands), [vec!["Deny".to_owned()]]);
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
        assert!(vcx.debug_bounds("approval-allow-once").is_some());
        let closed = serde_json::from_value(serde_json::json!({
            "ev": "ask_closed", "session_id": "session-a", "request_id": request_id,
            "closure": closure,
        }))
        .unwrap();
        panel.update(vcx, |panel, cx| panel.apply(&closed, cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("approval-allow-once").is_none());
        panel.read_with(vcx, |panel, _| {
            assert!(panel.items.iter().any(|item| matches!(item,
                Item::SwarmWorkerNotice(text) if text == expected)));
        });
        panel.update(vcx, |panel, cx| panel.apply(&event, cx));
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("approval-allow-once").is_none());
    }
    assert!(
        answers(&commands).is_empty(),
        "nothing was answered from here"
    );
}
