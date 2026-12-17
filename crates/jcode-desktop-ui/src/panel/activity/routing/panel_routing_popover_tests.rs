//! The routing panel shows the whole reason: wrapped, never cut, scrollable.
use super::*;
use gpui::{Bounds, Pixels};
use jcode_session_types::routing::{
    RoutingAccountView, RoutingCapacityView, RoutingView, RoutingWindowView,
};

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
        capacity: None,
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

/// Accounts with capacity, including a grant deadline, a use-or-lose marker
/// and a long label that has to truncate instead of pushing facts out.
pub(super) fn capacity_view() -> RoutingView {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64);
    let account = |id: &str, icon: &str, priority: u32, used: f64, capacity| RoutingAccountView {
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
        capacity: Some(capacity),
    };
    RoutingView {
        mode: "auto".into(),
        paid: "off".into(),
        accounts: vec![
            account(
                "claude:claude-fox",
                "🦊",
                1,
                72.0,
                RoutingCapacityView {
                    multiplier: 20.0,
                    measured_scale: None,
                    effective_scale: 20.0,
                    scale_source: "plan default".into(),
                    room_units: Some(120.4),
                    deadline: Some(now + 7_200),
                    deadline_kind: Some("reset".into()),
                    absorb_units: Some(35.0),
                    use_or_lose: true,
                },
            ),
            account(
                "claude:claude-otter",
                "🦦",
                2,
                41.0,
                RoutingCapacityView {
                    multiplier: 5.0,
                    measured_scale: Some(3.0),
                    effective_scale: 15.0,
                    scale_source: "derived from claude:claude-fox".into(),
                    room_units: Some(4.5),
                    deadline: Some(now + 3_600),
                    deadline_kind: Some("grant".into()),
                    absorb_units: None,
                    use_or_lose: false,
                },
            ),
            account(
                "claude:claude-with-a-very-long-account-name-for-truncation",
                "🦉",
                3,
                10.0,
                RoutingCapacityView {
                    multiplier: 20.0,
                    measured_scale: None,
                    effective_scale: 20.0,
                    scale_source: "measured".into(),
                    room_units: Some(1_800.0),
                    deadline: Some(now + 3 * 86_400),
                    deadline_kind: Some("reset".into()),
                    absorb_units: Some(10.0),
                    use_or_lose: false,
                },
            ),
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
    open_with(cx, two_account_view(), reason, width, height)
}

fn open_with<'a>(
    cx: &'a mut gpui::TestAppContext,
    view: RoutingView,
    reason: &str,
    width: f32,
    height: f32,
) -> (&'a mut gpui::VisualTestContext, Vec<Bounds<Pixels>>) {
    let (bridge, _commands) = crate::harness::spawn_recording();
    let (panel, vcx) =
        cx.add_window_view(|_, cx| Panel::new("session-a".into(), None, None, bridge, cx));
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, gpui::size(px(width), px(height)));
    panel.update(vcx, |panel, cx| panel.set_routing_view(Some(view), cx));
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

#[gpui::test]
fn account_rows_stay_on_one_line_at_320_and_wide(cx: &mut gpui::TestAppContext) {
    for width in [320., 900.] {
        let (vcx, _windows) = open_with(cx, capacity_view(), SHORT, width, 800.);
        let panel = vcx.debug_bounds("routing-panel").expect("panel");
        for index in 0..3 {
            let selector = Box::leak(format!("routing-account-row-{index}").into_boxed_str());
            let row = vcx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("account row {index} at {width}pt"));
            assert!(
                row.size.height <= px(24.),
                "width {width}: row {index} stays on one line: {row:?}"
            );
            assert!(
                row.left() >= panel.left() && row.right() <= panel.right(),
                "width {width}: row {index} inside panel: {row:?} in {panel:?}"
            );
            let label_selector =
                Box::leak(format!("routing-account-label-{index}").into_boxed_str());
            let label = vcx.debug_bounds(label_selector).unwrap();
            assert!(
                label.size.height <= px(18.),
                "width {width}: label {index} never wraps: {label:?}"
            );
            assert!(
                label.right() <= row.right(),
                "width {width}: label {index} clipped to the row: {label:?} in {row:?}"
            );
            for part in ["multiplier", "room", "deadline"] {
                let selector =
                    Box::leak(format!("routing-account-{part}-{index}").into_boxed_str());
                let bounds = vcx
                    .debug_bounds(selector)
                    .unwrap_or_else(|| panic!("width {width}: {selector} shows"));
                assert!(
                    bounds.top() >= row.top() && bounds.bottom() <= row.bottom(),
                    "width {width}: {selector} shares the row line: {bounds:?} in {row:?}"
                );
            }
            let use_or_lose =
                Box::leak(format!("routing-account-use-or-lose-{index}").into_boxed_str());
            assert_eq!(
                vcx.debug_bounds(use_or_lose).is_some(),
                index == 0,
                "width {width}: only the use-or-lose account carries the marker"
            );
            let edit = Box::leak(format!("routing-account-edit-{index}").into_boxed_str());
            assert!(
                vcx.debug_bounds(edit).is_some(),
                "width {width}: edit control on row {index}"
            );
        }
        let long = vcx.debug_bounds("routing-account-label-2").unwrap();
        let row = vcx.debug_bounds("routing-account-row-2").unwrap();
        assert!(
            long.size.width < row.size.width,
            "width {width}: the long label truncates rather than taking the row: {long:?} in {row:?}"
        );
    }
}
