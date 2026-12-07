use super::*;
use RoutingGateChoice as C;
use RoutingGateOption as O;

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
