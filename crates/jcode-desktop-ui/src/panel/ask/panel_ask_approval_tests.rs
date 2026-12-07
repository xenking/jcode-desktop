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

/// The bash call from the owner's report: a force-push with a lease.
const HOOK_COMMAND: &str = "cd ~/Projects/gitlab.com/spend-card/platform-core && git ls-remote origin docs/vlad-financial-core-plan && git push --force-with-lease=docs/vlad-financial-core-plan:b728ac92a80d5ede71ccf11b531f44c1331a1f82 origin mr1-rebuilt:docs/vlad-financial-core-plan 2>&1 | grep -v 'remote:' | tail -3; git ls-remote origin docs/vlad-financial-core-plan";
const HOOK_REASON: &str =
    "git-guardrails: destructive git command (git push[^;&|]*(--force|--force-with-lease))";
const HOOK_CWD: &str = "/Users/xenking/Projects/playground";
const HOOK_JUSTIFICATION: &str = "Пользователь велел вынести API-доку из MR !1 в отдельные MR; ветку MR !1 нужно переписать без 370k строк снапшотов, lease на b728ac9.";

/// A hook approval as the daemon sends it. Core offers only Deny and Allow
/// once for a guarded bash call (`jcode-app-core/src/tool/ui/hook_approval.rs`).
fn hook_event(context: &str) -> ApiEvent {
    hook_event_with("hook-1", HOOK_COMMAND, context)
}

fn hook_event_with(request_id: &str, command: &str, context: &str) -> ApiEvent {
    serde_json::from_value(serde_json::json!({
        "ev": "ask_request", "session_id": "session-a", "kind": "hook_approval",
        "request_id": request_id, "tool_call_id": "", "revision": 0,
        "body": {"type":"input","bind":"approval_note","field":{"label":"Note to the agent (optional)"}},
        "questions": [{
            "header": "Hook approval",
            "question": format!("Allow this guarded bash call once? {context}"),
            "options": [{"label": "Deny"}, {"label": "Allow once"}],
            "approval": {
                "server": "pre_tool hook", "tool": "bash",
                "arguments": {
                    "command": command,
                    "cwd": HOOK_CWD,
                    "hook reason": HOOK_REASON,
                    "agent justification": HOOK_JUSTIFICATION,
                },
                "choices": ["deny", "allow_once"]
            }
        }]
    }))
    .unwrap()
}

/// The card open on the hook approval, at `width`.
fn hook_card(
    cx: &mut gpui::TestAppContext,
    width: f32,
) -> (Entity<Panel>, &mut gpui::VisualTestContext) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.push_test_panel("session-a", cx);
        workspace
    });
    let panel = workspace
        .read_with(vcx, |workspace, _| workspace.test_panel(0))
        .unwrap();
    panel.update(vcx, |panel, cx| panel.test_settled_conversation(1, cx));
    vcx.run_until_parked();
    panel.update(vcx, |panel, cx| {
        panel.apply(&hook_event("{\"command\":\"…\"}"), cx)
    });
    vcx.run_until_parked();
    vcx.simulate_resize(gpui::size(px(width), px(800.)));
    vcx.run_until_parked();
    (panel, vcx)
}

/// What each fact painted, keyed by its argument key.
fn fact_layouts(
    panel: &Entity<Panel>,
    vcx: &mut gpui::VisualTestContext,
) -> std::collections::BTreeMap<String, (String, String, f32)> {
    panel.read_with(vcx, |panel, _| {
        panel
            .approval_group
            .as_ref()
            .expect("an approval card")
            .fact_layouts
            .borrow()
            .iter()
            .map(|(key, layout)| {
                (
                    key.clone(),
                    (
                        layout.text(),
                        layout.wrapped_text(),
                        f32::from(layout.line_height()),
                    ),
                )
            })
            .collect()
    })
}

#[gpui::test]
fn a_hook_approval_lays_the_whole_command_out_once_at_either_width(cx: &mut gpui::TestAppContext) {
    for width in [700., 420.] {
        let (panel, vcx) = hook_card(cx, width);
        let facts = fact_layouts(&panel, vcx);
        assert_eq!(
            facts.len(),
            4,
            "at {width}: each fact is laid out once: {facts:?}"
        );
        for (key, expected) in [
            ("hook reason", HOOK_REASON),
            ("command", HOOK_COMMAND),
            ("cwd", HOOK_CWD),
            ("agent justification", HOOK_JUSTIFICATION),
        ] {
            assert_eq!(
                facts[key].0, expected,
                "at {width}: {key} is laid out in full, never truncated"
            );
        }
        let (_, wrapped, line) = &facts["command"];
        assert!(
            wrapped.lines().count() > 1,
            "at {width}: the command wraps inside the card: {wrapped:?}"
        );
        let command = vcx
            .debug_bounds("approval-fact-command")
            .expect("the command is drawn");
        assert!(
            f32::from(command.size.height) > line * 1.5,
            "at {width}: the painted block is taller than one line: {command:?}"
        );
    }
}

#[gpui::test]
fn a_hook_approval_lays_its_facts_out_once_with_the_decisions_on_their_own_row(
    cx: &mut gpui::TestAppContext,
) {
    let (_panel, vcx) = hook_card(cx, 700.);
    assert!(vcx.debug_bounds("approval-group").is_some());
    assert!(
        vcx.debug_bounds("approval-row-hook-1").is_none(),
        "no truncated summary sits beside the facts"
    );
    let facts = [
        "approval-fact-hook-reason",
        "approval-fact-command",
        "approval-fact-cwd",
        "approval-fact-agent-justification",
    ]
    .map(|selector| vcx.debug_bounds(selector).expect("every fact is laid out"));
    for pair in facts.windows(2) {
        assert!(
            pair[0].bottom() <= pair[1].top(),
            "facts read in decision order: {facts:?}"
        );
    }
    let scroll = vcx
        .debug_bounds("approval-group-viewport")
        .expect("the facts scroll");
    let actions = vcx
        .debug_bounds("approval-decisions")
        .expect("one decision row");
    assert!(
        actions.top() >= scroll.bottom(),
        "the decisions sit on their own row below the facts: {actions:?} vs {scroll:?}"
    );
    let deny = vcx
        .debug_bounds("approval-decision-deny")
        .expect("Deny is offered");
    let allow = vcx
        .debug_bounds("approval-decision-allow-once")
        .expect("Allow once is offered");
    assert!(
        (f32::from(deny.center().y) - f32::from(allow.center().y)).abs() < 0.5,
        "the pills share one row: {deny:?} and {allow:?}"
    );
    assert!(deny.top() >= scroll.bottom());
    assert!(
        (f32::from(actions.right()) - f32::from(allow.right())).abs() < 0.5,
        "the pills are right aligned: {actions:?} and {allow:?}"
    );
    for invented in [
        "approval-decision-allow-for-this-session",
        "approval-decision-always-allow-this-tool",
        "approval-decision-always-allow-every-tool-on-this-server",
    ] {
        assert!(
            vcx.debug_bounds(invented).is_none(),
            "{invented} is not a grant a hook approval has"
        );
    }
    let note = vcx.debug_bounds("approval-note").expect("the note input");
    assert!(
        note.top() >= actions.bottom(),
        "the note follows the decisions: {note:?} vs {actions:?}"
    );
}

#[gpui::test]
fn a_hook_approval_keeps_the_command_readable_in_a_narrow_panel(cx: &mut gpui::TestAppContext) {
    let (_panel, vcx) = hook_card(cx, 420.);
    let facts = [
        "approval-fact-hook-reason",
        "approval-fact-command",
        "approval-fact-cwd",
        "approval-fact-agent-justification",
    ]
    .map(|selector| vcx.debug_bounds(selector).expect("every fact is laid out"));
    let card = vcx
        .debug_bounds("approval-group")
        .expect("the approval card");
    assert!(
        facts.iter().all(|fact| fact.right() <= card.right()),
        "no fact runs past the card: {facts:?} vs {card:?}"
    );
    assert!(
        f32::from(facts[1].size.height) > 30.,
        "the command takes more than one line instead of being cut: {facts:?}"
    );
    let actions = vcx
        .debug_bounds("approval-decisions")
        .expect("one decision row");
    assert!(
        actions.top()
            >= vcx
                .debug_bounds("approval-group-viewport")
                .unwrap()
                .bottom()
    );
    assert!(vcx.debug_bounds("approval-decision-deny").is_some());
    assert!(vcx.debug_bounds("approval-decision-allow-once").is_some());
    let note = vcx.debug_bounds("approval-note").expect("the note input");
    assert!(note.top() >= actions.bottom());
}

/// A command taller than the 132pt viewport even at 700pt, so its scroll
/// offset has somewhere to move.
const LONG_HOOK_COMMAND: &str = concat!(
    "git push --force-with-lease=docs/plan:b728ac92a80d5ede71ccf11b531f44c1331a1f82 origin mr1:docs/plan\n",
    "git push --force-with-lease=docs/plan:b728ac92a80d5ede71ccf11b531f44c1331a1f82 origin mr2:docs/plan\n",
    "git push --force-with-lease=docs/plan:b728ac92a80d5ede71ccf11b531f44c1331a1f82 origin mr3:docs/plan\n",
    "git push --force-with-lease=docs/plan:b728ac92a80d5ede71ccf11b531f44c1331a1f82 origin mr4:docs/plan\n",
    "git push --force-with-lease=docs/plan:b728ac92a80d5ede71ccf11b531f44c1331a1f82 origin mr5:docs/plan\n",
    "git push --force-with-lease=docs/plan:b728ac92a80d5ede71ccf11b531f44c1331a1f82 origin mr6:docs/plan",
);

/// Two hook approvals open together, both expanded, at `width`.
fn hooks_card(
    cx: &mut gpui::TestAppContext,
    width: f32,
) -> (Entity<Panel>, &mut gpui::VisualTestContext) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.push_test_panel("session-a", cx);
        workspace
    });
    let panel = workspace
        .read_with(vcx, |workspace, _| workspace.test_panel(0))
        .unwrap();
    panel.update(vcx, |panel, cx| panel.test_settled_conversation(1, cx));
    vcx.run_until_parked();
    panel.update(vcx, |panel, cx| {
        panel.apply(
            &hook_event_with("hook-1", LONG_HOOK_COMMAND, "{\"a\":1}"),
            cx,
        );
        panel.apply(&hook_event_with("hook-2", HOOK_COMMAND, "{\"b\":2}"), cx);
    });
    panel.update(vcx, |panel, cx| {
        let group = panel.approval_group.as_mut().expect("an approval card");
        group.expand("hook-1");
        group.expand("hook-2");
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.simulate_resize(gpui::size(px(width), px(800.)));
    vcx.run_until_parked();
    (panel, vcx)
}

#[gpui::test]
fn a_hook_approval_lets_the_owner_copy_every_fact(cx: &mut gpui::TestAppContext) {
    let (_panel, vcx) = hook_card(cx, 700.);
    for selector in [
        "selectable-text-approval-fact-hook-1-hook reason",
        "selectable-text-approval-fact-hook-1-command",
        "selectable-text-approval-fact-hook-1-cwd",
        "selectable-text-approval-fact-hook-1-agent justification",
    ] {
        assert!(
            vcx.debug_bounds(selector).is_some(),
            "{selector} is drawn through the selection controller"
        );
    }
    let command = vcx
        .debug_bounds("selectable-text-approval-fact-hook-1-command")
        .expect("the guarded command is selectable");
    let position = gpui::point(command.left() + px(6.), command.top() + px(8.));
    vcx.simulate_event(gpui::MouseDownEvent {
        button: gpui::MouseButton::Left,
        position,
        modifiers: gpui::Modifiers::default(),
        click_count: 2,
        first_mouse: false,
    });
    vcx.simulate_event(gpui::MouseUpEvent {
        button: gpui::MouseButton::Left,
        position,
        modifiers: gpui::Modifiers::default(),
        click_count: 2,
    });
    vcx.run_until_parked();
    let copied = vcx
        .update(|_, cx| cx.read_from_clipboard())
        .and_then(|item| item.text())
        .expect("double-clicking the command copies the word under the pointer");
    assert!(
        HOOK_COMMAND.contains(&copied),
        "the clipboard holds text from the guarded command, not a summary: {copied:?}"
    );
}

#[gpui::test]
fn each_expanded_hook_command_scrolls_independently(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = hooks_card(cx, 700.);
    let first_viewport = vcx
        .debug_bounds("approval-command-hook-1")
        .expect("the first command viewport");
    assert!(
        vcx.debug_bounds("approval-command-hook-2").is_some(),
        "the second command has its own viewport"
    );
    let (first, second) = panel.read_with(vcx, |panel, _| {
        let group = panel.approval_group.as_ref().expect("an approval card");
        (
            group.command_scroll("hook-1"),
            group.command_scroll("hook-2"),
        )
    });
    vcx.simulate_event(gpui::ScrollWheelEvent {
        position: first_viewport.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-80.))),
        modifiers: Default::default(),
        touch_phase: gpui::TouchPhase::Moved,
    });
    vcx.run_until_parked();
    assert!(
        first.offset().y < px(0.),
        "the long command scrolled: {:?}",
        first.offset()
    );
    assert_eq!(
        second.offset().y,
        px(0.),
        "another approval's command keeps its own offset"
    );
    // Moving one handle must not move the other: a shared handle would shift
    // both viewports together and make a short command hide a long one.
    first.set_offset(gpui::point(px(0.), px(-40.)));
    assert!(first.offset().y < px(0.), "the first command moved");
    assert_eq!(
        second.offset().y,
        px(0.),
        "moving one handle leaves the other command at its own offset"
    );
}
