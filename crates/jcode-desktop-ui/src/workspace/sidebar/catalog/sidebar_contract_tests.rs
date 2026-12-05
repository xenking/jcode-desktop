use super::*;

fn window(cx: &mut gpui::TestAppContext) -> (Entity<Workspace>, &mut gpui::VisualTestContext) {
    cx.update(crate::bind_workspace_keys);
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut w = Workspace::for_test(learning::Coach::new(), cx);
        w.push_test_panel("session_old", cx);
        w.push_test_panel("session_new", cx);
        let now = swarm_now_ms() as i64;
        let mut old = session_info("session_old", Some("Earlier"));
        old.last_active_at_ms = Some(now - 14 * 3_600_000 - 50_000);
        let mut recent = session_info("session_new", Some("Later"));
        recent.last_active_at_ms = Some(now - 5 * 60_000 - 10_000);
        recent.transcript_bytes = Some(2_000);
        w.apply(
            Update::Sessions {
                sessions: vec![old, recent],
            },
            cx,
        );
        w
    });
    vcx.run_until_parked();
    (workspace, vcx)
}

#[gpui::test]
fn sidebar_contract_order_uses_activity_not_open_panel_order(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx) = window(cx);
    workspace.read_with(vcx, |w, _| {
        assert_eq!(w.sidebar_session_layout[0].session_id, "session_new");
        assert_eq!(w.sidebar_session_layout[1].session_id, "session_old");
    });
}

#[gpui::test]
fn sidebar_contract_owner_question_floats_above_newer_activity(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx) = window(cx);
    let old = workspace.read_with(vcx, |w, _| w.test_panel(0).unwrap());
    let event: jcode_sdk::ApiEvent = serde_json::from_str(
        r#"{
        "ev":"ask_request", "session_id":"session_old", "request_id":"ask-1",
        "tool_call_id":"tool-1", "questions":[{"header":"Database",
        "question":"Which database?", "options":[{"label":"Postgres"},{"label":"SQLite"}]}]
    }"#,
    )
    .unwrap();
    old.update(vcx, |panel, cx| {
        panel.test_settled_conversation(1, cx);
        panel.apply(&event, cx);
    });
    vcx.run_until_parked();
    let heading = vcx
        .debug_bounds("sidebar-needs-attention")
        .expect("owner question is labelled");
    let first = vcx.debug_bounds("sidebar-session-0").unwrap();
    assert!(heading.bottom() <= first.top());
    workspace.read_with(vcx, |w, _| {
        assert_eq!(w.sidebar_session_layout[0].session_id, "session_old");
        assert_eq!(w.sidebar_session_layout[1].session_id, "session_new");
    });
}

#[gpui::test]
fn sidebar_contract_metadata_shows_tokens_before_activity_without_units_words(
    cx: &mut gpui::TestAppContext,
) {
    let (_, vcx) = window(cx);
    let tokens = jcode_base::message::TokenFamily::default().tokens_for_bytes(2_000);
    let selector = format!("sidebar-tokens-0:{tokens}").leak();
    let tokens = vcx
        .debug_bounds(selector)
        .expect("plain token count is rendered");
    let recent = vcx
        .debug_bounds("sidebar-activity-0:5m")
        .expect("compact last activity is rendered");
    assert!(tokens.right() <= recent.left());
    assert_eq!(tokens.center().y, recent.center().y);
    assert!(vcx.debug_bounds("sidebar-activity-1:14h").is_some());
}

#[gpui::test]
fn sidebar_contract_grouping_toggle_keeps_recency_and_hides_project_headers(
    cx: &mut gpui::TestAppContext,
) {
    let (workspace, vcx) = window(cx);
    workspace.update(vcx, |w, cx| {
        w.sessions[0].working_dir = Some("/projects/older".into());
        w.sessions[1].working_dir = Some("/projects/newer".into());
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("sidebar-project-0").is_some());
    let toggle = vcx.debug_bounds("sidebar-grouping").unwrap();
    vcx.simulate_click(toggle.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("sidebar-project-0").is_none());
    workspace.read_with(vcx, |w, _| {
        assert_eq!(w.sidebar_grouping, crate::config::SidebarGrouping::OneList);
        assert_eq!(w.sidebar_session_layout[0].session_id, "session_new");
    });
    let toggle = vcx.debug_bounds("sidebar-grouping").unwrap();
    vcx.simulate_click(toggle.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("sidebar-project-0").is_some());
}

#[gpui::test]
fn sidebar_contract_shows_indexed_cache_for_closed_sessions(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx) = window(cx);
    workspace.update(vcx, |w, cx| {
        let mut sessions = w.sessions.clone();
        let now = swarm_now_ms() as i64;
        for (id, expiry) in [("cached", now + 180_000), ("expired", now - 180_000)] {
            let mut session = session_info(id, Some(id));
            session.context = Some(
                serde_json::from_value(serde_json::json!({
                    "cache_expires_at_ms": expiry,
                }))
                .unwrap(),
            );
            w.sidebar_closed_sessions.insert(id.into());
            sessions.push(session);
        }
        w.apply(Update::Sessions { sessions }, cx);
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("sidebar-cache-warm").is_some());
    assert!(vcx.debug_bounds("sidebar-cache-expired").is_some());
}

#[gpui::test]
fn sidebar_contract_remote_draft_is_created_only_on_first_request(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = harness::spawn_recording();
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut w = Workspace::for_test(learning::Coach::new(), cx);
        w.bridge = bridge;
        w.remotes.default_host = Some("build-machine".into());
        w
    });
    workspace.update(vcx, |w, cx| w.open_new_session(cx));
    vcx.run_until_parked();
    fn creations(commands: &std::sync::mpsc::Receiver<Command>) -> Vec<Command> {
        commands
            .try_iter()
            .filter(|c| {
                matches!(
                    c,
                    Command::CreateSession { .. } | Command::CreateRemoteSession { .. }
                )
            })
            .collect()
    }
    assert!(
        creations(&commands).is_empty(),
        "opening a remote draft must not create a session"
    );
    let panel = workspace.read_with(vcx, |w, _| w.test_panel(w.active).unwrap());
    panel.update(vcx, |panel, cx| {
        panel.submit_or_queue(" ".into(), Vec::new(), false, cx)
    });
    assert!(
        creations(&commands).is_empty(),
        "empty input is not a request"
    );
    panel.update(vcx, |panel, cx| {
        panel.submit_or_queue("Review the migration".into(), Vec::new(), false, cx)
    });
    assert!(
        matches!(creations(&commands).as_slice(), [Command::CreateRemoteSession { host, working_dir: None, .. }] if host == "build-machine")
    );
}
