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

fn gate_with_model_choices(second_id: usize) -> ApiEvent {
    event(serde_json::json!({
        "ev": "routing_gate", "session_id": "session-a", "gate_id": "g1",
        "reason": "every account is unavailable",
        "limit": {"account": "claude:team", "model": "claude-fable-5-2", "provider": "Anthropic"},
        "options": [{"kind": "switch", "account": "openai:work", "detail": "subscription",
            "target": {"model": "gpt-6.2-astra", "provider": "OpenAI", "paid": false,
                "model_choices": [
                    {"route_id": 3, "model": "gpt-6.2-astra", "provider": "OpenAI", "api_method": "openai-oauth@work", "paid": false},
                    {"route_id": second_id, "model": "gpt-6.2-sol", "provider": "OpenAI", "api_method": "openai-oauth@work", "paid": false}
                ]}},
            {"kind": "switch", "account": "opencode-go:home", "detail": "paid",
                "target": {"model": "deepseek-v4.1-flash", "provider": "OpenCode Go", "paid": true,
                    "model_choices": [{"route_id": 10, "model": "deepseek-v4.1-flash", "provider": "OpenCode Go", "api_method": "opencode-go", "paid": true}]}},
            {"kind": "switch", "account": "opencode-go:work", "detail": "paid",
                "target": {"model": "deepseek-v4.1-flash", "provider": "OpenCode Go", "paid": true,
                    "model_choices": [{"route_id": 11, "model": "deepseek-v4.1-flash", "provider": "OpenCode Go", "api_method": "opencode-go", "paid": true}]}}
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

/// A panel whose session belongs to a paired machine. Its runtime is that
/// machine, so this desktop's routing view says nothing about it.
fn paired_panel_with_bridge(cx: &mut gpui::TestAppContext) -> Harness<'_> {
    let (bridge, commands) = crate::harness::spawn_recording();
    let session_id =
        crate::harness::remote_session_id("paired:0123456789abcdef0123456789abcdef", "session-a");
    let (panel, vcx) = cx.add_window_view(|_, cx| Panel::new(session_id, None, None, bridge, cx));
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
fn routing_gate_model_picker_stages_then_confirms_one_exact_route(cx: &mut gpui::TestAppContext) {
    cx.update(crate::bind_workspace_keys);
    cx.update(crate::input::bind_keys);
    let (panel, vcx, commands) = panel_with_bridge(cx);
    panel.update(vcx, |panel, cx| {
        panel.apply(&gate_with_model_choices(7), cx)
    });
    vcx.run_until_parked();
    let click = |vcx: &mut gpui::VisualTestContext, selector| {
        let target = vcx.debug_bounds(selector).unwrap();
        vcx.simulate_click(target.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
    };
    let choices_and_sends =
        || {
            commands.try_iter().filter_map(|command| match command {
            Bridge::RoutingGateAnswer { choice, .. } => Some(choice),
            Bridge::Send { .. } | Bridge::QueuePrompt { .. } | Bridge::SetModel { .. } => {
                panic!("the picker must not submit or enqueue a prompt or use ordinary SetModel")
            }
            _ => None,
        }).collect::<Vec<_>>()
        };

    click(vcx, "routing-gate-confirm-model");
    assert!(choices_and_sends().is_empty());
    click(vcx, "routing-gate-model");
    assert!(vcx.debug_bounds("model-picker-two-pane").is_some());
    assert!(
        vcx.debug_bounds("model-source-row-3").is_some(),
        "All, OAuth and two explicitly selectable key accounts"
    );
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("routing-gate-model-picker").is_none());
    assert!(choices_and_sends().is_empty());

    let pick_sol = |vcx: &mut gpui::VisualTestContext| {
        click(vcx, "routing-gate-model");
        vcx.simulate_input("sol");
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("routing-gate-model-picker").is_none());
        assert!(choices_and_sends().is_empty());
    };
    pick_sol(vcx);
    panel.update(vcx, |panel, cx| {
        panel.apply(&gate_with_model_choices(8), cx)
    });
    vcx.run_until_parked();
    click(vcx, "routing-gate-confirm-model");
    assert!(
        choices_and_sends().is_empty(),
        "stale selection must be dropped"
    );

    pick_sol(vcx);
    click(vcx, "routing-gate-confirm-model");
    click(vcx, "routing-gate-confirm-model");
    assert_eq!(
        choices_and_sends(),
        vec![RoutingGateChoice::SwitchModel { route_id: 8 }]
    );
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
fn the_route_badge_shows_only_for_a_warning_or_after_a_move(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, _commands) = panel_with_bridge(cx);
    assert!(
        vcx.debug_bounds("panel-model-route").is_none(),
        "no routing control before the runtime reports routing"
    );

    // Running on the one account with nothing to say: the route control
    // shows, without a badge, and no separate chip repeats the account.
    panel.update(vcx, |panel, cx| {
        panel.apply(&decision("claude:team", &[], None), cx)
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("panel-model-route").is_some());
    assert!(vcx.debug_bounds("panel-model-account-badge").is_none());
    assert!(vcx.debug_bounds("composer-serving-account").is_none());
    panel.read_with(vcx, |panel, _| {
        assert_eq!(
            panel.routing_chip.as_ref().unwrap().account,
            "claude:team",
            "the model chip still learns which account serves the session"
        );
    });

    // A warning badges the route control, named without the provider prefix.
    panel.update(vcx, |panel, cx| {
        panel.apply(&decision("claude:team", &["budget hf 90 of 100"], None), cx)
    });
    vcx.run_until_parked();
    let route = vcx
        .debug_bounds("panel-model-route")
        .expect("route control");
    let badge = vcx
        .debug_bounds("panel-model-account-badge")
        .expect("a warning badges the route");
    assert!(
        route.contains(&badge.center()) || badge.intersects(&route),
        "the badge sits on the route: {badge:?} {route:?}"
    );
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
fn after_a_move_the_route_opens_a_short_popover_and_its_badge_goes_once_seen(
    cx: &mut gpui::TestAppContext,
) {
    let (panel, vcx, commands) = panel_with_bridge(cx);
    panel.update(vcx, |panel, cx| {
        panel.apply(&decision("claude:claude-otter", &[], None), cx);
        panel.apply(&decision("claude:claude-fox", &[], None), cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("routing-panel").is_none());

    let chip = vcx
        .debug_bounds("panel-model-route")
        .expect("the route control opens routing");
    assert!(
        vcx.debug_bounds("panel-model-account-badge").is_some(),
        "a move badges the route"
    );
    vcx.simulate_click(chip.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        commands
            .try_iter()
            .all(|command| !matches!(command, Bridge::RoutingIntent { .. })),
        "the popover needs no status table"
    );
    assert!(vcx.debug_bounds("routing-panel").is_some());
    assert!(vcx.debug_bounds("routing-panel-manage").is_some());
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

    let chip = vcx
        .debug_bounds("panel-model-route")
        .expect("route control");
    vcx.simulate_click(chip.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("routing-panel").is_none(),
        "a second click closes it"
    );
    assert!(
        vcx.debug_bounds("panel-model-account-badge").is_none(),
        "a move that was looked at no longer needs the badge"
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
                        "api_method": "claude-oauth@claude-otter", "available": true,
                        "detail": ""
                    },
                    {
                        "account": "claude:claude-fox", "icon": "🦊",
                        "model": "claude-opus-4-8", "provider": "Anthropic",
                        "api_method": "claude-oauth@claude-fox", "available": true,
                        "detail": ""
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

/// A session on claude-fox with two claude logins and the account icons the
/// runtime sends when a provider has several: the model chip leads with the
/// icon, which is the routing panel's entry point.
fn routed_panel<'a>(cx: &'a mut gpui::TestAppContext, reason: &str) -> Harness<'a> {
    let (panel, vcx, commands) = panel_with_bridge(cx);
    panel.update(vcx, |panel, cx| {
        panel.set_routing_view(Some(super::popover_tests::two_account_view()), cx);
        panel.apply(
            &event(serde_json::json!({
                "ev": "runtime_info", "session_id": "session-a",
                "provider": "Anthropic", "model": "claude-opus-4-8",
                "account_label": "claude-fox", "auth_method": "oauth",
                "routes": [
                    {
                        "account": "claude:claude-otter", "icon": "🦦",
                        "model": "claude-opus-4-8", "provider": "Anthropic",
                        "api_method": "claude-oauth@claude-otter", "available": true,
                        "detail": ""
                    },
                    {
                        "account": "claude:claude-fox", "icon": "🦊",
                        "model": "claude-opus-4-8", "provider": "Anthropic",
                        "api_method": "claude-oauth@claude-fox", "available": true,
                        "detail": ""
                    }
                ],
            })),
            cx,
        );
        panel.apply(
            &event(serde_json::json!({
                "ev": "routing_decision", "session_id": "session-a",
                "account": "claude:claude-fox", "reason": reason,
                "warnings": [], "pending": null,
            })),
            cx,
        );
    });
    vcx.run_until_parked();
    (panel, vcx, commands)
}

fn intents(commands: &std::sync::mpsc::Receiver<Bridge>) -> Vec<RoutingIntentAction> {
    commands
        .try_iter()
        .filter_map(|command| match command {
            Bridge::RoutingIntent { session_id, action } if session_id == "session-a" => {
                Some(action)
            }
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn the_model_chips_account_icon_opens_the_routing_panel(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, _commands) = routed_panel(cx, "priority 1");
    let icon = vcx
        .debug_bounds("panel-model-account-icon")
        .expect("the serving account's icon");
    vcx.simulate_click(icon.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("routing-panel").is_some(),
        "the icon opens the routing panel"
    );
    assert!(
        vcx.debug_bounds("routing-panel-now").is_some(),
        "the panel names the serving account"
    );
    assert!(
        panel.read_with(vcx, |panel, _| panel.picker_search.is_none()),
        "the model picker stays closed"
    );
}

/// A paired session's own daemon can still move it and report an alert.
#[gpui::test]
fn a_paired_sessions_moved_account_keeps_a_passive_name(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, _commands) = paired_panel_with_bridge(cx);
    panel.update(vcx, |panel, cx| {
        panel.apply(
            &event(serde_json::json!({
                "ev": "runtime_info", "session_id": "session-a",
                "provider": "Anthropic", "model": "claude-opus-4-8",
                "account_label": "claude-fox", "auth_method": "oauth",
                "routes": [{
                    "account": "claude:claude-otter",
                    "model": "claude-opus-4-8", "provider": "Anthropic",
                    "api_method": "claude-oauth@claude-otter", "available": true,
                    "detail": ""
                }],
            })),
            cx,
        );
        panel.apply(
            &event(serde_json::json!({
                "ev": "routing_decision", "session_id": "session-a",
                "account": "claude:claude-otter", "reason": "5h window low",
                "warnings": ["5h window at 92%"], "pending": null,
            })),
            cx,
        );
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("panel-model-route-icon").is_some());
    let pill = vcx.debug_bounds("panel-model-route").unwrap();
    vcx.simulate_click(pill.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("routing-panel").is_some());
    panel.read_with(vcx, |panel, _| {
        assert!(
            panel
                .routing_chip
                .as_ref()
                .is_some_and(|chip| chip.account == "claude:claude-otter"),
            "the other machine's decision is still recorded"
        );
    });
}

#[gpui::test]
fn remote_routing_opens_without_a_view_or_cached_accounts(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, commands) = paired_panel_with_bridge(cx);
    panel.update(vcx, |panel, cx| {
        panel.model = Some("claude-opus-4-8".into());
        panel.set_routing_view(Some(super::popover_tests::two_account_view()), cx);
        assert!(panel.routing_view.is_none());
        cx.notify();
    });
    vcx.run_until_parked();
    let route = vcx.debug_bounds("panel-model-route").unwrap();
    vcx.simulate_click(route.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("route-pin-unavailable").is_some());
    assert!(vcx.debug_bounds("route-pin-choose").is_none());
    assert!(
        !commands
            .try_iter()
            .any(|command| matches!(command, Bridge::RoutingIntent { .. }))
    );
}

fn click_route_control(vcx: &mut gpui::VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("no {selector}"));
    vcx.simulate_click(bounds.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
}

fn exact_route() -> jcode_sdk::ModelRouteInfo {
    jcode_sdk::ModelRouteInfo {
        model: "claude-opus-4-8".into(),
        provider: "Anthropic".into(),
        account: Some("claude:work".into()),
        api_method: "claude-oauth@work".into(),
        available: true,
        detail: "work login".into(),
        speed_options: Vec::new(),
        reasoning_efforts: None,
        icon: None,
        usage: None,
    }
}

fn route_view(attachment_id: u64) -> crate::harness::RoutePinView {
    crate::harness::RoutePinView {
        attachment_id,
        effective: None,
        server: None,
        routes: Ok(vec![exact_route()]),
    }
}

fn pin(
    scope: jcode_sdk::RoutingRoutePinScope,
    expires_at: Option<u64>,
) -> jcode_sdk::RoutingRoutePin {
    let route = exact_route();
    jcode_sdk::RoutingRoutePin {
        model: route.model,
        provider: route.provider,
        api_method: route.api_method,
        account: route.account.unwrap(),
        scope,
        expires_at,
    }
}

#[gpui::test]
fn backing_out_of_the_work_route_picker_returns_to_routing(cx: &mut gpui::TestAppContext) {
    cx.update(crate::bind_workspace_keys);
    cx.update(crate::input::bind_keys);
    let (panel, vcx, commands) = paired_panel_with_bridge(cx);
    click_route_control(vcx, "panel-model-route");
    panel.update(vcx, |panel, cx| panel.set_route_pins(Ok(route_view(7)), cx));
    vcx.run_until_parked();
    click_route_control(vcx, "route-pin-choose");
    vcx.simulate_input("opus");
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("route-pin-choose").is_some(),
        "Escape from choosing a model and account should return to Routing"
    );
    assert!(!commands.try_iter().any(|command| matches!(
        command,
        Bridge::SetModel { .. } | Bridge::UpdateRoutePin { .. } | Bridge::Send { .. }
    )));
    vcx.simulate_keystrokes("tab enter");
    vcx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    vcx.run_until_parked();
    assert!(
        commands.try_iter().any(|command| matches!(
            command,
            Bridge::RoutingIntent {
                action: RoutingIntentAction::Status,
                ..
            }
        )),
        "Tab and Enter activate the Work status button after returning to Routing"
    );
}

fn check_routing_account_controls(cx: &mut gpui::TestAppContext, work: bool) {
    let (panel, vcx, commands) = if work {
        paired_panel_with_bridge(cx)
    } else {
        routed_panel(cx, "priority 1")
    };
    let id = panel.update(vcx, |panel, cx| {
        let id = panel.session_id.clone();
        panel.apply(
            &event(serde_json::json!({
                "ev": "routing_decision", "session_id": id, "account": "claude:claude-fox",
                "reason": "start", "warnings": [], "pending": null,
            })),
            cx,
        );
        panel.set_session_routing_view(Ok(super::popover_tests::two_account_view()), cx);
        panel.set_route_pins(Ok(route_view(7)), cx);
        id
    });
    vcx.run_until_parked();
    click_route_control(vcx, "panel-model-route");
    click_route_control(vcx, "routing-account-controls");
    click_route_control(vcx, "routing-panel-choice-1");
    click_route_control(vcx, "routing-panel-release");
    let sent = commands
        .try_iter()
        .filter_map(|command| match command {
            Bridge::RoutingIntent { session_id, action } => {
                assert_eq!(session_id, id);
                Some(action)
            }
            Bridge::UpdateRoutePin { .. } | Bridge::SetModel { .. } => {
                panic!("account pins don't change the model or exact route")
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        sent,
        [
            RoutingIntentAction::Pin {
                account: Some("claude:claude-otter".into())
            },
            RoutingIntentAction::Pin { account: None }
        ]
    );
}

#[gpui::test]
fn local_routing_account_controls_use_acct(cx: &mut gpui::TestAppContext) {
    check_routing_account_controls(cx, false);
}

#[gpui::test]
fn work_routing_account_controls_use_acct(cx: &mut gpui::TestAppContext) {
    check_routing_account_controls(cx, true);
}

#[gpui::test]
fn paired_routing_multiplier_edit_dispatches_to_the_paired_host(cx: &mut gpui::TestAppContext) {
    cx.update(crate::bind_workspace_keys);
    cx.update(crate::input::bind_keys);
    let (panel, vcx, commands) = paired_panel_with_bridge(cx);
    let id = panel.update(vcx, |panel, cx| {
        let id = panel.session_id.clone();
        panel.set_session_routing_view(Ok(super::popover_tests::capacity_view()), cx);
        panel.apply(
            &event(serde_json::json!({
                "ev": "routing_decision", "session_id": id,
                "account": "claude:claude-fox", "reason": "start",
                "warnings": [], "pending": null,
            })),
            cx,
        );
        panel.open_routing_panel(cx);
        cx.notify();
        id
    });
    vcx.run_until_parked();
    assert!(id.starts_with("paired://"), "paired host scope: {id}");
    let sent = |commands: &std::sync::mpsc::Receiver<Bridge>| {
        commands
            .try_iter()
            .filter_map(|command| match command {
                Bridge::SetRoutingMultiplier {
                    session_id,
                    account,
                    multiplier,
                } => Some((session_id, account, multiplier)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    let edit = vcx
        .debug_bounds("routing-account-edit-0")
        .expect("edit control");
    vcx.simulate_click(edit.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("routing-account-multiplier-input-0")
            .is_some()
    );
    vcx.simulate_input("10");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(
        sent(&commands),
        vec![(id.clone(), "claude:claude-fox".into(), Some(10.0))]
    );

    panel.update(vcx, |panel, cx| {
        panel.routing_multiplier_result(Ok(super::popover_tests::capacity_view()), cx)
    });
    vcx.run_until_parked();
    let edit = vcx
        .debug_bounds("routing-account-edit-0")
        .expect("edit control again");
    vcx.simulate_click(edit.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    let auto = vcx
        .debug_bounds("routing-account-auto-0")
        .expect("reset to automatic");
    vcx.simulate_click(auto.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(
        sent(&commands),
        vec![(id, "claude:claude-fox".into(), None)]
    );
}

#[gpui::test]
fn work_model_switch_from_routing_does_not_pin(cx: &mut gpui::TestAppContext) {
    cx.update(crate::bind_workspace_keys);
    cx.update(crate::input::bind_keys);
    let (panel, vcx, commands) = paired_panel_with_bridge(cx);
    let id = panel.update(vcx, |panel, cx| {
        let id = panel.session_id.clone();
        panel.apply(
            &event(serde_json::json!({
                "ev": "runtime_info", "session_id": id, "model": "claude-opus-4-8",
                "provider": "Anthropic", "auth_method": "oauth", "account_label": "work",
                "routes": [exact_route()],
            })),
            cx,
        );
        id
    });
    vcx.run_until_parked();
    click_route_control(vcx, "panel-model-route");
    assert!(vcx.debug_bounds("routing-panel-model").is_none());
    panel.update(vcx, |panel, cx| panel.set_route_pins(Ok(route_view(7)), cx));
    vcx.run_until_parked();
    click_route_control(vcx, "routing-panel-model");
    vcx.simulate_input("opus");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("routing-panel").is_some());
    let sent = commands.try_iter().collect::<Vec<_>>();
    assert!(sent.iter().any(|command| matches!(command,
        Bridge::SetModel { session_id, model } if session_id == &id && model == "claude-oauth@work:claude-opus-4-8"
    )));
    assert!(
        !sent
            .iter()
            .any(|command| matches!(command, Bridge::UpdateRoutePin { .. }))
    );
}

fn check_pin_controls(cx: &mut gpui::TestAppContext, work: bool) {
    cx.update(crate::bind_workspace_keys);
    cx.update(crate::input::bind_keys);
    let (panel, vcx, commands) = if work {
        paired_panel_with_bridge(cx)
    } else {
        routed_panel(cx, "priority 1")
    };
    panel.update(vcx, |panel, cx| {
        panel.apply(
            &event(serde_json::json!({
                "ev": "runtime_info", "session_id": "session-a", "model": "claude-opus-4-8",
                "provider": "Anthropic", "auth_method": "oauth", "account_label": "work",
                "routes": [exact_route()]
            })),
            cx,
        );
    });
    vcx.run_until_parked();
    let expected_id = panel.read_with(vcx, |panel, _| panel.session_id.clone());
    click_route_control(vcx, "panel-model-route");
    assert!(commands.try_iter().any(|command| matches!(command, Bridge::RefreshSessionRoutingView { session_id } if session_id == expected_id)));
    assert!(vcx.debug_bounds("route-pin-choose").is_none());
    panel.update(vcx, |panel, cx| {
        let mut diagnostics = super::popover_tests::two_account_view();
        diagnostics.mode = if work { "shadow" } else { "off" }.into();
        panel.set_session_routing_view(Ok(diagnostics), cx);
        panel.set_route_pins(Ok(route_view(7)), cx);
    });
    vcx.run_until_parked();

    let pick = |vcx: &mut gpui::VisualTestContext| {
        click_route_control(vcx, "route-pin-choose");
        vcx.simulate_input("opus");
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("route-pin-session").is_some());
        assert!(!commands.try_iter().any(|command| matches!(
            command,
            Bridge::SetModel { .. } | Bridge::UpdateRoutePin { .. } | Bridge::Send { .. }
        )));
    };
    let take = |id| {
        commands
            .try_iter()
            .find_map(|command| match command {
                Bridge::UpdateRoutePin {
                    session_id,
                    attachment_id,
                    action,
                } if session_id == expected_id && attachment_id == id => Some(action),
                Bridge::SetModel { .. } => panic!("must pin rather than switch models"),
                _ => None,
            })
            .expect("a pin command to the owning attachment")
    };

    if work {
        click_route_control(vcx, "panel-model");
        vcx.simulate_input("opus");
        vcx.run_until_parked();
        click_route_control(vcx, "model-picker-pin");
        assert!(vcx.debug_bounds("route-pin-session").is_none());
        let activity = commands.try_iter().collect::<Vec<_>>();
        assert!(activity.iter().any(|command| matches!(command, Bridge::RefreshSessionRoutingView { session_id } if session_id == &expected_id)));
        assert!(!activity.iter().any(|command| matches!(
            command,
            Bridge::SetModel { .. } | Bridge::UpdateRoutePin { .. } | Bridge::Send { .. }
        )));
        panel.update(vcx, |panel, cx| panel.set_route_pins(Ok(route_view(7)), cx));
        vcx.run_until_parked();
    } else {
        pick(vcx);
    }
    click_route_control(vcx, "route-pin-four-hours");
    assert!(matches!(
        take(7),
        RoutingIntentAction::PinRoute {
            duration_secs: Some(14_400),
            ..
        }
    ));
    panel.update(vcx, |panel, cx| {
        panel.route_pin_settled(7, Err("Test rejection".into()), cx)
    });
    vcx.run_until_parked();
    click_route_control(vcx, "route-pin-session");
    let route = exact_route();
    assert_eq!(
        take(7),
        RoutingIntentAction::PinRoute {
            model: route.model.clone(),
            provider: route.provider.clone(),
            api_method: route.api_method.clone(),
            account: route.account.clone().unwrap(),
            duration_secs: None,
        }
    );
    assert!(
        vcx.debug_bounds("route-pin-effective").is_none(),
        "no optimistic pin"
    );
    let expiry = chrono::Utc::now().timestamp() as u64 + 3_600;
    panel.update(vcx, |panel, cx| {
        let mut view = route_view(7);
        view.effective = Some(pin(jcode_sdk::RoutingRoutePinScope::Session, None));
        panel.set_route_pins(Ok(view), cx);
        panel.route_pin_settled(7, Ok(()), cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("route-pin-effective").is_some());
    assert!(
        vcx.debug_bounds("routing-panel-next").is_none(),
        "an exact pin cannot advertise fallback"
    );
    click_route_control(vcx, "route-pin-unpin-session");
    assert_eq!(take(7), RoutingIntentAction::UnpinRoute);

    panel.update(vcx, |panel, cx| panel.connection_lost("test reconnect", cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("route-pin-unpin-session").is_none());
    assert!(vcx.debug_bounds("route-pin-choose").is_none());
    panel.update(vcx, |panel, cx| {
        let mut view = route_view(8);
        let server = pin(jcode_sdk::RoutingRoutePinScope::Server, Some(expiry));
        view.effective = Some(server.clone());
        view.server = Some(server);
        panel.set_route_pins(Ok(view), cx);
    });
    vcx.run_until_parked();
    pick(vcx);
    click_route_control(vcx, "route-pin-scope");
    assert!(
        vcx.debug_bounds("route-pin-session").is_none(),
        "server-wide pins require a duration"
    );
    click_route_control(vcx, "route-pin-hour");
    assert_eq!(
        take(8),
        RoutingIntentAction::PinRouteForServer {
            model: route.model,
            provider: route.provider,
            api_method: route.api_method,
            account: route.account.unwrap(),
            duration_secs: 3_600,
        }
    );
    panel.update(vcx, |panel, cx| {
        panel.route_pin_settled(8, Err("Host authorization is required.".into()), cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("route-pin-error").is_some());
    click_route_control(vcx, "route-pin-hour");
    assert!(matches!(
        take(8),
        RoutingIntentAction::PinRouteForServer { .. }
    ));
    panel.update(vcx, |panel, cx| panel.route_pin_settled(8, Ok(()), cx));
    vcx.run_until_parked();
    click_route_control(vcx, "route-pin-unpin-server");
    assert_eq!(take(8), RoutingIntentAction::UnpinRouteForServer);
}

#[gpui::test]
fn local_exact_pin_controls_use_the_runtime(cx: &mut gpui::TestAppContext) {
    check_pin_controls(cx, false);
}

#[gpui::test]
fn work_exact_pin_controls_reload_after_reconnect(cx: &mut gpui::TestAppContext) {
    check_pin_controls(cx, true);
}

#[gpui::test]
fn typed_exact_pin_uses_the_attachment_bound_command(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, commands) = paired_panel_with_bridge(cx);
    panel.update(vcx, |panel, cx| {
        panel.set_route_pin_attachment(Some(19), cx);
        assert!(panel.handle_acct_command(
            "/acct pin-route claude:work claude-oauth@work claude-opus-4-8 90m",
            cx
        ));
    });
    let sent = commands.try_iter().collect::<Vec<_>>();
    assert!(sent.iter().any(|command| matches!(command,
        Bridge::UpdateRoutePin { attachment_id: 19, action: RoutingIntentAction::PinRoute { model, api_method, account, duration_secs: Some(5_400), .. }, .. }
        if model == "claude-opus-4-8" && api_method == "claude-oauth@work" && account == "claude:work"
    )));
    assert!(!sent.iter().any(|command| matches!(
        command,
        Bridge::RoutingIntent { .. } | Bridge::SetModel { .. }
    )));
}

/// The other machine's `/acct` answer still reaches the panel, while this
/// machine's facts and pool controls stay out of it.
#[gpui::test]
fn a_paired_sessions_acct_reply_shows_without_local_controls(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, _commands) = paired_panel_with_bridge(cx);
    panel.update(vcx, |panel, cx| {
        panel.routing_intent_reply(Ok("Pinned this session to claude:claude-fox.".into()), cx);
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("routing-panel-reply-0").is_some(),
        "the remote runtime's answer is shown"
    );
    for control in ["route-pin-choose", "routing-panel-manage"] {
        assert!(
            vcx.debug_bounds(control).is_none(),
            "{control} acts on this machine and must stay out of a paired session"
        );
    }
}

#[gpui::test]
fn manage_accounts_stays_available_for_local_sessions(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, _) = routed_panel(cx, "priority 1");
    click_route_control(vcx, "panel-model-route");
    let seen = std::rc::Rc::new(std::cell::Cell::new(0usize));
    let counter = seen.clone();
    vcx.update(|_, cx| {
        cx.on_action(move |_: &crate::ui_actions::OpenAccounts, _| {
            counter.set(counter.get() + 1);
        });
    });
    let manage = vcx
        .debug_bounds("routing-panel-manage")
        .expect("manage pill");
    vcx.simulate_click(manage.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(seen.get(), 1, "Manage accounts opens the accounts page");
    assert!(
        panel.read_with(vcx, |panel, _| panel.routing_popover.is_none()),
        "the panel closes behind it"
    );
}

/// Without the runtime's routing data the account icon stays part of the model
/// chip: an older runtime still names several logins but has no routing panel.
#[gpui::test]
fn without_routing_data_the_account_icon_stays_on_the_model_chip(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, _commands) = panel_with_bridge(cx);
    panel.update(vcx, |panel, cx| {
        panel.apply(
            &event(serde_json::json!({
                "ev": "runtime_info", "session_id": "session-a",
                "provider": "Anthropic", "model": "claude-opus-4-8",
                "account_label": "claude-fox", "auth_method": "oauth",
                "routes": [
                    {
                        "account": "claude:claude-otter", "icon": "🦦",
                        "model": "claude-opus-4-8", "provider": "Anthropic",
                        "api_method": "claude-oauth@claude-otter", "available": true,
                        "detail": ""
                    },
                    {
                        "account": "claude:claude-fox", "icon": "🦊",
                        "model": "claude-opus-4-8", "provider": "Anthropic",
                        "api_method": "claude-oauth@claude-fox", "available": true,
                        "detail": ""
                    }
                ],
            })),
            cx,
        );
        assert!(panel.routing_view.is_none() && panel.routing_chip.is_none());
    });
    vcx.run_until_parked();
    let icon = vcx
        .debug_bounds("panel-model-account-icon")
        .expect("the account icon still leads the model chip");
    vcx.simulate_click(icon.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("routing-panel").is_none(),
        "routing_v1 is absent, so no routing panel opens"
    );
    assert!(
        panel.read_with(vcx, |panel, _| panel.picker_search.is_some()),
        "the click falls through to the model picker"
    );
}

/// Escape moves focus to `routing_trigger_focus`. That handle has to be on a
/// rendered control: the icon is the trigger now, so it must track the handle
/// and open the panel again from the keyboard.
#[gpui::test]
fn escape_returns_focus_to_the_icons_trigger(cx: &mut gpui::TestAppContext) {
    cx.update(crate::bind_workspace_keys);
    let (panel, vcx, _commands) = routed_panel(cx, "priority 1");
    focus_panel(&panel, vcx);
    let icon = vcx
        .debug_bounds("panel-model-account-icon")
        .expect("the serving account's icon");
    vcx.simulate_click(icon.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("routing-panel").is_some(),
        "the icon opens the panel"
    );

    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("routing-panel").is_none(),
        "Escape closes the panel"
    );
    assert!(
        vcx.debug_bounds("panel-model-account-icon").is_some(),
        "the icon Escape returns to stays rendered"
    );
    let focused = vcx.update(|window, cx| panel.read(cx).routing_trigger_focus.is_focused(window));
    assert!(focused, "Escape leaves focus on the routing trigger handle");

    vcx.simulate_keystrokes("enter");
    vcx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("routing-panel").is_some(),
        "Enter on the focused icon reopens the panel"
    );

    // Space is the trigger's other activation key.
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("routing-panel").is_none(),
        "Escape closes it again"
    );
    vcx.simulate_keystrokes("space");
    vcx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("space").unwrap(),
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("routing-panel").is_some(),
        "Space on the focused icon reopens the panel"
    );
}

/// Fact values are one line at every panel width. A value that does not fit is
/// truncated with an ellipsis; it never wraps into a column of single
/// characters or paints over the choices below it.
#[gpui::test]
fn gate_facts_stay_on_one_line_at_wide_and_narrow_panel_widths(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, _commands) = panel_with_bridge(cx);
    // A settled conversation docks the composer, as a real session does.
    panel.update(vcx, |panel, cx| panel.test_settled_conversation(4, cx));
    vcx.run_until_parked();
    let long_account =
        "openai:openai-otter-enterprise-connectors-workspace-primary-billing-account-eu";
    let long_model =
        "deepseek-v4.1-flash-20261207-thinking-preview-128k-context-enterprise-rollout";
    let gate = event(serde_json::json!({
        "ev": "routing_gate", "session_id": "session-a", "gate_id": "g1",
        "reason": "Limit reached",
        "limit": {
            "account": long_account, "model": long_model, "provider": "OpenCode Go",
            "window": "5h", "used_percent": 92, "threshold_percent": 90
        },
        "options": [
            {"kind": "switch", "account": "opencode:work", "detail": "40% used"},
            {"kind": "wait_until", "resets_at": 1900000000_i64},
            {"kind": "ack", "account": "openai:openai-otter"}
        ]
    }));
    for width in [700., 420., 260.] {
        let window = vcx.update(|window, _| window.window_handle());
        vcx.simulate_window_resize(window, gpui::size(px(width), px(900.)));
        panel.update(vcx, |panel, cx| panel.apply(&gate, cx));
        vcx.run_until_parked();
        let card = vcx
            .debug_bounds("routing-gate-card")
            .expect("the gate card paints");
        // p_2 padding, the 120pt key column and gap_3 between key and value.
        let remaining = card.size.width - px(16.) - px(120.) - px(12.);
        let mut previous_top = None;
        for index in 0..6 {
            let selector: &'static str =
                Box::leak(format!("selectable-text-routing-gate:t:0.0:kv{index}").into_boxed_str());
            let value = vcx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{width}pt card: fact {index} value paints"));
            assert!(
                value.size.height <= px(22.),
                "{width}pt card: fact {index} value is one line, got {:?}",
                value.size
            );
            assert!(
                value.size.width >= remaining - px(2.),
                "{width}pt card: fact {index} value takes the row ({remaining:?}), got {:?}",
                value.size
            );
            assert!(
                value.right() <= card.right(),
                "{width}pt card: fact {index} value stays inside the card"
            );
            if let Some(previous) = previous_top {
                assert!(
                    value.origin.y - previous <= px(26.),
                    "{width}pt card: fact {index} starts one line after the one above, \
                     got {:?} after {previous:?}",
                    value.origin.y
                );
            }
            previous_top = Some(value.origin.y);
        }
    }
}
