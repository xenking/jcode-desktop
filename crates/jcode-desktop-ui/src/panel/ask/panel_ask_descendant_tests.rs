//! A descendant's question is a live card on the root tab: it survives the
//! root's own turn stopping and is answered on the root session.

use super::*;

#[gpui::test]
fn root_turn_stop_keeps_a_descendants_live_questions_on_the_root_tab(
    cx: &mut gpui::TestAppContext,
) {
    use crate::harness::{Command, Update};
    cx.update(crate::bind_workspace_keys);
    let (bridge, commands) = crate::harness::spawn_recording();
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.set_test_bridge(bridge);
        workspace.push_test_panel("root", cx);
        workspace.push_test_panel("leaf", cx);
        workspace
    });
    let (root, leaf) = workspace.read_with(vcx, |workspace, _| {
        (
            workspace.test_panel(0).unwrap(),
            workspace.test_panel(1).unwrap(),
        )
    });
    let requester = "root > orchestrator > worker > leaf";
    // The daemon sends every ask shown on an attached client as a live card
    // (with a revision); a descendant's ask also names who asked.
    let ask = |id: &str, kind: &str, descendant: bool| -> ApiEvent {
        let mut event = serde_json::json!({
            "ev": "ask_request", "session_id": "root",
            "request_id": format!("ask-{id}"), "tool_call_id": id,
            "kind": kind,
            "questions": [{"question": "Which?", "options": [{"label": "A"}, {"label": "B"}]}]
        });
        if descendant {
            event["revision"] = 0.into();
            event["requester_label"] = requester.into();
        }
        serde_json::from_value(event).unwrap()
    };
    let stopped = || ApiEvent::TurnStopped {
        session_id: "root".into(),
        reason: jcode_sdk::api::TurnStopReason::Interrupted,
        message: "Root turn cancelled".into(),
        provider_stop_reason: None,
    };
    workspace.update(vcx, |workspace, cx| {
        for event in [
            // The root's own legacy question ends with the root's turn.
            ask("root", "question", false),
            ask("leaf", "question", true),
            ask("approval", "premium_spawn", true),
            stopped(),
            stopped(),
        ] {
            workspace.apply(
                Update::Event {
                    session_id: "root".into(),
                    event,
                },
                cx,
            );
        }
    });
    vcx.run_until_parked();
    assert!(leaf.read_with(vcx, |panel, _| panel.ask_card.is_none()));
    assert!(
        vcx.debug_bounds("ask-requester").is_some(),
        "the descendant's card names the worker that asked"
    );
    root.update(vcx, |panel, cx| {
        for (id, kind) in [
            ("ask-leaf", AskKind::Question),
            ("ask-approval", AskKind::PremiumSpawn),
        ] {
            let card = panel
                .ask_card
                .as_ref()
                .expect("the descendant can still be answered");
            assert_eq!(card.request_id, id);
            assert_eq!(card.kind, kind);
            assert_eq!(card.requester_label.as_deref(), Some(requester));
            panel.answer_ask(AskResponse::declined(), cx);
            settle_test_ask(panel, id, Ok(()), cx);
        }
    });
    let responses: Vec<_> = commands
        .try_iter()
        .filter_map(|command| match command {
            Command::AskResponse {
                session_id,
                request_id,
                ..
            } => Some((session_id, request_id)),
            _ => None,
        })
        .collect();
    assert_eq!(
        responses,
        [
            ("root".to_owned(), "ask-leaf".to_owned()),
            ("root".to_owned(), "ask-approval".to_owned())
        ]
    );
}
