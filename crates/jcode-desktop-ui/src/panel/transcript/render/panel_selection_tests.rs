use super::*;

#[gpui::test]
fn transcript_drag_highlights_and_copies_text(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new(
            "selection-test".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        *panel.items = vec![Item::Assistant("Select this transcript text".into())];
        panel
    });
    vcx.run_until_parked();
    let bounds = vcx.debug_bounds("selectable-text-0-0").unwrap();
    let start = point(bounds.left() + px(1.), bounds.center().y);
    let end = point(bounds.right() + px(20.), bounds.center().y);
    vcx.simulate_event(gpui::MouseDownEvent {
        button: gpui::MouseButton::Left,
        position: start,
        modifiers: gpui::Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
    vcx.run_until_parked();
    vcx.simulate_event(gpui::MouseMoveEvent {
        position: end,
        pressed_button: Some(gpui::MouseButton::Left),
        modifiers: gpui::Modifiers::default(),
    });
    vcx.run_until_parked();
    panel.read_with(vcx, |panel, cx| {
        assert!(
            panel
                .transcript_selection
                .read(cx)
                .highlight("0-0", 26)
                .is_some(),
            "drag must paint a text highlight"
        );
    });
    vcx.simulate_event(gpui::MouseUpEvent {
        button: gpui::MouseButton::Left,
        position: end,
        modifiers: gpui::Modifiers::default(),
        click_count: 1,
    });
    vcx.simulate_keystrokes("ctrl-c");
    let copied = vcx
        .update(|_, cx| cx.read_from_clipboard())
        .and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("Select this transcript text"));
}

#[gpui::test]
fn tab_from_selected_transcript_text_reaches_the_first_tool(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new(
            "selection-tab".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        panel.clean_chat_override = Some(false);
        *panel.items = vec![
            Item::Assistant("Select this paragraph".into()),
            Item::Tool {
                call_id: "call".into(),
                name: "bash".into(),
                input: r#"{"command":"printf hello"}"#.into(),
                output: "hello".into(),
                done: true,
                error: None,
                ask: None,
            },
            Item::Assistant("A later paragraph".into()),
        ];
        panel
    });
    assert_eq!(
        drag_copy(vcx, "selectable-text-0-0"),
        "Select this paragraph"
    );
    vcx.update(|window, cx| window.focus_next(cx));
    vcx.simulate_keystrokes("enter");
    panel.read_with(vcx, |panel, _| {
        assert!(panel.expanded_regions.contains("call"))
    });
}

#[gpui::test]
fn transcript_selection_stops_after_release_outside_panel(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new(
            "selection-release".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        *panel.items = vec![Item::Assistant("Select this transcript text".into())];
        panel
    });
    vcx.run_until_parked();
    let bounds = vcx.debug_bounds("selectable-text-0-0").unwrap();
    for release_delivered in [true, false] {
        let start = point(bounds.left() + px(1.), bounds.center().y);
        let end = point(bounds.right() + px(20.), bounds.center().y);
        vcx.simulate_event(gpui::MouseDownEvent {
            button: gpui::MouseButton::Left,
            position: start,
            modifiers: gpui::Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        });
        vcx.simulate_event(gpui::MouseMoveEvent {
            position: end,
            pressed_button: Some(gpui::MouseButton::Left),
            modifiers: gpui::Modifiers::default(),
        });
        if release_delivered {
            vcx.simulate_event(gpui::MouseUpEvent {
                button: gpui::MouseButton::Left,
                position: point(px(-10.), px(-10.)),
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
            });
        }
        // No button held: neither a delivered nor a missed mouse-up may leave
        // a sticky selection that changes when merely hovering the transcript.
        vcx.simulate_event(gpui::MouseMoveEvent {
            position: start,
            pressed_button: None,
            modifiers: gpui::Modifiers::default(),
        });
        vcx.run_until_parked();
        panel.update(vcx, |panel, cx| {
            panel
                .transcript_selection
                .update(cx, |selection, cx| selection.copy(cx))
        });
        let copied = vcx
            .update(|_, cx| cx.read_from_clipboard())
            .and_then(|item| item.text());
        assert_eq!(
            copied.as_deref(),
            Some("Select this transcript text"),
            "release delivered: {release_delivered}"
        );
    }
}

fn drag_copy(vcx: &mut gpui::VisualTestContext, key: &'static str) -> String {
    drag_copy_between(vcx, key, key)
}

#[gpui::test]
fn answered_decision_question_and_answer_are_selectable(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (_, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new(
            "decision-selection".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        *panel.items = vec![Item::Tool {
            call_id: "decision".into(),
            name: "ask".into(),
            input:
                r#"{"questions":[{"question":"Which database?","options":[{"label":"Postgres"}]}]}"#
                    .into(),
            output: "User answers:\n1. Which database? -> Postgres (comment: reliable)".into(),
            done: true,
            error: None,
            ask: ask::resolve_record(
                "ask",
                None,
                "User answers:\n1. Which database? -> Postgres (comment: reliable)",
            ),
        }];
        panel
    });
    assert_eq!(
        drag_copy(vcx, "selectable-text-decision-question-0-0"),
        "Which database?"
    );
    assert_eq!(
        drag_copy(vcx, "selectable-text-decision-answer-0-0"),
        "✓ Postgres\nUser comment: reliable"
    );
}

#[gpui::test]
fn transcript_copy_uses_answer_after_an_open_ask_settles(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new(
            "settled-ask-selection".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        *panel.items = vec![
            Item::Assistant("Before the decision".into()),
            Item::Tool {
                call_id: "open".into(),
                name: "ask".into(),
                input: r#"{"action":"open","questions":[{"question":"Which database?","options":[{"label":"Postgres"}]}]}"#.into(),
                output: r#"{"request_id":"open","revision":0}"#.into(),
                done: true,
                error: None,
                ask: None,
            },
            Item::Assistant("After the decision".into()),
        ];
        panel
    });
    let copy = |vcx: &mut gpui::VisualTestContext| {
        drag_copy_between(vcx, "selectable-text-0-0", "selectable-text-2-0")
    };
    assert!(copy(vcx).contains("Waiting for you"));
    let event = serde_json::from_value(serde_json::json!({
        "ev": "ask_settled",
        "session_id": "settled-ask-selection",
        "tool_call_id": "open",
        "record": jcode_session_types::AskRecord::new(
            serde_json::from_value(serde_json::json!([
                {"question":"Which database?","options":[{"label":"Postgres"}]}
            ])).unwrap(),
            serde_json::from_value(serde_json::json!({
                "answers": [{"selected": ["Postgres"]}]
            })).unwrap(),
        ),
    }))
    .unwrap();
    panel.update(vcx, |panel, cx| {
        panel.apply(&event, cx);
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("decision-answer-✓ Postgres").is_some());
    let copied = copy(vcx);
    assert!(copied.contains("✓ Postgres"), "copied: {copied:?}");
    assert!(!copied.contains("Waiting for you"), "copied: {copied:?}");
}

struct MemorySelectionFixture {
    panel: gpui::Entity<Panel>,
    display: crate::config::DisplayConfig,
}

impl gpui::Render for MemorySelectionFixture {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        self.panel.update(cx, |panel, cx| {
            let selection = panel.transcript_selection.clone();
            let transcript = panel.transcript_render_rows_with_display(&self.display);
            if let Some(document) = panel.transcript_text_document.sync_with_display(
                &panel.items,
                &transcript,
                &panel.expanded_regions,
                &self.display,
                &panel.codemode_summaries,
                &panel.memory_displays,
            ) {
                selection.update(cx, |selection, _| selection.set_document(document));
            }
            let rows = panel.items.iter().enumerate().map(|(index, item)| {
                panel.draw_item(index, item, &self.display, false, px(0.), window, cx)
            });
            div()
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .child(text_selection::surface(selection, None))
                .children(rows)
        })
    }
}

#[gpui::test]
fn transcript_copy_across_memory_calls_obeys_screenshot_mode(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (fixture, vcx) = cx.add_window_view(|_, cx| MemorySelectionFixture {
        panel: cx.new(|cx| {
            let mut panel = Panel::new(
                "memory-selection".into(),
                None,
                None,
                crate::harness::spawn_inert(),
                cx,
            );
            let memory = |id: &str, input: &str, output: &str| Item::Tool {
                call_id: id.into(),
                name: "memory".into(),
                input: input.into(),
                output: output.into(),
                done: true,
                error: None,
                ask: None,
            };
            *panel.items = vec![
                Item::Assistant("Before memory".into()),
                memory(
                    "save",
                    r#"{"action":"remember","content":"private saved note"}"#,
                    "Remembered.",
                ),
                memory(
                    "recall",
                    r#"{"action":"recall","query":"private recalled note"}"#,
                    "- [fact] private recalled note",
                ),
                Item::Assistant("After memory".into()),
            ];
            let display = |value| Box::new(serde_json::from_value(value).unwrap());
            panel.memory_displays.insert(
                "save".into(),
                display(serde_json::json!({"action": "saved", "items": [{
                    "category": "preference",
                    "content": "private saved note: **Never** skip `clippy`, read [the docs](https://example.com/docs)"
                }]})),
            );
            panel.memory_displays.insert(
                "recall".into(),
                display(serde_json::json!({"action": "recalled", "items": [{
                    "category": "fact", "content": "private recalled note"
                }]})),
            );
            panel
                .expanded_regions
                .extend(["save".into(), "recall".into()]);
            panel
        }),
        display: crate::config::DisplayConfig::default(),
    });
    for screenshot_mode in [false, true, false] {
        fixture.update(vcx, |fixture, cx| {
            fixture.display.screenshot_mode = screenshot_mode;
            cx.notify();
        });
        let copied = drag_copy_between(vcx, "selectable-text-0-0", "selectable-text-3-0");
        assert!(vcx.debug_bounds("memory-save-card").is_some());
        assert!(vcx.debug_bounds("memory-recall-card").is_some());
        assert!(copied.starts_with("Before memory\n"), "{copied:?}");
        assert!(copied.ends_with("\nAfter memory"), "{copied:?}");
        for private in ["private saved note", "private recalled note"] {
            assert_eq!(copied.contains(private), !screenshot_mode, "{copied:?}");
        }
        // Memory text is Markdown: the clipboard gets what the card shows.
        assert_eq!(
            copied.contains("Never skip clippy, read the docs"),
            !screenshot_mode,
            "{copied:?}"
        );
        for markup in ["**", "`", "](", "https://example.com"] {
            assert!(!copied.contains(markup), "{markup} in {copied:?}");
        }
    }
    // The output can arrive before the tool is marked done. Completion alone
    // must switch both the row and document to the specialised card.
    for is_done in [false, true] {
        fixture.update(vcx, |fixture, cx| {
            fixture.panel.update(cx, |panel, _| {
                let Item::Tool { done, .. } = &mut panel.items[1] else {
                    panic!("expected a memory call");
                };
                *done = is_done;
            });
            cx.notify();
        });
        let copied = drag_copy_between(vcx, "selectable-text-0-0", "selectable-text-3-0");
        assert_eq!(vcx.debug_bounds("memory-save-card").is_some(), is_done);
        assert_eq!(copied.contains("\nSaved\n"), is_done, "{copied:?}");
    }
}

pub(super) fn drag_copy_between(
    vcx: &mut gpui::VisualTestContext,
    first: &'static str,
    last: &'static str,
) -> String {
    vcx.run_until_parked();
    let first = vcx.debug_bounds(first).unwrap();
    let last = vcx.debug_bounds(last).unwrap();
    let start = point(first.left() + px(1.), first.top() + px(2.));
    let end = point(last.right() + px(20.), last.bottom() - px(2.));
    vcx.simulate_event(gpui::MouseDownEvent {
        button: gpui::MouseButton::Left,
        position: start,
        modifiers: gpui::Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_event(gpui::MouseMoveEvent {
        position: end,
        pressed_button: Some(gpui::MouseButton::Left),
        modifiers: gpui::Modifiers::default(),
    });
    vcx.simulate_event(gpui::MouseUpEvent {
        button: gpui::MouseButton::Left,
        position: end,
        modifiers: gpui::Modifiers::default(),
        click_count: 1,
    });
    vcx.run_until_parked();
    vcx.simulate_keystrokes("ctrl-c");
    vcx.update(|_, cx| cx.read_from_clipboard())
        .and_then(|item| item.text())
        .unwrap()
}

#[gpui::test]
fn tool_text_drag_copies_summary_output_and_error(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let input = r#"{"command":"printf βeta"}"#;
    let output = "βeta\nFinished";
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new(
            "tool-selection".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        *panel.items = vec![Item::Tool {
            call_id: "call".into(),
            name: "bash".into(),
            input: input.into(),
            output: output.into(),
            done: true,
            error: Some("A useful error".into()),
            ask: None,
        }];
        panel.expanded_regions.insert("call".into());
        panel
    });
    assert_eq!(
        drag_copy_between(
            vcx,
            "selectable-text-tool-detail-0",
            "selectable-text-tool-bash-output-0"
        ),
        format!(
            "{}\n\nError\nA useful error",
            tool_detail("bash", input, output)
        )
    );
    assert!(panel.read_with(vcx, |panel, _| panel.expanded_regions.contains("call")));
    // Text gestures must not steal the adjacent disclosure control.
    let toggle = vcx.debug_bounds("tool-output-size").unwrap();
    vcx.simulate_click(toggle.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(!panel.read_with(vcx, |panel, _| panel.expanded_regions.contains("call")));
}

#[gpui::test]
fn pinned_task_selection_copies_without_collapsing_card(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (_panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new(
            "todo-selection".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        *panel.items = vec![Item::Todos(TodoCardPayload {
            todos: vec![TodoCardItem {
                content: "Make βeta selectable".into(),
                status: "pending".into(),
                group: Some("Selection".into()),
                blocked_by: vec![],
                confidence: None,
                completion_confidence: None,
                stage: None,
                assigned_to: None,
                ..Default::default()
            }],
            plan: TodoCardPlan {
                user_intention: Some("Copy task text".into()),
                ..Default::default()
            },
            goals: Vec::new(),
        })];
        panel
    });
    assert_eq!(
        drag_copy(vcx, "selectable-text-pinned-todo-task-0-0"),
        "Make βeta selectable"
    );
    // Group headers render uppercase (TUI style, be2bc0e); the copy is
    // what is shown.
    assert_eq!(
        drag_copy(vcx, "selectable-text-pinned-todo-group-0"),
        "SELECTION"
    );
    assert_eq!(
        drag_copy(vcx, "selectable-text-pinned-todo-intention"),
        "Copy task text"
    );
}

#[gpui::test]
fn pinned_todos_show_phase_lane_and_assignee(cx: &mut gpui::TestAppContext) {
    let (_, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new("todo-owner".into(), None, None, crate::harness::spawn_inert(), cx);
        let payload = parse_todo_tool_output(r#"[{"content":"Ship","status":"in_progress","group":"desktop","stage":2,"assigned_to":"session_fox_123_a"}]"#).unwrap();
        assert_eq!(payload.todos[0].stage, Some(2));
        assert_eq!(payload.todos[0].assigned_to.as_deref(), Some("session_fox_123_a"));
        let legacy = parse_todo_tool_output(r#"[{"content":"Legacy","status":"pending","lane":"desktop","phase":"Phase 2"}]"#).unwrap();
        assert_eq!(legacy.todos[0].stage, Some(2));
        assert_eq!(legacy.todos[0].group.as_deref(), Some("desktop"));
        *panel.items = vec![Item::Todos(payload)];
        panel
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("pinned-todo-phase-2").is_some());
    assert!(vcx.debug_bounds("pinned-todo-assignee-0").is_some());
}

#[gpui::test]
fn markdown_tool_output_copies_rendered_text(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (_, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new(
            "tool-markdown-selection".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        *panel.items = vec![Item::Tool {
            call_id: "md".into(),
            name: "webfetch".into(),
            input: "{}".into(),
            output: "# Report\n\nA **useful** result.".into(),
            done: true,
            error: None,
            ask: None,
        }];
        panel.expanded_regions.insert("md".into());
        panel
    });
    let key = format!("selectable-text-{}-1", tool_output::markdown_row(0));
    assert_eq!(
        drag_copy(vcx, Box::leak(key.into_boxed_str())),
        "A useful result."
    );
}

#[gpui::test]
fn background_task_selection_copies_expanded_details(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (_, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new(
            "background-selection".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        *panel.items = vec![Item::BackgroundTask {
            task_id: "task".into(),
            label: "Run tests".into(),
            summary: "All tests passed".into(),
            detail: Some("**Background task** `task`\n\n```text\nAll tests passed\n```".into()),
            percent: Some(100.),
            done: true,
        }];
        panel.expanded_regions.insert(expandable::Key::task("task"));
        panel
    });
    assert_eq!(
        drag_copy(vcx, "selectable-text-background-detail-0"),
        "All tests passed"
    );
}

/// A linked screenshot opens as a picture. The text editor refuses binary files.
#[gpui::test]
fn a_local_image_file_is_shown_not_refused_as_binary(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shot.png");
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 30, 30, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    std::fs::write(&path, png).unwrap();
    let (_, vcx) =
        cx.add_window_view(|_, cx| crate::panel_item::file_panel::FilePanel::new(path.clone(), cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("file-image").is_some());
    assert!(vcx.debug_bounds("reveal-local-file").is_some());
    assert!(vcx.debug_bounds("code-editor-text").is_none());
}

#[gpui::test]
fn code_file_selection_copies_multiple_lines_without_gutter(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("example.rs");
    std::fs::write(&path, "first βeta\n\nlast line").unwrap();
    cx.update(crate::input::bind_keys);
    cx.update(crate::code_editor::bind_keys);
    let (_, vcx) =
        cx.add_window_view(|_, cx| crate::panel_item::file_panel::FilePanel::new(path.clone(), cx));
    vcx.run_until_parked();
    let editor = vcx.debug_bounds("code-editor-text").unwrap();
    vcx.simulate_click(editor.center(), gpui::Modifiers::default());
    vcx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a cmd-c"
    } else {
        "ctrl-a ctrl-c"
    });
    assert_eq!(
        vcx.update(|_, cx| cx.read_from_clipboard())
            .and_then(|item| item.text())
            .as_deref(),
        Some("first βeta\n\nlast line")
    );
    assert_eq!(
        drag_copy(vcx, "selectable-text-code-file-path"),
        path.display().to_string()
    );
}

#[gpui::test]
fn document_header_selection_copies_outside_body_context(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (_, vcx) = cx.add_window_view(|_, cx| {
        Panel::new_side_document(
            "owner",
            &jcode_sdk::SidePanelPage {
                id: "notes".into(),
                title: "Working notes".into(),
                file_path: "/workspace/notes.md".into(),
                content: "Some text".into(),
                ..Default::default()
            },
            crate::harness::spawn_inert(),
            cx,
        )
    });
    assert_eq!(
        drag_copy(vcx, "selectable-text-document-title"),
        "Working notes"
    );
    assert_eq!(
        drag_copy(vcx, "selectable-text-document-source"),
        "/workspace/notes.md · read-only"
    );
}

fn begin_drag(vcx: &mut gpui::VisualTestContext, position: gpui::Point<gpui::Pixels>, shift: bool) {
    vcx.simulate_event(gpui::MouseDownEvent {
        button: gpui::MouseButton::Left,
        position,
        modifiers: gpui::Modifiers {
            shift,
            ..Default::default()
        },
        click_count: 1,
        first_mouse: false,
    });
    vcx.run_until_parked();
}

fn finish_drag_copy(
    vcx: &mut gpui::VisualTestContext,
    position: gpui::Point<gpui::Pixels>,
) -> String {
    vcx.simulate_event(gpui::MouseMoveEvent {
        position,
        pressed_button: Some(gpui::MouseButton::Left),
        modifiers: Default::default(),
    });
    vcx.run_until_parked();
    vcx.simulate_event(gpui::MouseUpEvent {
        button: gpui::MouseButton::Left,
        position,
        modifiers: Default::default(),
        click_count: 1,
    });
    // Releasing the pointer copies without an explicit shortcut.
    let auto = vcx
        .update(|_, cx| cx.read_from_clipboard())
        .and_then(|item| item.text())
        .unwrap();
    vcx.simulate_keystrokes("ctrl-c");
    let copied = vcx
        .update(|_, cx| cx.read_from_clipboard())
        .and_then(|item| item.text())
        .unwrap();
    assert_eq!(auto, copied, "mouse release must auto-copy the selection");
    copied
}

#[gpui::test]
fn clean_chat_filters_mixed_transcript_and_clipboard(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new(
            "clean-chat-fixture".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        let history = serde_json::from_value(serde_json::json!([
            {"role":"user","content":"Real question","timestamp_ms":1795326000000_i64},
            {"role":"assistant","content":format!("{}Public progress with no final marker", jcode_render_core::reasoning_line_markup("## Private heading"))},
            {"role":"tool","content":"private output","tool":{"id":"tool","name":"bash","input":{"command":"printf hidden"}}},
            {"role":"user","content":"DM from Worker: private coordination"},
            {"role":"memory","content":"private recall"},
            {"role":"assistant","content":"Answer without a heading","response_stats":{"output_tokens":32}}
        ]))
        .expect("valid SDK history");
        let (items, times) = crate::panel::history_items::build(history, vec![]);
        panel.user_times = times;
        *panel.items = items;
        panel
            .items
            .push(Item::Reasoning("private reasoning".into()));
        panel.items.push(Item::ProviderGuardrailRetry {
            turn_id: "fixture".into(),
            text: "private retry".into(),
        });
        panel
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("turn-header-time").is_some());
    assert!(vcx.debug_bounds("tool-header").is_some());
    assert!(vcx.debug_bounds("restored-reasoning").is_some());
    let toggle = vcx
        .debug_bounds("clean-chat-mode-clean")
        .expect("the chat exposes its clean display mode");
    vcx.simulate_click(toggle.center(), Default::default());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("restored-reasoning").is_none());
    assert!(vcx.debug_bounds("turn-header").is_some());
    assert!(vcx.debug_bounds("clean-chat-update").is_none());
    assert!(vcx.debug_bounds("clean-chat-final").is_none());
    let first = vcx.debug_bounds("selectable-text-0-0").unwrap();
    let last = vcx.debug_bounds("selectable-text-5-0").unwrap();
    begin_drag(vcx, point(first.left() + px(0.1), first.center().y), false);
    assert_eq!(
        finish_drag_copy(vcx, point(last.right() - px(0.1), last.center().y)),
        "Real question\nPublic progress with no final marker\nAnswer without a heading"
    );
    assert!(vcx.debug_bounds("provider-guardrail-retry").is_none());
    assert!(vcx.debug_bounds("agent-message-sender").is_none());
    assert!(vcx.debug_bounds("turn-header-time").is_some());
    assert!(vcx.debug_bounds("tool-header").is_none());
    panel.read_with(vcx, |panel, _| assert_eq!(panel.items.len(), 9));
}

#[gpui::test]
fn continuous_selection_spans_prompt_response_tool_and_final_answer(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new(
            "continuous-selection".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        *panel.items = vec![
            Item::User("Prompt βeta".into()),
            Item::Assistant("First paragraph.\n\nSecond paragraph.".into()),
            Item::Tool {
                call_id: "call".into(),
                name: "bash".into(),
                input: r#"{"command":"printf hello"}"#.into(),
                output: "hidden output".into(),
                done: true,
                error: None,
                ask: None,
            },
            Item::Assistant("Final answer.".into()),
        ];
        panel
    });
    vcx.run_until_parked();
    let first = vcx.debug_bounds("selectable-text-0-0").unwrap();
    let last = vcx.debug_bounds("selectable-text-3-0").unwrap();
    // The tool name pill reads inline with its command.
    let expected =
        "Prompt βeta\nFirst paragraph.\nSecond paragraph.\nbash printf hello\nFinal answer.";
    begin_drag(vcx, point(first.left() + px(0.1), first.center().y), false);
    assert_eq!(
        finish_drag_copy(vcx, point(last.right() - px(0.1), last.center().y)),
        expected
    );
    panel.read_with(vcx, |panel, cx| {
        for (key, len) in [
            ("0-0", 12),
            ("1-0", 16),
            ("1-1", 17),
            ("tool-name-2", 4),
            ("tool-summary-2", 12),
            ("3-0", 13),
        ] {
            assert!(
                panel
                    .transcript_selection
                    .read(cx)
                    .highlight(key, len)
                    .is_some(),
                "missing highlight {key}"
            );
        }
    });
    begin_drag(vcx, point(last.right() - px(0.1), last.center().y), false);
    assert_eq!(
        finish_drag_copy(vcx, point(first.left() + px(0.1), first.center().y)),
        expected
    );
}

#[gpui::test]
fn continuous_selection_includes_expanded_tool_output_and_code(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let input = r#"{"command":"cargo check"}"#;
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new(
            "continuous-tool-selection".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        *panel.items = vec![
            Item::User("Check this".into()),
            Item::Tool {
                call_id: "call".into(),
                name: "bash".into(),
                input: input.into(),
                output: "Finished".into(),
                done: true,
                error: None,
                ask: None,
            },
            Item::Assistant("```rust\nlet βeta = 1;\n```\n\nDone.".into()),
        ];
        panel.expanded_regions.insert("call".into());
        panel
    });
    vcx.run_until_parked();
    let first = vcx.debug_bounds("selectable-text-0-0").unwrap();
    let last = vcx.debug_bounds("selectable-text-2-1").unwrap();
    begin_drag(vcx, point(first.left() + px(0.1), first.center().y), false);
    let copied = finish_drag_copy(vcx, point(last.right() - px(0.1), last.center().y));
    assert_eq!(
        copied,
        format!(
            "Check this\nbash cargo check\n{}\nlet βeta = 1;\nDone.",
            tool_detail("bash", input, "Finished")
        )
    );
    assert!(panel.read_with(vcx, |panel, _| panel.expanded_regions.contains("call")));
}

#[gpui::test]
fn continuous_selection_retains_anchor_and_unmounted_intermediate_rows(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(crate::input::bind_keys);
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new(
            "virtual-selection".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        *panel.items = (0..100)
            .map(|index| Item::Assistant(format!("Row {index} text")))
            .collect();
        panel.stick_to_bottom = false;
        panel
    });
    vcx.run_until_parked();
    let first = vcx.debug_bounds("selectable-text-0-0").unwrap();
    assert!(vcx.debug_bounds("selectable-text-50-0").is_none());
    begin_drag(vcx, point(first.left() + px(0.1), first.center().y), false);
    // Jumping the virtual viewport must not discard the anchor or omit rows
    // that have never been painted. This also covers shift-select after paging.
    panel.update(vcx, |panel, cx| {
        panel.transcript_list.scroll_to(gpui::ListOffset {
            item_ix: 99,
            offset_in_item: px(0.),
        });
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("selectable-text-0-0").is_none());
    let last = vcx.debug_bounds("selectable-text-99-0").unwrap();
    let end = point(last.right() - px(0.1), last.center().y);
    let copied = finish_drag_copy(vcx, end);
    assert_eq!(
        copied,
        (0..100)
            .map(|index| format!("Row {index} text"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    panel.read_with(vcx, |panel, cx| {
        assert!(!panel.transcript_selection.read(cx).is_dragging())
    });
}
