#[gpui::test]
fn a_few_tall_restored_messages_keep_their_measured_scroll(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.push_test_panel("session-a", cx);
        workspace
    });
    let panel = workspace
        .read_with(vcx, |workspace, _| workspace.test_panel(0))
        .expect("panel exists");

    panel.update(vcx, |panel, cx| {
        let mut snapshot = panel.snapshot(cx);
        snapshot.scroll_y = -137.0;
        snapshot.stick_to_bottom = false;
        panel.restore_snapshot(snapshot, cx);
        panel.load_history(
            vec![
                jcode_sdk::HistoryMessage { id: None, author: None,
                    memory: None,
                    attachments: Vec::new(),
                    response_stats: None,
                    timestamp_ms: None,
                    tool: None,
                    role: "user".into(),
                    content: (0..80)
                        .map(|line| format!("Detailed request line {line}"))
                        .collect::<Vec<_>>()
                        .join("\n\n"),
                    ask: None,
                },
                jcode_sdk::HistoryMessage { id: None, author: None,
                    memory: None,
                    attachments: Vec::new(),
                    response_stats: None,
                    timestamp_ms: None,
                    tool: None,
                    role: "assistant".into(),
                    content: (0..80)
                        .map(|line| format!("Detailed response line {line}"))
                        .collect::<Vec<_>>()
                        .join("\n\n"),
                    ask: None,
                },
            ],
            Vec::new(),
            cx,
        );
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.simulate_next_frame(cx);
    });
    vcx.run_until_parked();

    panel.read_with(vcx, |panel, _| {
        assert!(panel.pending_history_scroll.is_none());
        assert_eq!(f32::from(panel.test_scroll_offset_y()), -137.0);
        assert!(!panel.stick_to_bottom);
    });
}

#[gpui::test]
fn short_restored_history_discards_stale_offscreen_scroll(cx: &mut gpui::TestAppContext) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.push_test_panel("session-a", cx);
        workspace
    });
    let panel = workspace
        .read_with(vcx, |workspace, _| workspace.test_panel(0))
        .expect("panel exists");

    panel.update(vcx, |panel, cx| {
        let mut snapshot = panel.snapshot(cx);
        snapshot.scroll_y = -10_000.0;
        snapshot.stick_to_bottom = false;
        panel.restore_snapshot(snapshot, cx);
        panel.load_history(
            vec![
                jcode_sdk::HistoryMessage { id: None, author: None,
                    memory: None,
                    attachments: Vec::new(),
                    response_stats: None,
                    timestamp_ms: None,
                    tool: None,
                    role: "user".into(),
                    content: "Fix the rendering".into(),
                    ask: None,
                },
                jcode_sdk::HistoryMessage { id: None, author: None,
                    memory: None,
                    attachments: Vec::new(),
                    response_stats: None,
                    timestamp_ms: None,
                    tool: None,
                    role: "assistant".into(),
                    content: "Fixed.".into(),
                    ask: None,
                },
            ],
            Vec::new(),
            cx,
        );
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.simulate_next_frame(cx);
    });
    vcx.run_until_parked();
    panel.read_with(vcx, |panel, _| {
        assert!(panel.pending_history_scroll.is_none());
        assert_eq!(f32::from(panel.test_scroll_offset_y()), 0.0);
    });
    assert!(
        vcx.debug_bounds("transcript").is_some(),
        "short restored history remains visible after measured clamping"
    );
}
