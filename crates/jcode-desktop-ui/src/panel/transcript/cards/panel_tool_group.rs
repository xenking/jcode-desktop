use super::{Item, Panel, ToolGroup, Transcript, TranscriptRenderRow, TranscriptRowSource};
use crate::tool_icon::{self, Status};
use gpui::{prelude::*, *};
use jcode_sdk::api::CodemodeSummary;
use std::time::Duration;

#[path = "tool_group_fixture.rs"]
mod fixture;
pub(super) use fixture::history as screenshot_history;
#[cfg(test)]
pub(super) use fixture::row as fixture_row;

#[cfg(test)]
mod tests {
    use super::super::Item;

    #[gpui::test]
    fn the_group_opens_and_closes_with_arrows_and_enter(cx: &mut gpui::TestAppContext) {
        cx.update(crate::bind_workspace_keys);
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("keyboard-tool-group", cx);
            workspace
        });
        let panel = workspace.read_with(vcx, |w, _| w.test_panel(0).unwrap());
        panel.update(vcx, |panel, cx| {
            panel.load_history(vec![super::fixture_row("call_cm3")], vec![], cx);
        });
        vcx.run_until_parked();
        let header = vcx.debug_bounds("tool-group-header").expect("group header");
        vcx.simulate_click(header.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("operation-group-receipts").is_some());
        for (key, open) in [
            ("left", false),
            ("right", true),
            ("enter", false),
            ("enter", true),
        ] {
            let keystroke = gpui::Keystroke::parse(key).unwrap();
            vcx.simulate_event(gpui::KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            vcx.simulate_event(gpui::KeyUpEvent { keystroke });
            vcx.run_until_parked();
            assert_eq!(
                vcx.debug_bounds("operation-group-receipts").is_some(),
                open,
                "{key}"
            );
        }
    }

    fn history(value: serde_json::Value) -> Vec<jcode_sdk::HistoryMessage> {
        serde_json::from_value(value).expect("history rows")
    }

    fn panel(
        cx: &mut gpui::TestAppContext,
        width: f32,
    ) -> (
        gpui::Entity<crate::panel::Panel>,
        &mut gpui::VisualTestContext,
    ) {
        cx.update(crate::bind_workspace_keys);
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("operation-groups", cx);
            workspace
        });
        let handle = vcx.update(|window, _| window.window_handle());
        vcx.simulate_window_resize(handle, gpui::size(gpui::px(width), gpui::px(900.)));
        let panel = workspace.read_with(vcx, |w, _| w.test_panel(0).unwrap());
        (panel, vcx)
    }

    fn text(
        panel: &gpui::Entity<crate::panel::Panel>,
        vcx: &mut gpui::VisualTestContext,
    ) -> String {
        panel.read_with(&*vcx, |panel, _| {
            let rows = panel.transcript_render_rows();
            let mut document = super::super::text_document::TranscriptTextDocument::default();
            document
                .sync_with_display(
                    &panel.items,
                    &rows,
                    &panel.expanded_regions,
                    &crate::config::display(),
                    &panel.codemode_summaries,
                    &panel.memory_displays,
                )
                .unwrap_or_default()
                .into_iter()
                .map(|(_, text)| text.to_string())
                .collect::<Vec<_>>()
                .join("\n")
        })
    }

    fn wrapper(id: &str, intent: &str, calls: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "role": "tool", "content": "result:\ndone\n", "timestamp_ms": 1_796_490_000_000_i64,
            "tool": {"id": id, "name": "codemode", "duration_ms": 30,
                "input": {"intent": intent, "code": "return 1;"},
                "codemode_status": "success", "codemode_calls": calls}
        })
    }

    #[gpui::test]
    fn ordinary_calls_and_background_completion_remain_separate(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = panel(cx, 900.);
        panel.update(vcx, |panel, cx| {
            panel.load_history(history(serde_json::json!([
                {"role":"tool", "content":"first output", "tool":{"id":"first", "name":"bg", "input":{"intent":"Inspect first task", "action":"status"}}},
                {"role":"tool", "content":"second output", "tool":{"id":"second", "name":"bg", "input":{"intent":"Inspect second task", "action":"status"}}}
            ])), vec![], cx);
            panel.apply(&jcode_sdk::ApiEvent::BackgroundProgress {
                session_id: panel.session_id.clone(), task_id: "task".into(), label: "Build".into(),
                summary: "completed".into(), detail: Some("finished output".into()),
                percent: None, done: true,
            }, cx);
        });
        vcx.run_until_parked();
        let visible = text(&panel, vcx);
        assert!(
            visible.contains("Inspect first task") && visible.contains("Inspect second task"),
            "{visible}"
        );
        assert!(!visible.contains("bg ×2"), "{visible}");
        assert!(vcx.debug_bounds("tool-group-header").is_none());
        let first = vcx.debug_bounds("tool-header").expect("tool row");
        let completion = vcx
            .debug_bounds("background-task-expand")
            .expect("completion row");
        assert!(
            completion.top() - first.bottom() <= gpui::px(32.),
            "tool and completion spacing: {first:?} {completion:?}"
        );
        vcx.simulate_click(completion.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("background-task-output").is_some());
        panel.update(vcx, |panel, cx| {
            assert!(panel.control_expand_tool("second", cx))
        });
        vcx.run_until_parked();
        assert!(text(&panel, vcx).contains("second output"));
    }

    #[gpui::test]
    fn receipt_review_control_opens_the_requested_group_child(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = panel(cx, 900.);
        panel.update(vcx, |panel, cx| {
            panel.load_history(
                history(serde_json::json!([
                    {"role":"tool", "content":"first tool output", "tool":{"id":"first", "name":"bash", "input":{"command":"echo first"}}},
                    {"role":"tool", "content":"second tool output", "tool":{"id":"second", "name":"bash", "input":{"command":"echo second"}}}
                ])),
                vec![],
                cx,
            );
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("tool-group-header").is_none());
        assert!(!text(&panel, vcx).contains("second tool output"));
        panel.update(vcx, |panel, cx| {
            assert!(panel.control_expand_tool("second", cx))
        });
        vcx.run_until_parked();
        assert!(text(&panel, vcx).contains("second tool output"));
        assert!(!text(&panel, vcx).contains("first tool output"));

        panel.update(vcx, |panel, cx| {
            assert!(panel.control_toggle_tool("first", cx));
        });
        vcx.run_until_parked();
        assert!(text(&panel, vcx).contains("first tool output"));
        panel.update(vcx, |panel, cx| {
            assert!(panel.control_toggle_tool("first", cx))
        });
        vcx.run_until_parked();
        assert!(!text(&panel, vcx).contains("first tool output"));
        assert!(text(&panel, vcx).contains("second tool output"));
    }

    #[gpui::test]
    fn stop_settles_foreground_receipts_but_not_handed_off_calls(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = panel(cx, 900.);
        let session = panel.read_with(&*vcx, |panel, _| panel.session_id.clone());
        panel.update(vcx, |panel, cx| {
            for (id, intent) in [("detached", "Detached work"), ("foreground", "Foreground work")] {
                for event in [
                    serde_json::json!({"ev":"tool_start", "session_id":session, "call_id":id, "name":"codemode"}),
                    serde_json::json!({"ev":"tool_receipts", "session_id":session, "call_id":id,
                        "codemode_status":"success", "codemode_calls":[
                            {"tool":"read", "status":"success", "duration_ms":1, "intent":"Read first"},
                            {"tool":"bash", "status":"running", "duration_ms":1, "intent":intent}
                        ]}),
                ] {
                    panel.apply(&serde_json::from_value(event).expect("event"), cx);
                }
                if id == "detached" {
                    let handoff = serde_json::json!({"ev":"tool_done", "session_id":session,
                        "call_id":id, "name":"codemode", "output":"Tool 'codemode' was moved to background by the user (task_id: t1)."});
                    panel.apply(&serde_json::from_value(handoff).expect("handoff"), cx);
                }
                panel.toggle_line(id, cx);
            }
        });
        vcx.run_until_parked();
        assert!(text(&panel, vcx).contains("↻ bash Foreground work"));
        panel.update(vcx, |panel, cx| {
            panel.apply(
                &jcode_sdk::ApiEvent::TurnStopped {
                    session_id: session,
                    reason: jcode_sdk::TurnStopReason::Interrupted,
                    message: "Stopped by the user".into(),
                    provider_stop_reason: None,
                },
                cx,
            );
        });
        vcx.run_until_parked();
        let copied = text(&panel, vcx);
        assert!(copied.contains("⊘ bash Foreground work"), "{copied}");
        assert!(copied.contains("↻ bash Detached work"), "{copied}");
        assert!(copied.contains("✓ read Read first"), "{copied}");
    }

    #[gpui::test]
    fn receipt_review_batch_shows_and_copies_the_wrapper_error(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = panel(cx, 900.);
        let session = panel.read_with(&*vcx, |panel, _| panel.session_id.clone());
        let error = "Batch failed after scheduling the first call";
        panel.update(vcx, |panel, cx| {
            panel.items.push(Item::Assistant("Before batch".into()));
            for event in [
                serde_json::json!({"ev":"tool_start", "session_id":session, "call_id":"batch", "name":"batch"}),
                serde_json::json!({"ev":"tool_done", "session_id":session, "call_id":"batch", "name":"batch",
                    "output":"", "error":error, "codemode_status":"error", "codemode_calls":[
                        {"tool":"bash", "status":"success", "duration_ms":1, "intent":"Print a result"}
                    ]}),
            ] {
                panel.apply(&serde_json::from_value(event).expect("event"), cx);
            }
            panel.items.push(Item::Assistant("After batch".into()));
            panel.toggle_line("batch", cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("operation-group-receipts").is_some());
        assert!(vcx.debug_bounds("codemode-error").is_some());
        let copied = crate::panel::selection_tests::drag_copy_between(
            vcx,
            "selectable-text-0-0",
            "selectable-text-2-0",
        );
        assert!(copied.contains(error), "copy: {copied:?}");
    }

    /// A collapsed Code Mode group shows chips without duplicating its intent.
    #[gpui::test]
    fn a_group_header_shows_chips_without_a_duplicate_intent(cx: &mut gpui::TestAppContext) {
        for width in [900., 420.] {
            let (panel, vcx) = panel(cx, width);
            panel.update(vcx, |panel, cx| {
                panel.load_history(
                    history(serde_json::json!([
                        {"role": "tool", "content": "solo", "tool": {"id": "solo", "name": "bash",
                            "input": {"intent": "Print solo", "command": "echo solo"}}},
                        wrapper("group", "Plan, run and read the notes, then compare every frame of the narrow window", serde_json::json!([
                            {"tool": "todo", "status": "success", "duration_ms": 3, "intent": "Add a task"},
                            {"tool": "bash", "status": "success", "duration_ms": 4, "intent": "Write notes"},
                            {"tool": "read", "status": "success", "duration_ms": 2, "intent": "Read notes"}
                        ]))
                    ])),
                    vec![],
                    cx,
                );
            });
            vcx.run_until_parked();
            let row = vcx.debug_bounds("tool-header").expect("single call row");
            let group = vcx.debug_bounds("tool-group-header").expect("group row");
            assert_eq!(group.size.height, row.size.height, "{width}");
            assert!(vcx.debug_bounds("codemode-rollup").is_some());
            assert!(vcx.debug_bounds("tool-group-count").is_none());
            assert!(vcx.debug_bounds("tool-group-title").is_none());
            let text = text(&panel, vcx);
            assert!(!text.contains("Plan, run and read the notes"), "{text}");
        }
    }

    /// D7: one inner call is a group like any other, with no call stack.
    #[gpui::test]
    fn one_inner_call_is_a_compact_group(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = panel(cx, 900.);
        panel.update(vcx, |panel, cx| {
            panel.load_history(
                history(serde_json::json!([wrapper("one", "Add one task", serde_json::json!([
                    {"tool": "todo", "status": "success", "duration_ms": 3, "intent": "Track it"}
                ]))])),
                vec![],
                cx,
            );
            panel.toggle_line("one", cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("tool-group-header").is_some());
        assert!(vcx.debug_bounds("codemode-call-1").is_some());
        assert!(vcx.debug_bounds("codemode-calls-toggle").is_none());
        assert!(vcx.debug_bounds("codemode-source").is_none());
        let text = text(&panel, vcx);
        assert!(text.contains("Add one task"), "{text}");
        assert!(!text.contains("1 call"), "{text}");
        assert!(vcx.debug_bounds("tool-group-count").is_none());
        assert!(text.contains("todo Track it"), "{text}");
    }

    /// A call that made no arguments and took no time says nothing a second
    /// time: its group header already names the tool.
    #[gpui::test]
    fn a_lone_todo_call_without_arguments_adds_no_row_to_its_group(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = panel(cx, 900.);
        panel.update(vcx, |panel, cx| {
            panel.load_history(
                history(serde_json::json!([wrapper(
                    "lone",
                    "List the tasks",
                    serde_json::json!([
                        {"tool": "todo", "status": "success", "duration_ms": 0}
                    ])
                )])),
                vec![],
                cx,
            );
            panel.toggle_line("lone", cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("codemode-chip").is_some());
        assert!(vcx.debug_bounds("codemode-call-1").is_none());
        assert!(vcx.debug_bounds("operation-group-receipts").is_none());
        assert!(vcx.debug_bounds("tool-group-count").is_none());
        assert!(vcx.debug_bounds("tool-duration").is_none());
        let text = text(&panel, vcx);
        for noise in ["{}", "1 call", "No additional details", "0s"] {
            assert!(!text.contains(noise), "{noise:?} in {text}");
        }
    }

    /// An empty argument summary is no summary, and a call that took under a
    /// second has no duration, in the header and in its rows.
    #[gpui::test]
    fn rows_show_no_empty_arguments_and_no_zero_durations(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = panel(cx, 900.);
        panel.update(vcx, |panel, cx| {
            panel.load_history(
                history(serde_json::json!([wrapper(
                    "quick",
                    "Check the list",
                    serde_json::json!([
                        {"tool": "todo", "status": "success", "duration_ms": 0},
                        {"tool": "bash", "status": "success", "duration_ms": 900, "intent": "Look"}
                    ])
                )])),
                vec![],
                cx,
            );
            panel.toggle_line("quick", cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("codemode-call-1").is_some());
        assert!(vcx.debug_bounds("codemode-call-2").is_some());
        let text = text(&panel, vcx);
        assert!(!text.contains("2 calls"), "{text}");
        assert!(!text.contains("{}"), "{text}");
        assert!(vcx.debug_bounds("tool-duration").is_none());

        let (panel, vcx) = self::panel(cx, 900.);
        panel.update(vcx, |panel, cx| {
            panel.load_history(
                history(serde_json::json!([wrapper("slow", "Wait", serde_json::json!([
                    {"tool": "bash", "status": "success", "duration_ms": 2500, "intent": "Sleep"}
                ]))])),
                vec![],
                cx,
            );
            panel.toggle_line("slow", cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("tool-duration").is_some());
    }

    /// An opened disclosure carries its label once, and its text ends where the
    /// text ends.
    #[gpui::test]
    fn an_opened_disclosure_does_not_repeat_its_label(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = panel(cx, 900.);
        panel.update(vcx, |panel, cx| {
            panel.load_history(
                history(serde_json::json!([wrapper("fold", "Count", serde_json::json!([
                    {"tool": "bash", "status": "success", "duration_ms": 1500, "intent": "Count"}
                ]))])),
                vec![],
                cx,
            );
            panel.toggle_line("fold", cx);
            panel.toggle_line("codemode-result:fold", cx);
            panel.toggle_line("codemode-source:fold", cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("codemode-result-toggle").is_some());
        assert!(vcx.debug_bounds("codemode-source-toggle").is_some());
        assert!(vcx.debug_bounds("codemode-result").is_some());
        assert!(vcx.debug_bounds("codemode-source").is_some());
        assert!(vcx.debug_bounds("codemode-section-heading").is_none());
    }

    #[gpui::test]
    fn a_subsecond_duration_is_not_rendered(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = panel(cx, 900.);
        panel.update(vcx, |panel, cx| {
            panel.load_history(
                history(serde_json::json!([wrapper(
                    "quick",
                    "Check",
                    serde_json::json!([
                        {"tool": "bash", "status": "success", "duration_ms": 900}
                    ])
                )])),
                vec![],
                cx,
            );
            panel.toggle_line("quick", cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("tool-duration").is_none());
    }

    #[gpui::test]
    fn an_empty_call_detail_has_no_placeholder(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = panel(cx, 900.);
        panel.update(vcx, |panel, cx| {
            panel.load_history(
                history(serde_json::json!([wrapper(
                    "empty",
                    "Check",
                    serde_json::json!([
                        {"tool": "todo", "status": "success", "duration_ms": 0},
                        {"tool": "bash", "status": "success", "duration_ms": 0}
                    ])
                )])),
                vec![],
                cx,
            );
            panel.toggle_line("empty", cx);
            panel.toggle_line("codemode-call:empty:0", cx);
        });
        vcx.run_until_parked();
        assert!(!text(&panel, vcx).contains("No additional details"));
    }

    #[gpui::test]
    fn trailing_result_newlines_add_no_blank_rows(cx: &mut gpui::TestAppContext) {
        let mut heights = Vec::new();
        for content in ["result:\ndone", "result:\ndone\n\n"] {
            let (panel, vcx) = panel(cx, 900.);
            let mut row = wrapper(
                "result",
                "Check",
                serde_json::json!([
                    {"tool": "bash", "status": "success", "duration_ms": 1500}
                ]),
            );
            row["content"] = content.into();
            panel.update(vcx, |panel, cx| {
                panel.load_history(history(serde_json::json!([row])), vec![], cx);
                panel.toggle_line("result", cx);
                panel.toggle_line("codemode-result:result", cx);
            });
            vcx.run_until_parked();
            heights.push(
                vcx.debug_bounds("codemode-result")
                    .expect("result")
                    .size
                    .height,
            );
        }
        assert_eq!(heights[0], heights[1]);
    }

    /// A script stored on one line is read as statements.
    #[gpui::test]
    fn a_one_line_source_is_shown_broken_into_statements(cx: &mut gpui::TestAppContext) {
        let one_line = "const a = 1; const b = 2; const c = 3; return a + b + c;";
        let mut heights = Vec::new();
        for code in ["return 1;", one_line] {
            let (panel, vcx) = panel(cx, 900.);
            let mut row = wrapper(
                "src",
                "Add",
                serde_json::json!([{"tool": "bash", "status": "success", "duration_ms": 1500, "intent": "Add"}]),
            );
            row["tool"]["input"]["code"] = code.into();
            panel.update(vcx, |panel, cx| {
                panel.load_history(history(serde_json::json!([row])), vec![], cx);
                panel.toggle_line("src", cx);
                panel.toggle_line("codemode-source:src", cx);
            });
            vcx.run_until_parked();
            heights.push(
                vcx.debug_bounds("codemode-source")
                    .expect("source")
                    .size
                    .height,
            );
        }
        assert!(
            heights[1] - heights[0] >= gpui::px(3. * 12.5),
            "four statements take more lines than one: {heights:?}"
        );
    }

    /// D4: the fixture is what core records, and from it each inner call is
    /// titled as the same call made directly.
    #[gpui::test]
    fn recorded_inner_calls_are_titled_by_their_own_intent(cx: &mut gpui::TestAppContext) {
        let recorded = super::fixture_row("call_cm3");
        let calls = &recorded
            .tool
            .as_ref()
            .unwrap()
            .codemode
            .as_ref()
            .unwrap()
            .calls;
        assert!(
            calls
                .iter()
                .all(|call| call.intent.is_some() && call.started_at_ms.is_some())
        );
        let (panel, vcx) = panel(cx, 900.);
        panel.update(vcx, |panel, cx| {
            panel.load_history(vec![recorded], vec![], cx);
            let id = panel
                .items
                .iter()
                .find_map(|item| match item {
                    super::super::Item::Tool { call_id, .. } => Some(call_id.clone()),
                    _ => None,
                })
                .unwrap();
            panel.toggle_line(&id, cx);
        });
        vcx.run_until_parked();
        let text = text(&panel, vcx);
        for title in [
            "todo Add a verification task",
            "bash Write the notes file",
            "read Read the notes",
        ] {
            assert!(text.contains(title), "{title} missing from {text}");
        }
    }

    /// In a narrow window no inner call keeps its metrics, the swarm row too,
    /// so every title starts and ends in the same columns.
    #[gpui::test]
    fn narrow_inner_calls_all_give_their_metrics_to_titles(cx: &mut gpui::TestAppContext) {
        let recorded = super::fixture_row("call_spawn");
        let id = recorded.tool.as_ref().unwrap().id.clone();
        let (panel, vcx) = panel(cx, 420.);
        panel.update(vcx, |panel, cx| {
            panel.load_history(vec![recorded], vec![], cx);
            panel.toggle_line(&id, cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("swarm-action").is_some());
        assert!(vcx.debug_bounds("codemode-call-3").is_some());
        assert!(vcx.debug_bounds("tool-duration").is_none());
    }

    /// D4: an inner call is titled as the same call made directly.
    #[gpui::test]
    fn inner_calls_are_titled_like_direct_calls(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = panel(cx, 900.);
        panel.update(vcx, |panel, cx| {
            panel.load_history(
                history(serde_json::json!([wrapper("titled", "Run checks", serde_json::json!([
                    {"tool": "bash", "status": "success", "duration_ms": 3, "intent": "Write the notes file",
                     "subject": {"key": "command", "value": "printf a > notes.txt"}, "preview": "printf"},
                    {"tool": "read", "status": "success", "duration_ms": 3,
                     "subject": {"key": "file_path", "value": "notes.txt"}},
                    {"tool": "bash", "status": "success", "duration_ms": 3, "preview": "echo"}
                ]))])),
                vec![],
                cx,
            );
            panel.toggle_line("titled", cx);
        });
        vcx.run_until_parked();
        let text = text(&panel, vcx);
        for title in ["bash Write the notes file", "read notes.txt", "bash echo"] {
            assert!(text.contains(title), "{title} missing from {text}");
        }
    }

    /// D8: inner calls show as they start, stay after the call moves to the
    /// background, and settle when it completes. A late snapshot does not undo
    /// the final result.
    #[gpui::test]
    fn inner_calls_show_while_running_and_after_backgrounding(cx: &mut gpui::TestAppContext) {
        let (panel, vcx) = panel(cx, 900.);
        let session = panel.read_with(&*vcx, |panel, _| panel.session_id.clone());
        let event = |value: serde_json::Value| -> jcode_sdk::ApiEvent {
            let mut value = value;
            value["session_id"] = session.clone().into();
            serde_json::from_value(value).expect("event")
        };
        let snapshot = |statuses: &[&str]| {
            let calls: Vec<_> = statuses
                .iter()
                .enumerate()
                .map(|(n, status)| {
                    serde_json::json!({"tool": "bash", "status": status,
                    "duration_ms": 5, "intent": format!("Step {}", n + 1)})
                })
                .collect();
            event(serde_json::json!({"ev": "tool_receipts", "call_id": "slow",
                "codemode_status": "success", "codemode_calls": calls}))
        };
        panel.update(vcx, |panel, cx| {
            panel.items.push(Item::Assistant("Before receipts".into()));
            panel.apply(
                &event(
                    serde_json::json!({"ev": "tool_start", "call_id": "slow", "name": "codemode"}),
                ),
                cx,
            );
            panel.apply(
                &event(
                    serde_json::json!({"ev": "tool_input_delta", "call_id": "slow",
                "delta": "{\"intent\":\"Run a slow command\",\"code\":\"x\"}"}),
                ),
                cx,
            );
            panel.apply(
                &event(
                    serde_json::json!({"ev": "tool_exec", "call_id": "slow", "name": "codemode"}),
                ),
                cx,
            );
            panel.apply(&snapshot(&["running"]), cx);
            panel.toggle_line("slow", cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("tool-group-header").is_some());
        assert!(vcx.debug_bounds("codemode-call-1").is_some());
        let text = text(&panel, vcx);
        assert!(text.contains("Run a slow command"), "{text}");
        assert!(!text.contains("1 call"), "{text}");

        panel.update(vcx, |panel, cx| {
            panel.apply(&snapshot(&["success", "running"]), cx);
            panel.apply(&event(serde_json::json!({"ev": "tool_done", "call_id": "slow", "name": "codemode",
                "output": "Tool 'codemode' was moved to background automatically after 15 seconds (task_id: t1)."})), cx);
            panel.items.push(Item::Assistant("After receipts".into()));
        });
        let copy = |vcx: &mut gpui::VisualTestContext| {
            crate::panel::selection_tests::drag_copy_between(
                vcx,
                "selectable-text-0-0",
                "selectable-text-2-0",
            )
        };
        assert!(!copy(vcx).contains("Step 3"));
        panel.update(vcx, |panel, cx| {
            panel.apply(&snapshot(&["success", "success", "running"]), cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("codemode-call-3").is_some());
        assert!(vcx.debug_bounds("tool-icon-running").is_some());
        assert!(
            copy(vcx).contains("↻ bash Step 3"),
            "running receipt must be copyable"
        );

        panel.update(vcx, |panel, cx| {
            panel.apply(&snapshot(&["success", "success", "success"]), cx);
            panel.apply(&snapshot(&["success", "running"]), cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("codemode-call-3").is_some());
        assert!(vcx.debug_bounds("tool-icon-running").is_none());
        let settled = copy(vcx);
        assert!(
            settled.contains("✓ bash Step 3"),
            "settled copy: {settled:?}"
        );
        assert!(
            !settled.contains("↻ bash Step 3"),
            "stale copy: {settled:?}"
        );
    }

    #[gpui::test]
    fn consecutive_reads_keep_separate_transcript_rows(cx: &mut gpui::TestAppContext) {
        let (workspace, vcx) = cx.add_window_view(|_, cx| {
            let mut workspace =
                crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
            workspace.push_test_panel("tool-group", cx);
            workspace
        });
        let panel = workspace.read_with(vcx, |w, _| w.test_panel(0).unwrap());
        panel.update(vcx, |panel, _| {
            let read = |id: &str| Item::Tool {
                call_id: id.into(),
                name: "read".into(),
                input: format!(r#"{{"file_path":"{id}.rs"}}"#),
                output: "contents".into(),
                done: true,
                error: None,
                ask: None,
            };
            *panel.items = vec![
                read("one"),
                read("two"),
                Item::Assistant("Checking the other file.".into()),
                read("three"),
            ];
            let rows = panel.transcript_render_rows();
            assert_eq!(
                rows.iter().map(|row| row.index).collect::<Vec<_>>(),
                [0, 1, 2, 3]
            );
        });
    }
}

fn repeat_name(item: &Item) -> Option<&str> {
    let Item::Tool {
        name, ask: None, ..
    } = item
    else {
        return None;
    };
    let name = name.trim_start_matches("functions.");
    (!matches!(
        name,
        "ask" | "memory" | "todo" | "batch" | "codemode" | "exec"
    ))
    .then_some(name)
}

pub(super) fn collect(rows: &mut Vec<TranscriptRenderRow>, items: &Transcript) {
    rows.dedup_by(|next, previous| {
        let TranscriptRowSource::Settled(next) = next.source else {
            return false;
        };
        let (first, end) = match &previous.source {
            TranscriptRowSource::Settled(first) => (*first, first + 1),
            TranscriptRowSource::Group(group) => (group.header(), group.children.end),
            TranscriptRowSource::Owned(_) => return false,
        };
        if next != end
            || repeat_name(&items[first]).is_none_or(|name| repeat_name(&items[next]) != Some(name))
        {
            return false;
        }
        match &mut previous.source {
            TranscriptRowSource::Group(group) => group.children.end += 1,
            _ => {
                previous.source = TranscriptRowSource::Group(Box::new(ToolGroup {
                    children: first..next + 1,
                }))
            }
        }
        true
    });
}

#[derive(Default)]
struct Aggregate {
    failed: usize,
    /// For a `codemode` or `batch` group, whether the call itself failed.
    /// Its badge reports the call, as a single row would; failed inner calls
    /// it caught are counted beside it. Repeated calls have no wrapper.
    wrapper_failed: Option<bool>,
    running: bool,
    arguments: Option<usize>,
    result: Option<usize>,
    elapsed: Option<Duration>,
    /// Unix milliseconds the first grouped call started, for the time of day.
    started_at: Option<i64>,
}

impl Aggregate {
    fn status(&self) -> Status {
        if self.running {
            Status::Running
        } else if self.wrapper_failed.unwrap_or(self.failed > 0) {
            Status::Failed
        } else {
            Status::Succeeded
        }
    }
}

impl ToolGroup {
    fn label(&self, items: &Transcript) -> String {
        format!(
            "{} ×{}",
            repeat_name(&items[self.header()]).unwrap_or("tool"),
            self.children.len()
        )
    }

    pub(super) fn key(&self, items: &Transcript) -> String {
        let Item::Tool { call_id, .. } = &items[self.header()] else {
            unreachable!("group header is a tool")
        };
        format!("tool-group:{call_id}")
    }

    pub(super) fn selection_header(
        &self,
        items: &Transcript,
    ) -> (String, (SharedString, SharedString)) {
        let key = self.key(items);
        let segment = (group_label_key(&key).into(), self.label(items).into());
        (key, segment)
    }
}

fn group_label_key(key: &str) -> String {
    format!("tool-group-label:{key}")
}

/// A wrapper call's title, its own intent as the plain row showed it, and
/// how many calls it made. One call is the common case and goes unsaid.
fn wrapper_title(name: &str, input: &str, summary: &CodemodeSummary) -> (String, Option<String>) {
    let count = summary.calls.len().saturating_add(summary.calls_omitted);
    (
        super::tool_row_summary(name, input),
        (count > 1).then(|| format!("{count} calls")),
    )
}

pub(super) fn wrapper_selection_header(
    call_id: &str,
    name: &str,
    input: &str,
    summary: &CodemodeSummary,
) -> (String, String) {
    let label = if super::classify::is_codemode(name) {
        summary
            .calls
            .iter()
            .take(3)
            .map(super::codemode_card::tool_name)
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        match wrapper_title(name, input, summary) {
            (title, None) => title,
            (title, Some(count)) if title.is_empty() => count,
            (title, Some(count)) => format!("{title} · {count}"),
        }
    };
    (group_label_key(call_id), label)
}

impl Panel {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_wrapper_tool_group(
        &self,
        index: usize,
        item: &Item,
        summary: &CodemodeSummary,
        display: &crate::config::DisplayConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Item::Tool {
            call_id,
            name,
            input,
            output,
            error,
            done,
            ..
        } = item
        else {
            return div().into_any_element();
        };
        let normalized = if super::classify::is_codemode(name) {
            "codemode"
        } else {
            "batch"
        };
        let (args, result) =
            super::labels::tool_row_cost_parts(self.model.as_deref(), name, input, output);
        let aggregate = Aggregate {
            failed: summary
                .calls
                .iter()
                .filter(|call| {
                    matches!(
                        super::codemode_card::receipt_status(call),
                        Status::Failed | Status::Cancelled
                    )
                })
                .count(),
            wrapper_failed: Some(
                *done
                    && matches!(
                        super::codemode_card::tool_status(
                            name,
                            true,
                            error.as_deref(),
                            output,
                            Some(summary)
                        ),
                        Status::Failed | Status::Cancelled
                    ),
            ),
            running: !*done
                || summary
                    .calls
                    .iter()
                    .any(|call| super::codemode_card::receipt_status(call) == Status::Running),
            arguments: args,
            result: done.then_some(result),
            elapsed: (summary.calls_omitted == 0).then(|| {
                summary.calls.iter().fold(Duration::ZERO, |total, call| {
                    total.saturating_add(Duration::from_millis(call.duration_ms))
                })
            }),
            started_at: self
                .tool_wall_times
                .get(call_id)
                .and_then(|(start, finish)| start.or(*finish)),
        };
        let expanded = self.expanded_regions.contains(call_id);
        let (title, count) = wrapper_title(
            normalized,
            if display.screenshot_mode { "" } else { input },
            summary,
        );
        // A narrow window truncates the intent; the count stays beside it.
        let (title, count) = match count {
            Some(count) if title.is_empty() => (count, None),
            count => (title, count.map(|count| format!("· {count}"))),
        };
        let header = self.tool_group_header(
            normalized,
            call_id.clone(),
            title,
            count,
            &aggregate,
            (normalized == "codemode").then_some(summary),
            expanded,
            display.screenshot_mode,
            window,
            cx,
        );
        let mut view = div()
            .w_full()
            .min_w_0()
            .flex_none()
            .flex_col()
            .child(header);
        if expanded && !display.screenshot_mode {
            let details = if normalized == "codemode" {
                self.render_codemode_detail(
                    index,
                    call_id,
                    input,
                    output,
                    error.as_deref(),
                    Some(summary),
                    window,
                    cx,
                )
            } else {
                self.render_batch_group_detail(
                    index,
                    call_id,
                    output,
                    error.as_deref(),
                    summary,
                    window,
                    cx,
                )
            };
            view = view.child(div().pl_3().child(details));
        }
        view.into_any_element()
    }

    pub(super) fn render_repeated_tool_group(
        &self,
        group: &ToolGroup,
        display: &crate::config::DisplayConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
        mut render_child: impl FnMut(usize, &mut Window, &mut Context<Self>) -> AnyElement,
    ) -> AnyElement {
        let label = group.label(&self.items);
        let key = group.key(&self.items);
        let expanded = self.expanded_regions.contains(&key);
        let name = repeat_name(&self.items[group.header()]).unwrap_or("tool");
        let mut aggregate = Aggregate {
            arguments: Some(0),
            result: Some(0),
            elapsed: Some(Duration::ZERO),
            ..Aggregate::default()
        };
        for index in group.children.clone() {
            let Item::Tool {
                call_id,
                name,
                input,
                output,
                error,
                done,
                ..
            } = &self.items[index]
            else {
                continue;
            };
            let status =
                super::codemode_card::tool_status(name, *done, error.as_deref(), output, None);
            aggregate.failed += usize::from(matches!(status, Status::Failed | Status::Cancelled));
            aggregate.running |= status == Status::Running;
            let (args, result) =
                super::labels::tool_row_cost_parts(self.model.as_deref(), name, input, output);
            aggregate.arguments = aggregate
                .arguments
                .zip(args)
                .map(|(total, count)| total.saturating_add(count));
            aggregate.result = aggregate.result.map(|total| total.saturating_add(result));
            aggregate.elapsed = aggregate
                .elapsed
                .zip(self.tool_durations.get(call_id).copied())
                .map(|(total, elapsed)| total.saturating_add(elapsed));
            aggregate.started_at = aggregate.started_at.or_else(|| {
                self.tool_wall_times
                    .get(call_id)
                    .and_then(|(start, finish)| start.or(*finish))
            });
        }
        let header = self.tool_group_header(
            name,
            key,
            label,
            None,
            &aggregate,
            None,
            expanded,
            display.screenshot_mode,
            window,
            cx,
        );
        let mut view = div()
            .w_full()
            .min_w_0()
            .flex_none()
            .flex_col()
            .child(header);
        if expanded {
            let mut children = div().pl_3().min_w_0().flex().flex_col();
            for index in group.children.clone() {
                children = children.child(render_child(index, window, cx));
            }
            view = view.child(children);
        }
        view.into_any_element()
    }

    /// A group's header is a tool row: the same pill, title weight, metadata
    /// and metrics as the row of a single call, so a group is exactly as tall
    /// as the row it replaces. The chevron says it opens.
    #[allow(clippy::too_many_arguments)]
    fn tool_group_header(
        &self,
        name: &str,
        key: String,
        label: String,
        count: Option<String>,
        aggregate: &Aggregate,
        receipts: Option<&CodemodeSummary>,
        expanded: bool,
        screenshot_mode: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = crate::theme::Theme::global();
        let status = aggregate.status();
        let wide = window.viewport_size().width >= px(500.);
        let id = SharedString::from(key.clone());
        let selector = format!("operation-group:{key}");
        let focus = self
            .swarm_row_focus
            .borrow_mut()
            .entry(selector.clone())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        let click_focus = focus.clone();
        let arrow = key.clone();
        let mut header = crate::keyboard::tracked_button(div().id(id), &focus)
            .debug_selector(|| "tool-group-header".into())
            .relative()
            .children(crate::fixture_control_targets::marker(
                || selector.into(),
                || Some(self.session_id.clone()),
            ))
            .aria_expanded(expanded)
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_1()
            .py(px(2.0))
            .text_size(px(14.0))
            .line_height(px(18.0))
            .cursor_pointer()
            .on_key_down(cx.listener(move |panel, event: &KeyDownEvent, window, cx| {
                let open = panel.expanded_regions.contains(&arrow);
                match event.keystroke.key.as_str() {
                    "right" if !open => panel.toggle_line(&arrow, cx),
                    "left" if open => panel.toggle_line(&arrow, cx),
                    "left" | "right" => {}
                    _ => return,
                }
                window.prevent_default();
                cx.stop_propagation();
            }))
            .on_click(cx.listener(move |panel, _, window, cx| {
                click_focus.focus(window, cx);
                panel.toggle_line(&key, cx);
                cx.stop_propagation();
            }))
            .when(receipts.is_none() || screenshot_mode, |header| {
                header.child(tool_icon::row_badge(name, status))
            })
            .when(receipts.is_none(), |header| {
                header.child(
                    // The title takes what the row has left and truncates; the
                    // count right after it never does.
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.TOOL_TEXT)
                        .child(
                            div()
                                .debug_selector(|| "tool-group-title".into())
                                .min_w_0()
                                .truncate()
                                .child(label),
                        )
                        .children(count.map(|count| {
                            div()
                                .debug_selector(|| "tool-group-count".into())
                                .flex_none()
                                .text_size(px(11.))
                                .font_weight(FontWeight::NORMAL)
                                .text_color(theme.TEXT_FAINT)
                                .child(count)
                        })),
                )
            });
        if aggregate.failed > 0 {
            header = header.child(
                div()
                    .debug_selector(|| "tool-group-failure".into())
                    .flex_none()
                    .text_color(theme.ERROR)
                    .text_size(px(11.))
                    .child(format!("{} failed", aggregate.failed)),
            );
        }
        if !screenshot_mode && let Some(receipts) = receipts {
            header = header.children(super::codemode_card::render_rollup(receipts));
        }
        if wide && !screenshot_mode && receipts.is_none() {
            let tokens = super::labels::format_tool_cost(aggregate.arguments, aggregate.result);
            let elapsed = aggregate.elapsed.and_then(super::settled_elapsed);
            let clock = (elapsed.is_some() || aggregate.started_at.is_some()).then(|| {
                super::compact_clock()
                    .gap_2()
                    .children(elapsed.map(|elapsed| {
                        div()
                            .debug_selector(|| "tool-duration".into())
                            .child(elapsed)
                    }))
                    .children(
                        aggregate
                            .started_at
                            .and_then(super::tool_clock_label)
                            .map(super::tool_wall_clock),
                    )
                    .into_any_element()
            });
            header = header.child(
                div()
                    .id("tool-group-stats")
                    .debug_selector(|| "tool-group-stats".into())
                    .tooltip(crate::components::Tooltip::text(if super::codemode_card::captures_receipts(name) {
                        "Wrapper arguments / result tokens. Duration sums the recorded child calls."
                    } else {
                        "Total arguments / result tokens and duration for the grouped calls."
                    }).builder())
                    .flex_none()
                    .children(super::compact_tool_metadata(
                        tokens.map(|tokens| {
                            div()
                                .debug_selector(|| "tool-output-size".into())
                                .text_size(px(11.))
                                .text_color(theme.TEXT_FAINT)
                                .child(tokens)
                                .into_any_element()
                        }),
                        clock,
                    )),
            );
        }
        header.into_any_element()
    }
}
