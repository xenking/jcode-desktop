//! Tests for the compaction divider.
//!
//! Three contracts matter:
//! 1. the row survives a reload, because it is stored history, not a notice;
//! 2. a collapsed divider is one rule line and a click reveals the summary;
//! 3. the running divider is replaced by the completed one, never stacked.

use super::super::{ApiEvent, Item, Panel};
use super::{CompactionRow, CompactionState};

const DIVIDER_BODY: &str = "compacted · snapcompact · 180k→26k · 12s\n\n\
trigger: reactive\n\
messages summarized: 84\n\
The user asked for a compaction divider.";

#[test]
fn answered_decisions_hide_request_ids_without_merging_their_wakes() {
    use jcode_session_types::{WakeKind, WakeKinds};

    let role = WakeKinds::from(WakeKind::DecisionAnswered).display_role();
    let first = "[Open decision card ask_one answered]\nWhich route? -> North";
    let second = "[Open decision card ask_two answered]\nWhich route? -> North";
    let a = super::WakeRow::new(&role, first, Some(1)).unwrap();
    let b = super::WakeRow::new(&role, second, Some(1)).unwrap();
    assert_eq!(a.label(), "◇ decision answered");
    assert_eq!(a.label(), b.label());
    assert_eq!(a.divider.detail(), Some(first));
    assert_eq!(b.divider.detail(), Some(second));
    assert!(a.same_event(&super::WakeRow::new(&role, first, Some(1)).unwrap()));
    assert!(!a.same_event(&b));
}

#[gpui::test]
fn wake_rows_replay_from_typed_roles_and_expand_the_actual_input(cx: &mut gpui::TestAppContext) {
    use jcode_session_types::{WakeKind, WakeKinds};
    const STORED_AT: i64 = 1_794_720_074_000;
    let kinds = [
        WakeKind::AwaitPending,
        WakeKind::TodoReminder,
        WakeKind::BackgroundElapsed,
        WakeKind::BackgroundStalled,
        WakeKind::AwaitResolved,
        WakeKind::BackgroundFinished,
        WakeKind::Scheduled,
        WakeKind::WorkerReported,
        WakeKind::DecisionAnswered,
        WakeKind::WorkerStalled,
        WakeKind::TodoContinuation,
    ];
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        Panel::new(
            "wake-replay".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        )
    });
    panel.update(vcx, |panel, cx| {
        let body = "A payload with no identifying prefix.\n\nThe full model input.";
        let messages = kinds
            .into_iter()
            .map(|kind| jcode_sdk::HistoryMessage {
                id: None,
                author: None,
                role: WakeKinds::from(kind).display_role(),
                content: body.into(),
                timestamp_ms: Some(STORED_AT),
                attachments: Vec::new(),
                response_stats: None,
                tool: None,
                ask: None,
                memory: None,
            })
            .collect();
        panel.load_history(messages, vec![], cx);
        let actual = panel
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Wake(row) => {
                    assert!(row.time.is_some());
                    assert_eq!(row.divider.detail(), Some(body));
                    Some(row.kinds)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(actual, kinds.map(WakeKinds::from));

        let replay_time = panel.items.iter().find_map(|item| match item {
            Item::Wake(row) if row.kinds == WakeKind::AwaitResolved.into() => row.time.clone(),
            _ => None,
        });
        let live = serde_json::from_value(serde_json::json!({
            "ev": "soft_interrupt_injected",
            "session_id": "wake-replay",
            "point": "context",
            "content": body,
            "display_role": WakeKinds::from(WakeKind::AwaitResolved).display_role(),
            "timestamp_ms": STORED_AT,
            "client_ids": [],
        }))
        .unwrap();
        let rows = panel.items.len();
        panel.apply(&live, cx);
        assert_eq!(
            panel.items.len(),
            rows,
            "a live wake that history already stored is not a second row"
        );
        let mut later = live.clone();
        if let ApiEvent::SoftInterruptInjected { timestamp_ms, .. } = &mut later {
            *timestamp_ms = Some(STORED_AT + 1_000);
        }
        panel.apply(&later, cx);
        let Some(Item::Wake(row)) = panel.items.last_mut() else {
            panic!("live wake missing")
        };
        assert_eq!(row.kinds, WakeKind::AwaitResolved.into());
        assert_eq!(row.time, replay_time);
        assert_eq!(row.divider.detail(), Some(body));
        assert!(row.divider.toggle(false));
        assert!(row.divider.state.is_expanded(false));
    });
}

#[gpui::test]
fn a_live_wake_before_the_first_history_reply_stays_one_row(cx: &mut gpui::TestAppContext) {
    use jcode_session_types::{WakeKind, WakeKinds};
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        Panel::new(
            "wake-race".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        )
    });
    panel.update(vcx, |panel, cx| {
        let role = WakeKinds::from(WakeKind::BackgroundFinished).display_role();
        let live = serde_json::from_value(serde_json::json!({
            "ev": "soft_interrupt_injected",
            "session_id": "wake-race",
            "point": "turn_start",
            "content": "Build · exit 0",
            "display_role": role,
            "timestamp_ms": 1_794_720_074_000_i64,
            "client_ids": [],
        }))
        .unwrap();
        panel.apply(&live, cx);
        panel.load_history(
            vec![jcode_sdk::HistoryMessage {
                id: None,
                author: None,
                role,
                content: "Build · exit 0".into(),
                timestamp_ms: Some(1_794_720_074_000),
                attachments: Vec::new(),
                response_stats: None,
                tool: None,
                ask: None,
                memory: None,
            }],
            vec![],
            cx,
        );
        let wakes = panel
            .items
            .iter()
            .filter(|item| matches!(item, Item::Wake(_)))
            .count();
        assert_eq!(wakes, 1, "{:?}", panel.items);
    });
}

fn compaction_rows(items: &[Item]) -> Vec<CompactionRow> {
    items
        .iter()
        .filter_map(|item| match item {
            Item::Compaction(row) => Some(row.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_divider_splits_into_label_and_detail() {
    let row = CompactionRow::complete(DIVIDER_BODY);
    assert_eq!(row.label(), "compacted · snapcompact · 180k→26k · 12s");
    assert_eq!(row.state, CompactionState::Collapsed);
    let detail = row.detail().expect("detail");
    assert!(detail.starts_with("trigger: reactive"));
    assert!(detail.contains("The user asked for a compaction divider."));
}

#[test]
fn toggling_a_divider_flips_only_collapsed_and_expanded() {
    let mut row = CompactionRow::complete(DIVIDER_BODY);
    assert!(row.toggle(false));
    assert_eq!(row.state, CompactionState::Expanded);
    assert!(row.toggle(false));
    assert_eq!(row.state, CompactionState::Collapsed);

    let mut running = CompactionRow::running("compacting… · reactive");
    assert!(
        !running.toggle(false),
        "a running divider has nothing to expand"
    );
    assert_eq!(running.state, CompactionState::Running);
}

#[test]
fn memory_starts_collapsed_and_allows_manual_disclosure_in_screenshot_mode() {
    let mut row =
        CompactionRow::auto_recalled("auto-recalled 1 memory\n\nA private note", None).row;
    assert!(!row.state.is_expanded(false));
    assert!(!row.state.is_expanded(true));
    assert!(row.toggle(true));
    assert!(row.state.is_expanded(true));
    assert!(row.toggle(true));
    assert!(!row.state.is_expanded(false));
}

#[test]
fn idle_compaction_divider_says_it_compacted_while_waiting() {
    let row = CompactionRow::complete(
        "compacted while waiting · summary · 476k→58k · 48s\n\ntrigger: idle_precompact",
    );
    assert_eq!(
        row.label(),
        "compacted while waiting · summary · 476k→58k · 48s"
    );
}

/// The persistence contract: a stored session renders a divider row, so
/// reopening the session shows the compaction instead of a blank transcript.
#[test]
fn a_stored_compaction_renders_a_divider_after_a_reload() {
    let mut session = jcode_base::session::Session::create_with_id(
        "session_desktop_compaction_divider".to_string(),
        None,
        None,
    );
    session.record_compaction_event(
        &jcode_base::compaction::CompactionEvent {
            trigger: "reactive".to_string(),
            method: Some("snapcompact".to_string()),
            pre_tokens: Some(180_000),
            post_tokens: Some(26_000),
            tokens_saved: Some(154_000),
            duration_ms: Some(12_300),
            messages_dropped: None,
            messages_compacted: Some(84),
            summary_chars: Some(1_200),
            active_messages: Some(12),
        },
        Some("snapcompact"),
        Some("The user asked for a compaction divider."),
    );

    // Render → wire shape → items, which is exactly the path a resumed panel and
    // the provisional on-disk preview both take.
    let (messages, images) = crate::persisted_history::render(&session);
    let (items, _) = crate::panel::history_items::build(messages, images);
    let rows = compaction_rows(&items);
    assert_eq!(rows.len(), 1, "one stored compaction, one divider");
    assert_eq!(rows[0].label(), "compacted · snapcompact · 180k→26k · 12s");
    assert!(rows[0].has_detail());
    assert_eq!(rows[0].state, CompactionState::Collapsed);
}

#[gpui::test]
fn a_click_expands_the_divider_to_the_summary(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| crate::bind_workspace_keys(cx));
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.push_test_panel("session-a", cx);
        workspace
    });
    vcx.run_until_parked();
    let panel = workspace
        .read_with(vcx, |workspace, _| workspace.test_panel(0))
        .expect("panel exists");
    panel.update(vcx, |panel, cx| {
        panel
            .items
            .push(Item::Compaction(CompactionRow::complete(DIVIDER_BODY)));
        cx.notify();
    });
    vcx.run_until_parked();

    let divider = vcx
        .debug_bounds("compaction-divider")
        .expect("the divider paints");
    assert!(
        panel.read_with(vcx, |panel, _| {
            matches!(
                panel.items.iter().find(|item| matches!(item, Item::Compaction(_))),
                Some(Item::Compaction(row)) if row.state == CompactionState::Collapsed
            )
        }),
        "the divider starts collapsed"
    );

    vcx.simulate_click(divider.center(), gpui::Modifiers::default());
    vcx.run_until_parked();

    assert!(
        panel.read_with(vcx, |panel, _| {
            matches!(
                panel.items.iter().find(|item| matches!(item, Item::Compaction(_))),
                Some(Item::Compaction(row)) if row.state == CompactionState::Expanded
            )
        }),
        "clicking the divider expands it"
    );
}

#[gpui::test]
fn a_running_divider_is_replaced_by_the_completed_one(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| crate::bind_workspace_keys(cx));
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.push_test_panel("session-a", cx);
        workspace
    });
    vcx.run_until_parked();
    let panel = workspace
        .read_with(vcx, |workspace, _| workspace.test_panel(0))
        .expect("panel exists");

    panel.update(vcx, |panel, cx| {
        panel.show_compaction_running("compacting… · reactive · 476000 tokens");
        // A second start (another trigger) updates the same row.
        panel.show_compaction_running("compacting… · idle_precompact · 476000 tokens");
        panel.finish_compaction_divider(DIVIDER_BODY);
        cx.notify();
    });
    vcx.run_until_parked();

    let rows = panel.read_with(vcx, |panel, _| compaction_rows(&panel.items));
    assert_eq!(rows.len(), 1, "one compaction, one divider: {rows:?}");
    assert_eq!(rows[0].state, CompactionState::Collapsed);
    assert_eq!(rows[0].label(), "compacted · snapcompact · 180k→26k · 12s");
}

/// A cold-cache shake rewrites the prefix like a compaction, so the daemon
/// sends it through the same divider event. It must land as one visible row
/// instead of the request silently resending a full-price prompt.
#[gpui::test]
fn a_shake_after_a_reload_renders_its_own_divider(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.push_test_panel("session-a", cx);
        workspace
    });
    vcx.run_until_parked();
    let panel = workspace
        .read_with(vcx, |workspace, _| workspace.test_panel(0))
        .expect("panel exists");

    panel.update(vcx, |panel, cx| {
        panel.apply(
            &ApiEvent::CompactionDivider {
                session_id: "session-a".into(),
                content: "compacted · shake · 409k→210k · 0.1s\n\ntrigger: shake_cache_expiry"
                    .into(),
                running: false,
                method: Some("shake".into()),
                trigger: Some("shake_cache_expiry".into()),
                pre_tokens: Some(409_105),
                post_tokens: Some(210_000),
            },
            cx,
        );
        cx.notify();
    });
    vcx.run_until_parked();

    let rows = panel.read_with(vcx, |panel, _| compaction_rows(&panel.items));
    assert_eq!(rows.len(), 1, "one shake, one divider: {rows:?}");
    assert_eq!(rows[0].label(), "compacted · shake · 409k→210k · 0.1s");
    assert_eq!(rows[0].state, CompactionState::Collapsed);
    assert_eq!(
        rows[0].detail(),
        Some("trigger: shake_cache_expiry"),
        "collapsed shake divider keeps its trigger detail"
    );
}

#[gpui::test]
fn completed_compaction_immediately_replaces_context_usage(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.push_test_panel("session-a", cx);
        workspace
    });
    let panel = workspace.read_with(vcx, |workspace, _| workspace.test_panel(0).unwrap());
    panel.update(vcx, |panel, cx| {
        panel.note_context_occupancy(
            345_200,
            jcode_sdk::api::ContextOccupancySource::ProviderReported,
        );
        panel.apply(
            &ApiEvent::CompactionDivider {
                session_id: "session-a".into(),
                content: "compacted · snapcompact · 513k→135k".into(),
                running: false,
                method: Some("snapcompact".into()),
                trigger: None,
                pre_tokens: Some(513_000),
                post_tokens: Some(135_000),
            },
            cx,
        );
        assert_eq!(panel.context_display().occupied_tokens(), Some(135_000));
    });
}
