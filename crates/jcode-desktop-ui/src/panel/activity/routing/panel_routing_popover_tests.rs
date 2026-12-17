//! The routing panel shows the whole reason: wrapped, never cut, scrollable.
use super::*;
use gpui::{Bounds, Pixels};
use jcode_session_types::routing::{RoutingAccountView, RoutingView, RoutingWindowView};

const SHORT: &str = "claude-fox ranks first";
const LONG: &str = "claude-fox resets soon and its room would be lost, and the other subscription \
                    would take the next turns until the pace evens out for every account here";

/// Two claude logins, so the panel has a serving account and a successor.
pub(super) fn two_account_view() -> RoutingView {
    let account = |id: &str, icon: &str, priority: u32, used: f64| RoutingAccountView {
        id: id.into(),
        icon: Some(icon.into()),
        kind: "subscription".into(),
        priority: Some(priority),
        class_priority: Default::default(),
        models: Vec::new(),
        egress: None,
        on_limit: "switch".into(),
        windows: vec![RoutingWindowView {
            window: "5h".into(),
            unit: "percent".into(),
            used,
            limit: None,
            resets_at: None,
            model_class: None,
        }],
    };
    RoutingView {
        mode: "auto".into(),
        paid: "off".into(),
        accounts: vec![
            account("claude:claude-fox", "🦊", 1, 72.0),
            account("claude:claude-otter", "🦦", 2, 41.0),
        ],
        ..RoutingView::default()
    }
}

fn open<'a>(
    cx: &'a mut gpui::TestAppContext,
    reason: &str,
    width: f32,
    height: f32,
) -> (&'a mut gpui::VisualTestContext, Vec<Bounds<Pixels>>) {
    let (bridge, _commands) = crate::harness::spawn_recording();
    let (panel, vcx) =
        cx.add_window_view(|_, cx| Panel::new("session-a".into(), None, None, bridge, cx));
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, gpui::size(px(width), px(height)));
    panel.update(vcx, |panel, cx| {
        panel.set_routing_view(Some(two_account_view()), cx)
    });
    // The first decision is where the session starts; the second one moves it.
    for (account, reason) in [
        ("claude:claude-otter", "start"),
        ("claude:claude-fox", reason),
    ] {
        let decided = serde_json::from_value(serde_json::json!({
            "ev": "routing_decision", "session_id": "session-a", "account": account,
            "reason": reason, "warnings": [], "pending": null,
        }))
        .unwrap();
        panel.update(vcx, |panel, cx| panel.apply(&decided, cx));
    }
    vcx.run_until_parked();
    let chip = vcx
        .debug_bounds("panel-model-route")
        .expect("route control");
    vcx.simulate_click(chip.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    let rows = (0..12)
        .map_while(|i| {
            vcx.debug_bounds(Box::leak(
                format!("routing-panel-window-{i}").into_boxed_str(),
            ))
        })
        .collect();
    (vcx, rows)
}

#[gpui::test]
fn a_long_why_wraps_inside_the_panel_and_the_next_section_starts_below_it(
    cx: &mut gpui::TestAppContext,
) {
    let (vcx, windows) = open(cx, LONG, 900., 800.);
    let panel = vcx.debug_bounds("routing-panel").expect("panel");
    assert!(!windows.is_empty(), "the serving account's windows show");
    let why = vcx.debug_bounds("routing-panel-why").expect("the why");
    assert!(
        why.size.height > px(26.),
        "a long why wraps onto several lines: {why:?}"
    );
    let next = vcx
        .debug_bounds("routing-panel-next")
        .expect("next section");
    assert!(
        why.top() >= next.bottom() - px(0.5),
        "the Why follows Next, as the panel reads Now, Next, Why: {why:?} {next:?}"
    );
    let controls = vcx
        .debug_bounds("route-pin-unavailable")
        .expect("waiting for the runtime");
    assert!(
        controls.top() >= panel.top() && controls.bottom() <= panel.bottom(),
        "controls stay inside the panel: {controls:?} {panel:?}"
    );
    for bounds in [why, next, controls] {
        assert!(
            bounds.right() <= panel.right(),
            "{bounds:?} inside {panel:?}"
        );
    }
    for bounds in [next, controls] {
        assert!(
            bounds.bottom() <= panel.bottom(),
            "{bounds:?} inside {panel:?}"
        );
    }
    let composer = vcx.debug_bounds("composer").expect("composer");
    assert!(
        (panel.right() - composer.right()).abs() <= px(8.),
        "{panel:?} right-aligned to {composer:?}"
    );
}

#[gpui::test]
fn a_short_why_stays_on_one_line(cx: &mut gpui::TestAppContext) {
    let (vcx, _windows) = open(cx, SHORT, 900., 800.);
    let why = vcx.debug_bounds("routing-panel-why").expect("the why");
    assert!(why.size.height < px(26.), "{why:?}");
}

#[gpui::test]
fn a_why_taller_than_the_window_scrolls_inside_the_panel(cx: &mut gpui::TestAppContext) {
    let reason = LONG.repeat(3);
    let (vcx, windows) = open(cx, &reason, 900., 220.);
    let panel = vcx.debug_bounds("routing-panel").expect("panel");
    let body = vcx.debug_bounds("routing-panel-body").expect("body scroll");
    assert!(
        panel.top() >= px(0.) && panel.bottom() <= px(220.),
        "{panel:?}"
    );
    let why = vcx.debug_bounds("routing-panel-why").expect("the why");
    assert!(
        why.bottom() > body.bottom() || windows.iter().any(|row| row.bottom() > body.bottom()),
        "content overflows the body and scrolls: {why:?} in {body:?}"
    );
}

#[gpui::test]
fn now_next_quota_and_why_fit_a_narrow_panel(cx: &mut gpui::TestAppContext) {
    let (vcx, _) = open(cx, LONG, 298., 520.);
    let panel = vcx.debug_bounds("routing-panel").unwrap();
    let now = vcx.debug_bounds("routing-panel-now-heading").unwrap();
    let next = vcx.debug_bounds("routing-panel-next-heading").unwrap();
    assert!((now.left() - next.left()).abs() <= px(0.5));
    for selector in [
        "routing-panel-next-trigger",
        "routing-panel-window-0",
        "routing-panel-why",
    ] {
        let row = vcx.debug_bounds(selector).unwrap();
        assert!(
            row.left() >= panel.left() && row.right() <= panel.right(),
            "{selector}: {row:?} in {panel:?}"
        );
    }
}
