use super::*;
use RoutingGateChoice as C;
use RoutingGateOption as O;
use jcode_session_types::routing::RoutingGateTarget;

fn snapshot(reason: &str, options: Vec<O>) -> GateSnapshot {
    GateSnapshot {
        reason: reason.into(),
        options,
        limit: None,
        wait: None,
    }
}

fn card() -> GateCard {
    GateCard::new(
        "g1".into(),
        snapshot(
            "claude:team reached its 5h limit",
            vec![
                O::WaitUntil {
                    resets_at: 1_900_000_000,
                },
                O::Switch {
                    account: "claude:spare".into(),
                    detail: "40% used".into(),
                    target: None,
                },
                O::Ack {
                    account: "claude:team".into(),
                },
            ],
        ),
    )
}

fn choose(card: &mut GateCard, row: usize) -> Option<C> {
    let revision = card.view().options_revision;
    card.choose_row(row, revision)
}

#[test]
fn keys_answer_like_the_terminal_and_click_answers_its_row() {
    let mut card = card();
    assert_eq!(card.view().cursor, 1);
    assert_eq!(
        card.press(GateKey::Enter),
        Some(C::Switch {
            account: "claude:spare".into()
        })
    );
    assert_eq!(card.press(GateKey::Digit(1)), Some(C::Wait));
    assert_eq!(card.press(GateKey::Esc), Some(C::Cancel));
    assert_eq!(card.press(GateKey::Down), None);
    assert_eq!(card.view().cursor, 2);
    assert_eq!(choose(&mut card, 3), Some(C::Cancel));
    assert_eq!(card.view().cursor, 3);
    assert_eq!(choose(&mut card, 4), None);
}

#[test]
fn every_offered_kind_maps_to_its_exact_wire_choice() {
    let mut card = GateCard::new(
        "g1".into(),
        snapshot(
            "limit",
            vec![
                O::CompactSwitch {
                    account: "claude:spare".into(),
                    detail: "compact".into(),
                    target: None,
                },
                O::RedeemReset {
                    account: "claude:team".into(),
                    expires_at: 1_900_000_000,
                },
                O::WaitUntil {
                    resets_at: 1_900_000_000,
                },
                O::Ack {
                    account: "claude:team".into(),
                },
            ],
        ),
    );
    assert_eq!(
        choose(&mut card, 0),
        Some(C::CompactSwitch {
            account: "claude:spare".into()
        })
    );
    assert_eq!(choose(&mut card, 1), Some(C::RedeemReset));
    assert_eq!(choose(&mut card, 2), Some(C::Wait));
    assert_eq!(choose(&mut card, 3), Some(C::Ack { minutes: 30 }));
    assert_eq!(choose(&mut card, 4), Some(C::Cancel));
    assert_eq!(choose(&mut card, 5), None);
}

#[test]
fn paid_model_target_is_visible_and_keeps_the_offered_account() {
    let mut card = GateCard::new(
        "g1".into(),
        snapshot(
            "limit",
            vec![O::Switch {
                account: "openai:work".into(),
                detail: "Metered route".into(),
                target: Some(jcode_session_types::routing::RoutingGateTarget {
                    model_choices: Vec::new(),
                    model: "gpt-example".into(),
                    provider: "OpenAI".into(),
                    paid: true,
                }),
            }],
        ),
    );
    let row = &card.view().rows[0];
    assert!(row.contains("gpt-example") && row.contains("OpenAI") && row.contains("Paid"));
    assert_eq!(
        choose(&mut card, 0),
        Some(C::Switch {
            account: "openai:work".into()
        })
    );
}

#[test]
fn typed_switch_ignores_legacy_detail_but_legacy_wire_keeps_it() {
    let detail = "subscription, 10% used · deepseek-v4-flash via OpenCode Go";
    let options: Vec<O> = serde_json::from_value(serde_json::json!([
        {"kind":"switch", "account":"opencode-go:second", "detail":detail,
         "target":{"model":"deepseek-v4-flash", "provider":"OpenCode Go", "paid":true}},
        {"kind":"compact_switch", "account":"opencode-go:second", "detail":detail,
         "target":{"model":"deepseek-v4-flash", "provider":"OpenCode Go", "paid":false}},
        {"kind":"switch", "account":"legacy:second", "detail":detail}
    ]))
    .unwrap();
    let mut card = GateCard::new("g1".into(), snapshot("limit", options));
    let rows = card.view().rows;
    assert_eq!(
        rows[0],
        "Switch to opencode-go:second · Model: deepseek-v4-flash · Provider: OpenCode Go · Paid"
    );
    assert_eq!(
        rows[1],
        "Compact, then switch to opencode-go:second · Model: deepseek-v4-flash · Provider: OpenCode Go"
    );
    assert_eq!(rows[2], format!("Switch to legacy:second · {detail}"));
    assert_eq!(
        choose(&mut card, 0),
        Some(C::Switch {
            account: "opencode-go:second".into()
        })
    );
    assert_eq!(
        choose(&mut card, 1),
        Some(C::CompactSwitch {
            account: "opencode-go:second".into()
        })
    );
}

#[test]
fn same_gate_refresh_preserves_focused_choice_and_pending_answer() {
    let mut card = card();
    card.mark_submitting(7, &C::Wait);
    let initial_revision = card.view().options_revision;
    card.refresh(snapshot(
        "updated",
        vec![
            O::Ack {
                account: "claude:team".into(),
            },
            O::WaitUntil {
                resets_at: 1_900_000_000,
            },
            O::Switch {
                account: "claude:spare".into(),
                detail: "new detail".into(),
                target: None,
            },
        ],
    ));
    assert_eq!(card.view().cursor, 2);
    assert_ne!(card.view().options_revision, initial_revision);
    assert_eq!(card.view().reason, "updated");
    assert!(card.view().submitting);
    card.settle(Ok(()));
    assert!(card.view().wait_requested);
    assert_eq!(card.choose_row(2, initial_revision), None);
    assert_eq!(card.view().error, Some("Options changed. Choose again."));
    assert_eq!(
        choose(&mut card, 2),
        Some(C::Switch {
            account: "claude:spare".into()
        })
    );
}

#[test]
fn confirming_wait_does_not_replace_an_in_flight_answer_or_its_cursor() {
    let mut card = card();
    card.mark_submitting(7, &C::Wait);
    let cursor = card.view().cursor;
    let revision = card.view().options_revision;
    let wait = RoutingGateWait {
        resets_at: 1_900_000_000,
        recheck_at: 1_899_999_990,
    };
    let mut update = snapshot("same", card.model.options.clone());
    update.wait = Some(wait);
    card.refresh(update);
    assert_eq!(card.view().confirmed_wait, Some(wait));
    assert!(card.view().submitting);
    assert_eq!(card.view().cursor, cursor);
    assert_eq!(card.view().options_revision, revision);
    card.settle(Ok(()));
    assert!(!card.view().submitting);
    assert_eq!(card.view().confirmed_wait, Some(wait));
    assert_eq!(card.press(GateKey::Esc), Some(C::Cancel));
}

#[test]
fn nothing_is_answerable_while_an_answer_is_in_flight_and_a_failure_reopens_it() {
    let mut card = card();
    card.mark_submitting(7, &C::Wait);
    assert!(card.view().submitting);
    assert_eq!(card.press(GateKey::Enter), None);
    assert_eq!(choose(&mut card, 0), None);
    card.settle(Err("No routing gate g1 is waiting for this session".into()));
    assert!(!card.view().submitting);
    assert_eq!(
        card.view().error,
        Some("No routing gate g1 is waiting for this session")
    );
    assert!(card.press(GateKey::Enter).is_some());
    card.mark_submitting(8, &C::Cancel);
    assert_eq!(card.view().error, None);
    card.settle(Ok(()));
    assert!(card.view().delivered);
    assert!(card.view().submitting);
    assert_eq!(card.press(GateKey::Esc), None);
}

fn route(account: &str, available: bool, detail: &str) -> ModelRouteInfo {
    serde_json::from_value(serde_json::json!({
        "model": "claude-opus-4-8",
        "provider": "Anthropic",
        "api_method": format!("claude-oauth@{}", account.split_once(':').unwrap().1),
        "available": available,
        "detail": detail,
        "account": account,
    }))
    .unwrap()
}

const OTTER_RESET: i64 = 1_900_000_000;

fn routing_view() -> RoutingView {
    serde_json::from_value(serde_json::json!({
        "mode": "auto",
        "paid": "off",
        "accounts": [
            {"id": "claude:claude-panda", "kind": "subscription", "on_limit": "ask"},
            {"id": "claude:claude-otter", "kind": "subscription", "on_limit": "ask",
             "windows": [
                {"window": "1w", "unit": "percent", "used": 40.0},
                {"window": "5h", "unit": "percent", "used": 99.0, "resets_at": OTTER_RESET}
             ]},
            {"id": "claude:claude-fox", "kind": "subscription", "on_limit": "ask"},
            {"id": "openai:openai-otter", "kind": "subscription", "on_limit": "ask"}
        ]
    }))
    .unwrap()
}

/// The 2026-12-23 gate: held on a 403'd account, the daemon's reason about
/// another account, one OpenAI route offered.
fn incident_card() -> GateCard {
    GateCard::new(
        "g1".into(),
        GateSnapshot {
            reason: "claude:claude-otter 5h 99% at 95%".into(),
            options: vec![O::Switch {
                account: "openai:openai-otter".into(),
                detail: "subscription".into(),
                target: Some(RoutingGateTarget {
                    model: "gpt-5.5".into(),
                    provider: "OpenAI".into(),
                    paid: false,
                    model_choices: vec![RoutingGateModelChoice {
                        route_id: 0,
                        model: "gpt-5.5".into(),
                        provider: "OpenAI".into(),
                        api_method: "openai-oauth@openai-otter".into(),
                        paid: false,
                    }],
                }),
            }],
            limit: Some(RoutingGateLimit {
                account: "claude:claude-panda".into(),
                model: "claude-opus-4-8".into(),
                provider: "claude".into(),
                window: None,
                used_percent: None,
                threshold_percent: None,
            }),
            wait: None,
        },
    )
}

fn incident_routes() -> Vec<ModelRouteInfo> {
    vec![
        route(
            "claude:claude-panda",
            false,
            "account claude-panda · HTTP 403 Forbidden (runtime-error, 4m ago)",
        ),
        route(
            "claude:claude-fox",
            false,
            "account claude-fox · m***x@example.com · saved login expired or missing credentials; run /login",
        ),
        route(
            "claude:claude-otter",
            false,
            "account claude-otter · usage limit reached (runtime-error, 8m ago)",
        ),
    ]
}

#[test]
fn accounts_the_gate_cannot_offer_are_listed_with_why_and_stay_unselectable() {
    let card = incident_card();
    let view = routing_view();
    let facts = card.facts(&incident_routes(), Some(&view));
    assert_eq!(
        facts.others,
        [
            AccountHold {
                account: "claude:claude-otter".into(),
                reason: format!("5h at 99%, resets {}", reset_clock(OTTER_RESET)),
                sign_in: false,
            },
            AccountHold {
                account: "claude:claude-fox".into(),
                reason: "sign in again".into(),
                sign_in: true,
            },
        ]
    );
    let selectable: Vec<_> = card
        .selectable_models()
        .map(|(account, _)| account)
        .collect();
    assert_eq!(selectable, ["openai:openai-otter"]);
    assert_eq!(
        card.choose_model(1, 0),
        None,
        "no route exists for a held account"
    );
    assert!(
        card.view()
            .rows
            .iter()
            .all(|row| !row.contains("claude-otter") && !row.contains("claude-fox"))
    );
}

#[test]
fn signed_out_account_offers_login_and_an_unexplained_one_says_unavailable() {
    let card = incident_card();
    let view = routing_view();
    let routes = [route(
        "claude:claude-fox",
        false,
        "account claude-fox · saved login expired or missing credentials; run /login",
    )];
    let facts = card.facts(&routes, Some(&view));
    let fox = facts
        .others
        .iter()
        .find(|hold| hold.account == "claude:claude-fox")
        .unwrap();
    assert!(fox.sign_in);
    assert_eq!(fox.reason, "sign in again");
    assert_eq!(
        account_hold("claude:claude-panda", &[], Some(&view)),
        AccountHold {
            account: "claude:claude-panda".into(),
            reason: UNAVAILABLE.into(),
            sign_in: false,
        }
    );
}

#[test]
fn gate_card_describes_only_the_held_account() {
    let card = incident_card();
    let view = routing_view();
    let facts = card.facts(&incident_routes(), Some(&view));
    assert_eq!(
        facts.rows,
        [
            ("Account", "claude:claude-panda".to_owned()),
            ("Model", "claude-opus-4-8".to_owned()),
            ("Provider", "claude".to_owned()),
        ],
        "rows without data are left out"
    );
    assert_eq!(
        facts.held.map(|hold| hold.reason),
        Some("unavailable: HTTP 403 Forbidden (runtime-error, 4m ago)".to_owned())
    );
    assert_eq!(facts.reason, None, "the reason names another account");
    assert!(
        facts
            .others
            .iter()
            .all(|hold| hold.account != "claude:claude-panda")
    );

    let unexplained = card.facts(&[], Some(&view));
    assert_eq!(unexplained.held, None);
    assert_eq!(unexplained.reason, None);
}

#[test]
fn catalog_accounts_with_only_unavailable_routes_are_held() {
    let mut routes = incident_routes();
    routes.push(route("claude:claude-wolf", true, "account claude-wolf"));
    routes.push(route(
        "claude:claude-wolf",
        false,
        "account claude-wolf · requires extra usage",
    ));
    let held = unavailable_accounts(&routes);
    let accounts: Vec<_> = held.iter().map(|hold| hold.account.as_str()).collect();
    assert_eq!(
        accounts,
        [
            "claude:claude-panda",
            "claude:claude-fox",
            "claude:claude-otter"
        ],
        "an account with one available route is not held"
    );
    assert!(held[1].sign_in);
    assert_eq!(held[1].reason, "sign in again");
    assert_eq!(
        held[2].reason,
        "unavailable: usage limit reached (runtime-error, 8m ago)"
    );
}
