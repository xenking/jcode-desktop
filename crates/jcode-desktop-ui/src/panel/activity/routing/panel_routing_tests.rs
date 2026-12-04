use super::*;
use crate::harness::Command as Bridge;
use jcode_sdk::ApiEvent;

fn event(json: serde_json::Value) -> ApiEvent {
    serde_json::from_value(json).expect("routing event parses")
}

fn gate_event(gate_id: &str) -> ApiEvent {
    event(serde_json::json!({
        "ev": "routing_gate", "session_id": "session-a", "gate_id": gate_id,
        "reason": "claude:team reached its 5h limit",
        "options": [
            {"kind": "switch", "account": "claude:spare", "detail": "40% used"},
            {"kind": "wait_until", "resets_at": 1_900_000_000},
            {"kind": "ack", "account": "claude:team"},
        ],
    }))
}

fn decision(account: &str, warnings: &[&str], pending: Option<&str>) -> ApiEvent {
    event(serde_json::json!({
        "ev": "routing_decision", "session_id": "session-a", "account": account,
        "reason": "priority 1", "warnings": warnings, "pending": pending,
    }))
}

type Harness<'a> = (
    gpui::Entity<Panel>,
    &'a mut gpui::VisualTestContext,
    std::sync::mpsc::Receiver<Bridge>,
);

fn panel_with_bridge(cx: &mut gpui::TestAppContext) -> Harness<'_> {
    let (bridge, commands) = crate::harness::spawn_recording();
    let (panel, vcx) =
        cx.add_window_view(|_, cx| Panel::new("session-a".into(), None, None, bridge, cx));
    vcx.run_until_parked();
    (panel, vcx, commands)
}

fn focus_panel(panel: &gpui::Entity<Panel>, vcx: &mut gpui::VisualTestContext) {
    vcx.update(|window, cx| {
        let focus = panel.read(cx).focus_handle.clone();
        window.focus(&focus, cx);
    });
    vcx.run_until_parked();
}

fn answers(commands: &std::sync::mpsc::Receiver<Bridge>) -> Vec<RoutingGateChoice> {
    commands
        .try_iter()
        .filter_map(|command| match command {
            Bridge::RoutingGateAnswer {
                session_id,
                gate_id,
                choice,
            } if session_id == "session-a" && gate_id == "g1" => Some(choice),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn a_gate_replaces_the_text_slot_and_a_digit_answers_it(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, commands) = panel_with_bridge(cx);
    assert!(vcx.debug_bounds("composer-text-slot").is_some());
    assert!(vcx.debug_bounds("routing-gate-card").is_none());

    panel.update(vcx, |panel, cx| panel.apply(&gate_event("g1"), cx));
    vcx.run_until_parked();
    focus_panel(&panel, vcx);

    assert!(
        vcx.debug_bounds("routing-gate-card").is_some(),
        "the card paints"
    );
    assert!(
        vcx.debug_bounds("composer-text-slot").is_none()
            && vcx.debug_bounds("composer-tabs").is_some(),
        "the gate replaces only the text slot and leaves the composer bar"
    );
    for row in [
        "routing-gate-row-0",
        "routing-gate-row-1",
        "routing-gate-row-2",
        "routing-gate-row-3",
    ] {
        assert!(
            vcx.debug_bounds(row).is_some(),
            "{row} paints: three options and Cancel"
        );
    }
    assert!(vcx.debug_bounds("routing-gate-row-4").is_none());

    vcx.simulate_keystrokes("3");
    vcx.run_until_parked();
    assert_eq!(
        answers(&commands),
        vec![RoutingGateChoice::Ack { minutes: 30 }],
        "the digit answers its row without moving the focus first"
    );
    panel.read_with(vcx, |panel, _| {
        assert!(panel.routing_gate.as_ref().unwrap().view().submitting);
    });
}

#[gpui::test]
fn enter_answers_the_focused_switch_and_escape_cancels(cx: &mut gpui::TestAppContext) {
    cx.update(crate::bind_workspace_keys);
    let (panel, vcx, commands) = panel_with_bridge(cx);
    panel.update(vcx, |panel, cx| panel.apply(&gate_event("g1"), cx));
    vcx.run_until_parked();
    focus_panel(&panel, vcx);
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(
        answers(&commands),
        vec![RoutingGateChoice::Switch {
            account: "claude:spare".into()
        }]
    );

    // A refused answer reopens the card with the reason, and Escape cancels.
    panel.update(vcx, |panel, cx| {
        panel.routing_gate_answer_settled("g1", Err("No routing gate g1 is waiting".into()), cx)
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("routing-gate-error").is_some(),
        "the reason is shown"
    );
    vcx.simulate_keystrokes("down down escape");
    vcx.run_until_parked();
    assert_eq!(answers(&commands), vec![RoutingGateChoice::Cancel]);
}

#[gpui::test]
fn a_click_answers_its_row_and_a_second_click_waits_for_the_daemon(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, commands) = panel_with_bridge(cx);
    panel.update(vcx, |panel, cx| panel.apply(&gate_event("g1"), cx));
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("applet-action").is_some(),
        "routing choices use the native declarative applet controls"
    );

    let wait = vcx.debug_bounds("routing-gate-row-1").unwrap();
    vcx.simulate_click(wait.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(answers(&commands), vec![RoutingGateChoice::Wait]);

    let cancel = vcx.debug_bounds("routing-gate-row-3").unwrap();
    vcx.simulate_click(cancel.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        answers(&commands).is_empty(),
        "no second answer while one is in flight"
    );

    panel.update(vcx, |panel, cx| {
        panel.routing_gate_answer_settled("other", Ok(()), cx);
        panel.routing_gate_answer_settled("g1", Err("delivery failed".into()), cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("routing-gate-error").is_some());
    let cancel = vcx.debug_bounds("routing-gate-row-3").unwrap();
    vcx.simulate_click(cancel.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(answers(&commands), vec![RoutingGateChoice::Cancel]);
    panel.update(vcx, |panel, cx| {
        panel.routing_gate_answer_settled("g1", Ok(()), cx)
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("routing-gate-card").is_some(),
        "delivery is not closure"
    );
    panel.update(vcx, |panel, cx| {
        panel.apply(&event(serde_json::json!({"ev":"routing_gate_closed", "session_id":"session-a", "gate_id":"g1"})), cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("routing-gate-card").is_none());
}

#[gpui::test]
fn a_delivered_wait_keeps_the_gate_cancellable_until_the_daemon_closes_it(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(crate::bind_workspace_keys);
    let (panel, vcx, commands) = panel_with_bridge(cx);
    panel.update(vcx, |panel, cx| panel.apply(&gate_event("g1"), cx));
    vcx.run_until_parked();
    let wait = vcx.debug_bounds("routing-gate-row-1").unwrap();
    vcx.simulate_click(wait.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(answers(&commands), vec![RoutingGateChoice::Wait]);
    panel.update(vcx, |panel, cx| {
        panel.routing_gate_answer_settled("g1", Ok(()), cx)
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("routing-gate-card").is_some(),
        "delivery is not gate closure"
    );
    panel.read_with(vcx, |panel, _| assert_eq!(panel.line(), "Wait requested"));
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert_eq!(answers(&commands), vec![RoutingGateChoice::Cancel]);
}

#[gpui::test]
fn same_gate_snapshot_updates_options_without_losing_the_focused_choice(
    cx: &mut gpui::TestAppContext,
) {
    let (panel, vcx, commands) = panel_with_bridge(cx);
    panel.update(vcx, |panel, cx| panel.apply(&gate_event("g1"), cx));
    vcx.run_until_parked();
    let updated = event(serde_json::json!({
        "ev": "routing_gate", "session_id": "session-a", "gate_id": "g1",
        "reason": "Refreshed quota",
        "options": [
            {"kind": "wait_until", "resets_at": 1900000000_i64},
            {"kind": "ack", "account": "claude:team"},
            {"kind": "switch", "account": "claude:spare", "detail": "updated route"}
        ]
    }));
    panel.update(vcx, |panel, cx| panel.apply(&updated, cx));
    vcx.run_until_parked();
    panel.read_with(vcx, |panel, _| {
        let gate = panel.routing_gate.as_ref().unwrap().view();
        assert_eq!(gate.reason, "Refreshed quota");
        assert_eq!(gate.cursor, 2);
    });
    let route = vcx.debug_bounds("routing-gate-row-2").unwrap();
    vcx.simulate_click(route.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(
        answers(&commands),
        vec![RoutingGateChoice::Switch {
            account: "claude:spare".into()
        }]
    );
}

#[gpui::test]
fn daemon_wait_confirmation_updates_the_existing_gate_before_rpc_ack(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(crate::bind_workspace_keys);
    let (panel, vcx, commands) = panel_with_bridge(cx);
    panel.update(vcx, |panel, cx| {
        let mut initial = serde_json::to_value(gate_event("g1")).unwrap();
        initial["limit"] = serde_json::json!({"account":"claude:team", "model":"claude-opus", "provider":"Anthropic", "window":"5h", "used_percent":92, "threshold_percent":90});
        panel.apply(&event(initial), cx);
        panel.status = "thinking".into();
        panel.streaming_reasoning = "old reasoning".into();
    });
    vcx.run_until_parked();
    let wait = vcx.debug_bounds("routing-gate-row-1").unwrap();
    vcx.simulate_click(wait.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(answers(&commands), vec![RoutingGateChoice::Wait]);
    let confirmation = event(serde_json::json!({
        "ev": "routing_gate", "session_id": "session-a", "gate_id": "g1",
        "reason": "claude:team reached its 5h limit",
        "options": [
            {"kind": "switch", "account": "claude:spare", "detail": "40% used"},
            {"kind": "wait_until", "resets_at": 1900000000_i64},
            {"kind": "ack", "account": "claude:team"}
        ],
        "limit": {"account":"claude:team", "model":"claude-opus", "provider":"Anthropic", "window":"5h", "used_percent":92, "threshold_percent":90},
        "wait": {"resets_at": 1900000000_i64, "recheck_at": 1899999990_i64}
    }));
    panel.update(vcx, |panel, cx| panel.apply(&confirmation, cx));
    vcx.run_until_parked();
    panel.read_with(vcx, |panel, _| {
        assert_eq!(panel.line(), "Waiting for quota reset");
        let wait = panel
            .routing_gate
            .as_ref()
            .unwrap()
            .view()
            .confirmed_wait
            .unwrap();
        assert_eq!((wait.resets_at, wait.recheck_at), (1900000000, 1899999990));
        assert_eq!(panel.orb_activity(), crate::panel::activity::Activity::Idle);
        assert_eq!(
            panel.ring().unwrap().mode,
            crate::panel::tab_outline::TabMode::Waiting
        );
    });
    panel.update(vcx, |panel, cx| {
        panel.routing_gate_answer_settled("g1", Ok(()), cx)
    });
    vcx.run_until_parked();
    panel.read_with(vcx, |panel, _| {
        assert_eq!(panel.line(), "Waiting for quota reset");
        let wait = panel
            .routing_gate
            .as_ref()
            .unwrap()
            .view()
            .confirmed_wait
            .unwrap();
        assert_eq!((wait.resets_at, wait.recheck_at), (1900000000, 1899999990));
        assert_eq!(panel.orb_activity(), crate::panel::activity::Activity::Idle);
        assert_eq!(
            panel.ring().unwrap().mode,
            crate::panel::tab_outline::TabMode::Waiting
        );
    });
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert_eq!(answers(&commands), vec![RoutingGateChoice::Cancel]);
}

#[gpui::test]
fn a_long_model_route_wraps_instead_of_hiding_the_choice(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, commands) = panel_with_bridge(cx);
    let window = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(window, gpui::size(px(360.), px(900.)));
    let gate = event(serde_json::json!({
        "ev": "routing_gate", "session_id": "session-a", "gate_id": "g1",
        "reason": "Limit reached",
        "options": [{"kind": "switch", "account": "opencode:work",
            "detail": "40% used · deepseek-v4.1-flash via OpenCode Go"}]
    }));
    panel.update(vcx, |panel, cx| panel.apply(&gate, cx));
    vcx.run_until_parked();
    let route = vcx.debug_bounds("routing-gate-row-0").unwrap();
    let cancel = vcx.debug_bounds("routing-gate-row-1").unwrap();
    assert!(
        route.size.height > cancel.size.height,
        "the full route wraps"
    );
    vcx.simulate_click(route.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(
        answers(&commands),
        vec![RoutingGateChoice::Switch {
            account: "opencode:work".into()
        }]
    );
}

#[gpui::test]
fn clicking_a_gate_restores_keyboard_focus_after_a_failed_answer(cx: &mut gpui::TestAppContext) {
    cx.update(crate::bind_workspace_keys);
    let (panel, vcx, commands) = panel_with_bridge(cx);
    panel.update(vcx, |panel, cx| panel.apply(&gate_event("g1"), cx));
    vcx.run_until_parked();
    vcx.update(|window, cx| window.blur(cx));
    let wait = vcx.debug_bounds("routing-gate-row-1").unwrap();
    vcx.simulate_click(wait.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(answers(&commands), vec![RoutingGateChoice::Wait]);
    panel.update(vcx, |panel, cx| {
        panel.routing_gate_answer_settled("g1", Err("delivery failed".into()), cx);
    });
    vcx.run_until_parked();
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert_eq!(answers(&commands), vec![RoutingGateChoice::Cancel]);
}

#[gpui::test]
fn the_card_closes_when_the_daemon_closes_the_gate_and_not_for_another(
    cx: &mut gpui::TestAppContext,
) {
    let (panel, vcx, _commands) = panel_with_bridge(cx);
    panel.update(vcx, |panel, cx| panel.apply(&gate_event("g1"), cx));
    vcx.run_until_parked();
    panel.update(vcx, |panel, cx| {
        panel.apply(
            &event(serde_json::json!({"ev":"routing_gate_closed","session_id":"session-a","gate_id":"other"})),
            cx,
        )
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("routing-gate-card").is_some(),
        "another gate's close is not ours"
    );

    panel.update(vcx, |panel, cx| {
        panel.apply(
            &event(serde_json::json!({"ev":"routing_gate_closed","session_id":"session-a","gate_id":"g1"})),
            cx,
        )
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("routing-gate-card").is_none());
    assert!(
        vcx.debug_bounds("composer-text-slot").is_some(),
        "the composer returns"
    );
}

#[gpui::test]
fn a_finished_turn_cannot_leave_a_gate_open(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, _commands) = panel_with_bridge(cx);
    panel.update(vcx, |panel, cx| panel.apply(&gate_event("g1"), cx));
    vcx.run_until_parked();
    panel.update(vcx, |panel, cx| {
        panel.apply(
            &event(serde_json::json!({"ev":"turn_done","session_id":"session-a"})),
            cx,
        )
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("routing-gate-card").is_none());
}

#[gpui::test]
fn the_chip_shows_only_for_a_warning_or_after_a_move(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, _commands) = panel_with_bridge(cx);
    assert!(
        vcx.debug_bounds("composer-routing-chip").is_none(),
        "no chip before a decision"
    );

    // Running on the one account with nothing to say: no chip.
    panel.update(vcx, |panel, cx| {
        panel.apply(&decision("claude:team", &[], None), cx)
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-routing-chip").is_none());
    panel.read_with(vcx, |panel, _| {
        assert_eq!(
            panel.routing_chip.as_ref().unwrap().account,
            "claude:team",
            "the model chip still learns which account serves the session"
        );
    });

    // A warning brings it up, named without the provider prefix.
    panel.update(vcx, |panel, cx| {
        panel.apply(&decision("claude:team", &["budget hf 90 of 100"], None), cx)
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-routing-warning").is_some());
    panel.read_with(vcx, |panel, _| {
        let chip = panel.routing_chip.as_ref().unwrap();
        assert_eq!(chip.account_text(), "team");
        assert_eq!(chip.warning_marker().as_deref(), Some("⚠"));
        assert!(
            !panel
                .items
                .iter()
                .any(|item| matches!(item, Item::SwarmWorkerNotice(_))),
            "a warning is not an account change"
        );
    });
}

#[gpui::test]
fn moving_to_another_account_is_announced_once(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, _commands) = panel_with_bridge(cx);
    let announcements = |panel: &Panel| {
        panel
            .items
            .iter()
            .filter(|item| matches!(item, Item::SwarmWorkerNotice(text) if text.starts_with("Account: ")))
            .count()
    };
    panel.update(vcx, |panel, cx| {
        panel.apply(&decision("claude:team", &[], None), cx)
    });
    panel.read_with(vcx, |panel, _| {
        assert_eq!(announcements(panel), 0, "the first decision is not a move")
    });
    panel.update(vcx, |panel, cx| {
        panel.apply(&decision("claude:spare", &[], None), cx);
        panel.apply(&decision("claude:spare", &[], None), cx);
    });
    panel.read_with(vcx, |panel, _| {
        assert_eq!(announcements(panel), 1);
        assert_eq!(panel.routing_chip.as_ref().unwrap().account, "claude:spare");
        let Some(Item::SwarmWorkerNotice(notice)) = panel.items.last() else {
            panic!("the move is one notice row");
        };
        assert_eq!(
            notice, "Account: team → spare (priority 1)",
            "accounts are named, not spelled as provider ids, and carry no icon among a lone provider account"
        );
    });
}

#[gpui::test]
fn acct_sends_the_parsed_intent_and_a_bad_command_explains_itself(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, commands) = panel_with_bridge(cx);
    panel.update(vcx, |panel, cx| {
        assert!(panel.handle_acct_command("/acct hold claude:team 2h", cx));
        assert!(panel.handle_acct_command("/acct nonsense", cx));
        assert!(
            !panel.handle_acct_command("/account", cx),
            "other commands are not ours"
        );
    });
    let sent: Vec<_> = commands
        .try_iter()
        .filter_map(|command| match command {
            Bridge::RoutingIntent { session_id, action } => Some((session_id, action)),
            _ => None,
        })
        .collect();
    assert_eq!(
        sent,
        vec![(
            "session-a".to_string(),
            jcode_session_types::routing::RoutingIntentAction::Hold {
                account: Some("claude:team".into()),
                minutes: Some(120),
            }
        )]
    );
    panel.read_with(vcx, |panel, _| {
        let popover = panel
            .routing_popover
            .as_ref()
            .expect("the usage error shows in the popover");
        assert!(
            popover
                .rows(None)
                .iter()
                .any(|row| row.text.contains("Usage: /acct"))
        );
        assert!(
            panel.items.is_empty(),
            "no transcript item for an /acct answer"
        );
    });

    panel.update(vcx, |panel, cx| {
        panel.routing_intent_reply(Ok("Routing auto · holding claude:team".into()), cx)
    });
    panel.read_with(vcx, |panel, _| {
        let rows = panel.routing_popover.as_ref().unwrap().rows(None);
        assert!(
            rows.iter()
                .any(|row| row.text.contains("holding claude:team"))
        );
        assert!(panel.items.is_empty());
    });
}

#[gpui::test]
fn after_a_move_the_chip_opens_a_short_popover_and_goes_once_it_was_seen(
    cx: &mut gpui::TestAppContext,
) {
    let (panel, vcx, commands) = panel_with_bridge(cx);
    panel.update(vcx, |panel, cx| {
        panel.apply(&decision("claude:claude-otter", &[], None), cx);
        panel.apply(&decision("claude:claude-fox", &[], None), cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("routing-popover").is_none());

    let chip = vcx
        .debug_bounds("composer-routing-chip")
        .expect("a move shows the chip");
    vcx.simulate_click(chip.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        commands
            .try_iter()
            .all(|command| !matches!(command, Bridge::RoutingIntent { .. })),
        "the popover needs no status table"
    );
    assert!(vcx.debug_bounds("routing-popover").is_some());
    assert!(vcx.debug_bounds("routing-popover-manage").is_some());
    panel.read_with(vcx, |panel, _| {
        let rows = panel
            .routing_popover
            .as_ref()
            .unwrap()
            .rows(panel.routing_chip.as_ref());
        assert!(
            rows.len() + 1 <= 3,
            "{rows:?}: two facts and the action at most"
        );
        assert_eq!(rows[0].text, "Running on claude-fox");
        assert_eq!(rows[1].text, "Moved from claude-otter: priority 1");
        assert_eq!(
            panel.items.len(),
            1,
            "only the one-line account change, no table"
        );
    });

    let chip = vcx.debug_bounds("composer-routing-chip").expect("chip");
    vcx.simulate_click(chip.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("routing-popover").is_none(),
        "a second click closes it"
    );
    assert!(
        vcx.debug_bounds("composer-routing-chip").is_none(),
        "a move that was looked at no longer needs the chip"
    );
}

#[gpui::test]
fn acct_is_a_registered_command(_cx: &mut gpui::TestAppContext) {
    assert!(
        crate::commands::registered_command("/acct").is_some(),
        "the composer offers /acct"
    );
}

#[gpui::test]
fn an_opening_gate_takes_the_keyboard_so_keys_answer_without_a_click(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(crate::bind_workspace_keys);
    let (panel, vcx, commands) = panel_with_bridge(cx);
    vcx.update(|window, cx| window.blur(cx));
    panel.update(vcx, |panel, cx| panel.apply(&gate_event("g1"), cx));
    vcx.run_until_parked();
    vcx.run_until_parked();
    assert!(
        panel.read_with(vcx, |panel, _| panel.routing_gate.is_some()),
        "the gate is open"
    );
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(
        answers(&commands),
        vec![RoutingGateChoice::Switch {
            account: "claude:spare".into()
        }],
        "Enter answers the focused switch with no prior click"
    );
}

/// A local session already leads the model chip with the serving account's
/// icon. An idle pill that only repeats the account's name adds nothing; the
/// icon opens the routing panel instead.
#[gpui::test]
fn a_local_session_has_no_idle_serving_account_pill(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, _commands) = panel_with_bridge(cx);
    panel.update(vcx, |panel, cx| {
        panel.apply(
            &event(serde_json::json!({
                "ev": "runtime_info", "session_id": "session-a",
                "provider": "Anthropic", "model": "claude-opus-4-8",
                "account_label": "claude-otter", "auth_method": "oauth",
                "routes": [
                    {
                        "account": "claude:claude-otter", "icon": "🦦",
                        "model": "claude-opus-4-8", "provider": "Anthropic",
                        "api_method": "claude-oauth@claude-otter", "available": true
                    },
                    {
                        "account": "claude:claude-fox", "icon": "🦊",
                        "model": "claude-opus-4-8", "provider": "Anthropic",
                        "api_method": "claude-oauth@claude-fox", "available": true
                    }
                ],
            })),
            cx,
        );
        assert!(panel.routing_chip.is_none(), "nothing to report");
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("panel-model-account-icon").is_some(),
        "the serving account's icon leads the model chip"
    );
    assert!(
        vcx.debug_bounds("composer-serving-account").is_none(),
        "no idle pill repeating the icon"
    );
}
