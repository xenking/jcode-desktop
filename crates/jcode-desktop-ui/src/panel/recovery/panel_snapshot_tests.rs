use super::*;

fn setup(cx: &mut gpui::TestAppContext) -> (Entity<Panel>, &mut gpui::VisualTestContext) {
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.push_test_panel("reload-test", cx);
        workspace
    });
    let panel = workspace.update(vcx, |workspace, _| workspace.test_panel(0).unwrap());
    (panel, vcx)
}

fn history(rows: &[(&str, &str)]) -> Vec<jcode_sdk::HistoryMessage> {
    rows.iter()
        .map(|(role, content)| jcode_sdk::HistoryMessage {
            id: None,
            author: None,
            memory: None,
            attachments: Vec::new(),
            role: (*role).into(),
            content: (*content).into(),
            response_stats: None,
            timestamp_ms: None,
            tool: None,
            ask: None,
        })
        .collect()
}

fn idle(panel: &mut Panel, cx: &mut Context<Panel>) {
    panel.apply(
        &ApiEvent::SessionStatus {
            session_id: "reload-test".into(),
            status: "idle".into(),
            pending_soft_interrupts: None,
        },
        cx,
    );
}

#[gpui::test]
fn restored_history_corrects_automation_author_without_changing_human_prompts(
    cx: &mut gpui::TestAppContext,
) {
    let (panel, vcx) = setup(cx);
    panel.update(vcx, |panel, cx| {
        panel.history_loaded = true;
        *panel.items = vec![
            Item::User("Review the changes".into()),
            Item::Assistant("Reviewing".into()),
            Item::User("Thanks".into()),
        ];
        let saved =
            serde_json::from_slice(&serde_json::to_vec(&panel.snapshot_for_reload(cx)).unwrap())
                .unwrap();
        panel.restore_snapshot(saved, cx);
        let mut messages = history(&[
            ("user", "Review the changes"),
            ("assistant", "Reviewing"),
            ("user", "Thanks"),
        ]);
        messages[0].id = Some("queued:[\"review-1\"]".into());
        messages[0].author = Some(jcode_session_types::MessageAuthor::Automation {
            source: "review-hub".into(),
        });
        panel.load_history(messages, vec![], cx);
        assert!(
            matches!(&panel.items[0], Item::AgentMessage { from_name: Some(name), message, .. }
            if name == "Automation review-hub" && message == "Review the changes")
        );
        assert!(matches!(&panel.items[2], Item::User(text) if text == "Thanks"));
    });
}

#[gpui::test]
fn restored_author_reconciliation_does_not_guess_at_partial_history(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = setup(cx);
    panel.update(vcx, |panel, cx| {
        panel.history_loaded = true;
        *panel.items = vec![
            Item::User("Review the changes".into()),
            Item::User("later".into()),
        ];
        let saved =
            serde_json::from_slice(&serde_json::to_vec(&panel.snapshot_for_reload(cx)).unwrap())
                .unwrap();
        panel.restore_snapshot(saved, cx);
        let mut messages = history(&[("user", "Review the changes")]);
        messages[0].author = Some(jcode_session_types::MessageAuthor::Automation {
            source: "review-hub".into(),
        });
        panel.load_history(messages, vec![], cx);
        assert!(matches!(&panel.items[0], Item::User(text) if text == "Review the changes"));
        assert!(matches!(&panel.items[1], Item::User(text) if text == "later"));
    });
}

#[gpui::test]
fn restored_author_reconciliation_does_not_guess_at_repeated_prompts(
    cx: &mut gpui::TestAppContext,
) {
    let (panel, vcx) = setup(cx);
    panel.update(vcx, |panel, cx| {
        panel.history_loaded = true;
        *panel.items = vec![Item::User("Review".into()), Item::User("Review".into())];
        let saved =
            serde_json::from_slice(&serde_json::to_vec(&panel.snapshot_for_reload(cx)).unwrap())
                .unwrap();
        panel.restore_snapshot(saved, cx);
        let mut messages = history(&[("user", "Review"), ("user", "Review")]);
        messages[0].author = Some(jcode_session_types::MessageAuthor::Automation {
            source: "review-hub".into(),
        });
        panel.load_history(messages, vec![], cx);
        assert!(panel.items.iter().all(|item| matches!(item, Item::User(_))));
    });
}

#[gpui::test]
fn done_stays_distinct_from_idle_after_ui_reload(cx: &mut gpui::TestAppContext) {
    let (original, original_view) = setup(cx);
    original.update(original_view, |panel, cx| {
        panel.apply(
            &jcode_desktop_harness::synthetic_turn_done("reload-test"),
            cx,
        );
    });
    let snapshot = original.read_with(original_view, |panel, cx| {
        serde_json::to_string(&panel.snapshot_for_reload(cx)).unwrap()
    });
    let (restored, restored_view) = setup(cx);
    restored.update(restored_view, |panel, cx| {
        panel.restore_snapshot(serde_json::from_str(&snapshot).unwrap(), cx);
        idle(panel, cx);
    });
    restored_view.run_until_parked();
    assert!(restored_view.debug_bounds("session-status-done").is_some());
    assert!(restored_view.debug_bounds("session-status-idle").is_none());
}

#[gpui::test]
fn reload_snapshot_roundtrips_rich_transcript_without_checkpoint_payload(
    cx: &mut gpui::TestAppContext,
) {
    let (panel, vcx) = setup(cx);
    panel.update(vcx, |panel, cx| {
        panel.history_loaded = true;
        *panel.items = vec![
            Item::User("question".into()),
            Item::Image(image_preview::fixture_image()),
            Item::Reasoning("earlier reasoning".into()),
            Item::Tool {
                call_id: "call".into(),
                name: "bash".into(),
                input: "pwd".into(),
                output: "".into(),
                done: false,
                error: None,
                ask: None,
            },
            Item::Stopped(turn::StopNotice::cancel_requested()),
        ];
        panel.streaming_text = "partial answer".into();
        panel.streaming_reasoning = "partial reasoning".into();
        panel.status = "streaming".into();
        panel.connection_phase = "streaming".into();
        assert!(
            panel.snapshot(cx).transcript.is_none(),
            "periodic checkpoints stay lightweight"
        );
        let expected = panel.items.to_vec();
        let encoded = serde_json::to_vec(&panel.snapshot_for_reload(cx)).unwrap();
        let saved: PanelSnapshot = serde_json::from_slice(&encoded).unwrap();
        panel.items.clear();
        panel.streaming_text.clear();
        panel.streaming_reasoning.clear();
        panel.restore_snapshot(saved, cx);
        assert_eq!(panel.items, expected);
        assert_eq!(panel.streaming_text, "partial answer");
        assert_eq!(panel.streaming_reasoning, "partial reasoning");
        assert!(panel.history_loaded);
        assert!(matches!(&panel.items[1], Item::Image(image) if image.preview.is_some()));
        assert_eq!(panel.status, "streaming");
        let legacy = serde_json::to_value(panel.snapshot(cx)).unwrap();
        assert!(legacy.get("transcript").is_none());
        assert!(
            serde_json::from_value::<PanelSnapshot>(legacy)
                .unwrap()
                .transcript
                .is_none()
        );
    });
}

#[gpui::test]
fn restored_stream_survives_empty_and_behind_history_then_idle_clears_responding(
    cx: &mut gpui::TestAppContext,
) {
    let (panel, vcx) = setup(cx);
    panel.update(vcx, |panel, cx| {
        panel.history_loaded = true;
        *panel.items = vec![
            Item::User("old".into()),
            Item::Assistant("old answer".into()),
            Item::User("current".into()),
        ];
        panel.streaming_text = "live".into();
        panel.status = "streaming".into();
        panel.connection_phase = "streaming".into();
        let saved =
            serde_json::from_slice(&serde_json::to_vec(&panel.snapshot_for_reload(cx)).unwrap())
                .unwrap();
        panel.restore_snapshot(saved, cx);
        for messages in [
            vec![],
            history(&[("user", "old"), ("assistant", "old answer")]),
        ] {
            panel.load_history(messages, vec![], cx);
            assert_eq!(panel.items.len(), 3);
            assert_eq!(panel.streaming_text, "live");
            assert_eq!(panel.status_line(), "Responding");
        }
        idle(panel, cx);
        assert_eq!(panel.status_line(), "Ready");
        assert!(panel.streaming_text.is_empty());
        assert_eq!(panel.items.last(), Some(&Item::Assistant("live".into())));
    });
}

#[gpui::test]
fn reconnect_history_waits_for_idle_and_never_duplicates_buffered_delta(
    cx: &mut gpui::TestAppContext,
) {
    let (panel, vcx) = setup(cx);
    panel.update(vcx, |panel, cx| {
        panel.history_loaded = true;
        *panel.items = vec![Item::User("question".into())];
        panel.streaming_text = "part".into();
        panel.load_history(
            history(&[("user", "question"), ("assistant", "partial")]),
            vec![],
            cx,
        );
        assert_eq!(panel.streaming_text, "part");
        panel.apply(
            &ApiEvent::TextDelta {
                session_id: "reload-test".into(),
                message_id: Some("answer".into()),
                text: "ial".into(),
            },
            cx,
        );
        idle(panel, cx);
        assert_eq!(panel.items.len(), 3);
        assert_eq!(panel.items[0], Item::User("question".into()));
        assert_eq!(panel.items[1].assistant_text(), Some("partial"));
        assert!(matches!(panel.items[2], Item::ResponseStats(_)));
        panel.load_history(
            history(&[("user", "question"), ("assistant", "partial")]),
            vec![],
            cx,
        );
        idle(panel, cx);
        assert_eq!(
            panel.items.len(),
            3,
            "history must not duplicate text or its time footer"
        );
    });
}

#[gpui::test]
fn reconnect_recovery_respects_user_boundary_and_hydrates_newer_turns(
    cx: &mut gpui::TestAppContext,
) {
    let (panel, vcx) = setup(cx);
    panel.update(vcx, |panel, cx| {
        panel.history_loaded = true;
        *panel.items = vec![
            Item::User("old".into()),
            Item::Assistant("same prefix".into()),
            Item::User("new".into()),
        ];
        panel.load_history(
            history(&[
                ("user", "old"),
                ("assistant", "same prefix"),
                ("user", "new"),
                ("assistant", "same prefix extended"),
            ]),
            vec![],
            cx,
        );
        idle(panel, cx);
        assert_eq!(panel.items[1], Item::Assistant("same prefix".into()));
        assert_eq!(
            panel.items[3],
            Item::Assistant("same prefix extended".into())
        );
        panel.streaming_text = "latest".into();
        panel.load_history(
            history(&[
                ("user", "old"),
                ("assistant", "same prefix"),
                ("user", "new"),
                ("assistant", "same prefix extended"),
                ("user", "while suspended"),
                ("assistant", "latest answer"),
            ]),
            vec![],
            cx,
        );
        assert_eq!(
            panel.items.last(),
            Some(&Item::User("while suspended".into()))
        );
        assert_eq!(panel.streaming_text, "latest");
        idle(panel, cx);
        assert_eq!(panel.items.len(), 6);
        assert_eq!(
            panel.items.last(),
            Some(&Item::Assistant("latest answer".into()))
        );
    });
}

fn wake(content: &str, at: i64) -> jcode_sdk::HistoryMessage {
    jcode_sdk::HistoryMessage {
        author: None,
        role: jcode_session_types::WakeKinds::from(
            jcode_session_types::WakeKind::BackgroundFinished,
        )
        .display_role(),
        content: content.into(),
        timestamp_ms: Some(at),
        ..history(&[("user", "")]).remove(0)
    }
}

#[gpui::test]
fn reconnect_restores_wakes_missed_while_away_once_and_in_order(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = setup(cx);
    panel.update(vcx, |panel, cx| {
        panel.history_loaded = true;
        *panel.items = vec![
            Item::User("question".into()),
            Item::Assistant("answer".into()),
        ];
        let mut stored = history(&[("user", "question"), ("assistant", "answer")]);
        stored.push(wake("Build · exit 0", 1_000));
        stored.extend(history(&[("assistant", "woken reply")]));
        for _ in 0..2 {
            panel.load_history(stored.clone(), vec![], cx);
            idle(panel, cx);
        }
        let shape: Vec<_> = panel
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Wake(row) => Some(row.divider.detail().unwrap_or_default().to_string()),
                item => item.assistant_text().map(str::to_string),
            })
            .collect();
        assert_eq!(shape, ["answer", "Build · exit 0", "woken reply"]);

        stored.push(wake("Tests · exit 0", 2_000));
        stored.extend(history(&[
            ("assistant", "tests reply"),
            ("user", "while away"),
            ("assistant", "latest"),
        ]));
        panel.load_history(stored, vec![], cx);
        idle(panel, cx);
        let order: Vec<_> = panel
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Wake(row) => row.divider.detail().map(str::to_string),
                Item::User(text) => Some(text.as_str().to_string()),
                item => item.assistant_text().map(str::to_string),
            })
            .collect();
        assert_eq!(
            order,
            [
                "question",
                "answer",
                "Build · exit 0",
                "woken reply",
                "Tests · exit 0",
                "tests reply",
                "while away",
                "latest"
            ]
        );
    });
}

#[gpui::test]
fn reconnect_restores_a_missed_wake_before_buffered_reply(cx: &mut gpui::TestAppContext) {
    for (before_history, after_history, reply, committed) in [
        ("Done", "", "Done", true),
        ("Done again", "", "Done again", true),
        ("Done again", "", "Done again", false),
        ("Do", "ne again", "Done again", false),
    ] {
        let (panel, vcx) = setup(cx);
        panel.update(vcx, |panel, cx| {
            panel.history_loaded = true;
            *panel.items = vec![
                Item::User("question".into()),
                Item::Assistant("Done".into()),
            ];
            panel.connection_lost("stream closed", cx);
            let delta = |text: &str| ApiEvent::TextDelta {
                session_id: "reload-test".into(),
                message_id: Some("wake-reply".into()),
                text: text.into(),
            };
            panel.apply(&delta(before_history), cx);
            if committed {
                panel.apply(
                    &ApiEvent::TextDone {
                        session_id: "reload-test".into(),
                        message_id: Some("wake-reply".into()),
                    },
                    cx,
                );
            }

            let mut stored = history(&[("user", "question"), ("assistant", "Done")]);
            stored.push(wake("Build · exit 0", 1_000));
            stored.extend(history(&[("assistant", reply)]));
            panel.load_history(stored, vec![], cx);
            if !after_history.is_empty() {
                panel.apply(&delta(after_history), cx);
            }
            idle(panel, cx);
            let order: Vec<_> = panel
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::Wake(row) => row.divider.detail().map(str::to_string),
                    item => item.assistant_text().map(str::to_string),
                })
                .collect();
            assert_eq!(order, ["Done", "Build · exit 0", reply]);
        });
    }
}

#[gpui::test]
fn reconnect_settles_a_buffered_reply_before_the_next_turn(cx: &mut gpui::TestAppContext) {
    for (live, boundary) in [
        (false, history(&[("user", "next")]).remove(0)),
        (false, wake("next", 1_000)),
        (true, wake("next", 1_000)),
    ] {
        let (panel, vcx) = setup(cx);
        panel.update(vcx, |panel, cx| {
            panel.history_loaded = true;
            *panel.items = vec![Item::User("question".into())];
            let delta = |id: &str, text: &str| ApiEvent::TextDelta {
                session_id: "reload-test".into(),
                message_id: Some(id.into()),
                text: text.into(),
            };
            panel.apply(&delta("earlier", "First"), cx);
            panel.connection_lost("stream closed", cx);
            if live {
                panel.apply(&delta("later", "Second"), cx);
            }
            let mut stored = history(&[("user", "question"), ("assistant", "First answer")]);
            stored.push(boundary);
            stored.extend(history(&[("assistant", "Second answer")]));
            panel.load_history(stored, vec![], cx);
            idle(panel, cx);
            assert_eq!(
                transcript_order(&panel.items),
                ["question", "First answer", "next", "Second answer"]
            );
        });
    }
}

#[gpui::test]
fn reconnect_restores_missed_turns_before_a_wake_seen_live(cx: &mut gpui::TestAppContext) {
    let mut user = history(&[("user", "A")]).remove(0);
    user.timestamp_ms = Some(1_000);
    for live_a in [true, false] {
        for boundary in [user.clone(), wake("A", 1_000)] {
            assert_missed_turn_before_live_wake(cx, boundary, live_a);
        }
    }
}

fn assert_missed_turn_before_live_wake(
    cx: &mut gpui::TestAppContext,
    missed: jcode_sdk::HistoryMessage,
    live_a: bool,
) {
    let (panel, vcx) = setup(cx);
    panel.update(vcx, |panel, cx| {
        panel.history_loaded = true;
        *panel.items = vec![
            Item::User("question".into()),
            Item::Assistant("answer".into()),
        ];
        panel.connection_lost("stream closed", cx);
        if live_a {
            panel.apply(
                &ApiEvent::TextDelta {
                    session_id: "reload-test".into(),
                    message_id: Some("reply-a".into()),
                    text: "A reply".into(),
                },
                cx,
            );
            panel.apply(
                &ApiEvent::TextDone {
                    session_id: "reload-test".into(),
                    message_id: Some("reply-a".into()),
                },
                cx,
            );
            panel.apply(
                &jcode_desktop_harness::synthetic_turn_done("reload-test"),
                cx,
            );
        }
        let live_wake = wake("B", 2_000);
        panel.apply(
            &ApiEvent::SoftInterruptInjected {
                author: None,
                session_id: "reload-test".into(),
                point: "turn_start".into(),
                content: Some(live_wake.content.clone()),
                display_role: Some(live_wake.role.clone()),
                timestamp_ms: live_wake.timestamp_ms,
                client_ids: vec![],
                tools_skipped: None,
            },
            cx,
        );
        panel.apply(
            &ApiEvent::TextDelta {
                session_id: "reload-test".into(),
                message_id: Some("reply-b".into()),
                text: "B reply".into(),
            },
            cx,
        );
        panel.apply(
            &ApiEvent::TextDone {
                session_id: "reload-test".into(),
                message_id: Some("reply-b".into()),
            },
            cx,
        );
        let mut stored = history(&[("user", "question"), ("assistant", "answer")]);
        stored.push(missed);
        stored.extend(history(&[
            ("assistant", "A update"),
            ("assistant", "A reply"),
        ]));
        stored.last_mut().unwrap().timestamp_ms = Some(1_500);
        stored.push(live_wake);
        stored.extend(history(&[("assistant", "B reply")]));
        for _ in 0..2 {
            panel.load_history(stored.clone(), vec![], cx);
            idle(panel, cx);
            assert_eq!(
                transcript_order(&panel.items),
                [
                    "question", "answer", "A", "A update", "A reply", "B", "B reply"
                ]
            );
            let footers = panel
                .items
                .iter()
                .take_while(
                    |item| !matches!(item, Item::Wake(row) if row.divider.detail() == Some("B")),
                )
                .filter_map(|item| match item {
                    Item::ResponseStats(stats) => Some(stats.at_ms),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(footers, [Some(1_500)]);
        }
    });
}

#[gpui::test]
fn reload_before_history_restores_wakes_before_a_local_prompt(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = setup(cx);
    panel.update(vcx, |panel, cx| {
        panel.history_loaded = false;
        *panel.items = vec![Item::User("next".into())];
        panel.restore_transcript(panel.transcript_snapshot());
        let mut stored = history(&[("user", "question"), ("assistant", "First answer")]);
        stored.push(wake("Build · exit 0", 1_000));
        stored.extend(history(&[("assistant", "Wake answer"), ("user", "next")]));
        panel.load_history(stored, vec![], cx);
        assert_eq!(
            transcript_order(&panel.items),
            [
                "question",
                "First answer",
                "Build · exit 0",
                "Wake answer",
                "next"
            ]
        );
    });
}

fn transcript_order(items: &[Item]) -> Vec<&str> {
    items
        .iter()
        .filter_map(|item| match item {
            Item::User(text) => Some(text.as_str()),
            Item::Wake(row) => row.divider.detail(),
            item => item.assistant_text(),
        })
        .collect()
}

#[gpui::test]
fn a_wake_reply_that_repeats_the_previous_reply_stays_its_own_row(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = setup(cx);
    panel.update(vcx, |panel, cx| {
        panel.history_loaded = true;
        *panel.items = vec![
            Item::User("question".into()),
            Item::Assistant("Done".into()),
        ];
        let mut stored = history(&[("user", "question"), ("assistant", "Done")]);
        stored.push(wake("Build · exit 0", 1_000));
        stored.extend(history(&[("assistant", "Done again")]));
        panel.load_history(stored, vec![], cx);
        idle(panel, cx);
        let order: Vec<_> = panel
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Wake(row) => row.divider.detail().map(str::to_string),
                item => item.assistant_text().map(str::to_string),
            })
            .collect();
        assert_eq!(order, ["Done", "Build · exit 0", "Done again"]);
    });
}

#[gpui::test]
fn reload_before_first_history_preserves_echo_and_stream_without_duplicates(
    cx: &mut gpui::TestAppContext,
) {
    let (panel, vcx) = setup(cx);
    panel.update(vcx, |panel, cx| {
        panel.history_loaded = false;
        *panel.items = vec![Item::User("new".into())];
        panel.streaming_text = "part".into();
        panel.expanded_regions.insert("tool-1".into());
        let saved =
            serde_json::from_slice(&serde_json::to_vec(&panel.snapshot_for_reload(cx)).unwrap())
                .unwrap();
        panel.restore_snapshot(saved, cx);
        assert!(panel.expanded_regions.contains("tool-1"));
        panel.load_history(vec![], vec![], cx);
        assert_eq!(panel.items.len(), 1);
        assert!(
            panel.history_loaded,
            "empty history completes attachment readiness"
        );
        panel.load_history(
            history(&[
                ("user", "old"),
                ("assistant", "old answer"),
                ("user", "new"),
                ("assistant", "partial"),
            ]),
            vec![],
            cx,
        );
        assert!(panel.history_loaded);
        assert_eq!(
            panel.items,
            vec![
                Item::User("old".into()),
                Item::Assistant("old answer".into()),
                Item::User("new".into())
            ]
        );
        assert_eq!(panel.streaming_text, "part");
        idle(panel, cx);
        assert_eq!(panel.items.len(), 4);
        assert_eq!(panel.items.last(), Some(&Item::Assistant("partial".into())));
    });
}
