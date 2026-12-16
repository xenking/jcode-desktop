//! Red-first coverage for truncated text: every cut region must toggle open and
//! keep the complete text reachable, per class of truncation.

use super::*;

#[gpui::test]
fn duplicate_background_completion_keeps_only_matching_full_result(cx: &mut gpui::TestAppContext) {
    let notice = |id: &str, preview: &str| Item::BackgroundTask {
        task_id: id.into(),
        label: "Build".into(),
        summary: "completed · 2s · exit 0".into(),
        detail: Some(format!(
            "**Background task** `{id}`\n\n```text\n{preview}\n```"
        )),
        percent: None,
        done: true,
    };
    let bg = Item::Tool {
        call_id: "bg-call".into(), name: "bg".into(), input: r#"{"action":"wait","task_id":"abc"}"#.into(),
        output: "Background task finished.\n\nTask: abc\nStatus: completed\nDuration: 2s\nExit code: 0\n\nOutput preview:\n```text\nhello\n```".into(), done: true, error: None,
        ask: None,
    };
    let (panel, vcx) = panel_with(
        cx,
        vec![
            notice("abc", "hello"),
            notice("other", "different"),
            notice("abc", "new output"),
            bg,
        ],
    );
    let rows = panel.read_with(vcx, |panel, _| panel.transcript_render_rows());
    assert_eq!(rows.len(), 3);
    assert!(
        rows.iter()
            .any(|row| matches!(&row.source, TranscriptRowSource::Settled(1)))
    );
    assert!(
        rows.iter()
            .any(|row| matches!(&row.source, TranscriptRowSource::Settled(2)))
    );
    assert!(
        rows.iter()
            .any(|row| matches!(&row.source, TranscriptRowSource::Settled(3)))
    );
}

#[gpui::test]
fn edit_arguments_are_formatted_without_raw_tool_call(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = panel_with(
        cx,
        vec![Item::Tool {
            call_id: "edit-arguments".into(),
            name: "edit".into(),
            input: r#"{"file_path":"src/lib.rs","old_string":"before","new_string":"after"}"#
                .into(),
            output: "Changed file".into(),
            done: true,
            error: None,
            ask: None,
        }],
    );
    click(vcx, "tool-header");
    assert!(vcx.debug_bounds("tool-argument-table").is_some());
    let text = document_text(&panel, vcx);
    assert!(text.contains("file_path: src/lib.rs"));
    assert!(!text.contains("Tool call\n"));
}

#[gpui::test]
fn expanded_arguments_render_after_an_omitted_null(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = panel_with(
        cx,
        vec![Item::Tool {
            call_id: "nullable-arguments".into(),
            name: "bash".into(),
            input: r#"{"command":"echo γειά\n世界","notify":null,"timeout":0,"wake":false}"#.into(),
            output: "γειά".into(),
            done: true,
            error: None,
            ask: None,
        }],
    );
    click(vcx, "tool-header");
    assert!(vcx.debug_bounds("selectable-text-tool-detail-0").is_some());
    assert!(
        document_text(&panel, vcx).contains("command: echo γειά\n世界\ntimeout: 0\nwake: false")
    );
}

#[gpui::test]
fn json_tool_output_collapses_nested_values(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = panel_with(
        cx,
        vec![Item::Tool {
            call_id: "json-nested".into(),
            name: "webfetch".into(),
            input: "{}".into(),
            output: r#"{"outer":{"child":"secret"},"other":7}"#.into(),
            done: true,
            error: None,
            ask: None,
        }],
    );
    click(vcx, "tool-header");
    assert!(vcx.debug_bounds("tool-json-toggle-1").is_some());
    assert!(document_text(&panel, vcx).contains("secret"));
    click(vcx, "tool-json-toggle-1");
    assert!(!document_text(&panel, vcx).contains("secret"));
    assert!(document_text(&panel, vcx).contains("other"));
    click(vcx, "tool-json-toggle-1");
    assert!(document_text(&panel, vcx).contains("secret"));
}

#[gpui::test]
fn markdown_tool_output_is_rendered_and_selectable(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = panel_with(
        cx,
        vec![Item::Tool {
            call_id: "markdown".into(),
            name: "webfetch".into(),
            input: r#"{"url":"example"}"#.into(),
            output: "# Report\n\nA **useful** result.".into(),
            done: true,
            error: None,
            ask: None,
        }],
    );
    click(vcx, "tool-header");
    assert!(vcx.debug_bounds("tool-detail-markdown").is_some());
    let document = document_text(&panel, vcx);
    assert!(document.contains("Report") && document.contains("useful"));
    assert!(!document.contains("**useful**"));
}

#[gpui::test]
fn expanded_skill_load_shows_complete_markdown_once(cx: &mut gpui::TestAppContext) {
    let middle: String = (0..90).map(|n| format!("- Step {n}\n")).collect();
    let output = format!(
        "## Skill: demo\n\n**Base directory**: /remote/skills/demo\n\n# Skill: demo\n\n\
         Start with **the first instruction**.\n\n{middle}\nFinish with `the final command`."
    );
    let (panel, vcx) = panel_with(cx, vec![skill_load_item(output)]);

    assert!(vcx.debug_bounds("tool-detail").is_none());
    click(vcx, "tool-header");
    assert!(vcx.debug_bounds("tool-detail-markdown").is_some());
    assert!(vcx.debug_bounds("tool-detail-0-scroll").is_some());
    assert!(vcx.debug_bounds("tool-argument-table").is_none());
    let text = document_text(&panel, vcx);
    for line in [
        "the first instruction",
        "Step 45",
        "Step 89",
        "the final command",
    ] {
        assert!(text.contains(line), "Missing {line:?} in {text}");
    }
    assert_eq!(text.matches("Skill: demo").count(), 1, "{text}");
    assert!(!text.contains("**the first instruction**"), "{text}");
}

#[test]
fn skill_load_aliases_show_the_prompt_not_tool_arguments() {
    let prompt = "# Skill: demo\n\nComplete.";
    let output = format!("## Skill: demo\n\n**Base directory**: /work\n\n{prompt}");
    for name in ["skill", "Skill", "functions.skill_manage"] {
        assert_eq!(
            tool_output::skill_load_markdown(name, r#"{"name":"demo"}"#, &output),
            Some(prompt)
        );
    }
}

#[gpui::test]
fn expanded_skill_load_hides_incomplete_legacy_results(cx: &mut gpui::TestAppContext) {
    for output in [
        "Result stored (22530 bytes): result:abcdef\n170 lines, 22274 bytes omitted.\n\
         ## Skill: demo\n\n**Base directory**: /remote/skills/demo\n\n# Skill: demo\n\nTail fragment",
        "Tail fragment\n\n- Never delete branches automatically.",
        r#"{"output":"Tail fragment"}"#,
    ] {
        let (panel, vcx) = panel_with(cx, vec![skill_load_item(output.into())]);
        click(vcx, "tool-header");
        assert!(vcx.debug_bounds("tool-argument-table").is_none());
        let text = document_text(&panel, vcx);
        assert!(text.contains("Full skill text unavailable"), "{text}");
        for fragment in [
            "Result stored",
            "Tail fragment",
            "result:abcdef",
            "Base directory",
            "action: load",
        ] {
            assert!(
                !text.contains(fragment),
                "Unexpected {fragment:?} in {text}"
            );
        }
    }
}

fn skill_load_item(output: String) -> Item {
    Item::Tool {
        call_id: "skill-load".into(),
        name: "skill_manage".into(),
        input: r#"{"action":"load","name":"demo"}"#.into(),
        output,
        done: true,
        error: None,
        ask: None,
    }
}

#[gpui::test]
fn bash_result_displays_exit_badge(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = panel_with(
        cx,
        vec![Item::Tool {
            call_id: "bash-status".into(),
            name: "bash".into(),
            input: r#"{"command":"false"}"#.into(),
            output: "failed\n\n--- Command finished with exit code: 1 ---\n".into(),
            done: true,
            error: None,
            ask: None,
        }],
    );
    click(vcx, "tool-header");
    assert!(vcx.debug_bounds("tool-detail-exit-code").is_some());
    assert!(vcx.debug_bounds("tool-bash-command").is_some());
    assert!(vcx.debug_bounds("tool-argument-table").is_some());
    assert!(vcx.debug_bounds("tool-bash-output-code").is_some());
    assert!(document_text(&panel, vcx).contains("command: false"));
}

#[gpui::test]
fn read_and_diff_use_selectable_syntax_rendering(cx: &mut gpui::TestAppContext) {
    for (name, input, output, selector) in [
        (
            "read",
            r#"{"file_path":"lib.rs"}"#,
            "fn main() {}\n",
            "tool-detail-syntax-read",
        ),
        (
            "edit",
            "{}",
            "@@ -1 +1 @@\n-old\n+new\n",
            "tool-detail-syntax-diff",
        ),
    ] {
        let (_, vcx) = panel_with(
            cx,
            vec![Item::Tool {
                call_id: name.into(),
                name: name.into(),
                input: input.into(),
                output: output.into(),
                done: true,
                error: None,
                ask: None,
            }],
        );
        click(vcx, "tool-header");
        assert!(vcx.debug_bounds(selector).is_some(), "{name}");
        assert!(vcx.debug_bounds("selectable-text-tool-detail-0").is_some());
    }
}

#[gpui::test]
fn background_completion_opens_output_preview(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = panel_with(cx, vec![]);
    panel.update(vcx, |panel, cx| panel.apply(&ApiEvent::BackgroundProgress {
        session_id: "expandable".into(), task_id: "task-1".into(), label: "Build".into(),
        summary: "✓ completed · 2.0s · exit 0".into(),
        detail: Some("**Background task** `task-1` · `Build` · ✓ completed · 2.0s · exit 0\n\n```text\nactual output tail\nlast complete log line\n```\n\n_Full output:_ `bg action=\"output\" task_id=\"task-1\"`".into()),
        percent: None, done: true,
    }, cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("background-task-chevron-0").is_none());
    assert!(!document_text(&panel, vcx).contains("exit 0"));
    click(vcx, "background-task-expand");
    assert!(vcx.debug_bounds("background-task-output").is_some());
    let text = document_text(&panel, vcx);
    assert!(text.contains("last complete log line"));
    assert!(
        !text.contains("Task:")
            && !text.contains("Output preview")
            && !text.contains("Full output")
    );
}

#[gpui::test]
fn background_header_keeps_a_single_title_budget_when_expanded(cx: &mut gpui::TestAppContext) {
    let (_, vcx) = panel_with(
        cx,
        vec![Item::BackgroundTask {
            task_id: "task-1".into(),
            label: "Check the installed daemon and Desktop pair".into(),
            summary: format!("35% · {}", "Very long progress details ".repeat(20)),
            detail: Some("```text\nactual output\n```".into()),
            percent: Some(35.0),
            done: false,
        }],
    );
    let window = vcx.window_handle();
    vcx.simulate_window_resize(window, gpui::size(px(530.), px(400.)));
    vcx.run_until_parked();
    for expanded in [false, true] {
        let row = vcx.debug_bounds("background-task-expand").unwrap();
        let title = vcx.debug_bounds("background-task-title").unwrap();
        assert!(
            title.size.width > row.size.width / 2.,
            "{title:?} vs {row:?} (expanded={expanded})"
        );
        assert!(
            title.right() <= row.right() && row.size.height <= px(28.),
            "{title:?} vs {row:?}"
        );
        if !expanded {
            click(vcx, "background-task-expand");
        }
    }
    assert!(vcx.debug_bounds("background-task-output").is_some());
}

#[gpui::test]
fn background_finished_row_has_no_live_progress_bar(cx: &mut gpui::TestAppContext) {
    let (_, vcx) = panel_with(
        cx,
        vec![Item::BackgroundTask {
            task_id: "task-1".into(),
            label: "Build".into(),
            summary: "100% · completed".into(),
            detail: None,
            percent: Some(100.0),
            done: true,
        }],
    );
    assert!(vcx.debug_bounds("background-task-expand").is_some());
    assert!(vcx.debug_bounds("background-task-progress").is_none());
}

#[gpui::test]
fn background_full_output_replaces_truncated_preview(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = panel_with(cx, vec![Item::BackgroundTask {
        task_id: "task-1".into(), label: "Build".into(), summary: "✓ completed · 2s · exit 0".into(),
        detail: Some("**Background task** `task-1`\n\n```text\n[Tr...\n```\n\n_Full output:_ `bg action=\"output\" task_id=\"task-1\"`".into()),
        percent: None, done: true,
    }]);
    click(vcx, "background-task-expand");
    let output = format!("{}last full log line", "long output line\n".repeat(300));
    panel.update(vcx, |panel, cx| {
        panel.apply(
            &ApiEvent::RuntimeCommandResult {
                session_id: "expandable".into(),
                command: jcode_sdk::api::RuntimeCommand::BackgroundOutput,
                data: serde_json::json!({"task_id": "task-1", "output": output}),
                message: String::new(),
            },
            cx,
        )
    });
    vcx.run_until_parked();
    let text = document_text(&panel, vcx);
    assert!(text.contains("last full log line"));
    assert!(!text.contains("[Tr...") && !text.contains("Full output") && !text.contains("Task:"));
    assert!(vcx.debug_bounds("background-task-output").is_some());
}

#[gpui::test]
fn background_expand_requests_output_from_its_session(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let (_, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new("expandable".into(), None, None, bridge, cx);
        *panel.items = vec![Item::BackgroundTask {
            task_id: "task-1".into(), label: "Build".into(), summary: "✓ completed · 2s".into(),
            detail: Some("**Background task** `task-1`\n\n```text\ntruncated...\n```\n\n_Full output:_ `bg action=\"output\" task_id=\"task-1\"`".into()),
            percent: None, done: true,
        }];
        panel
    });
    vcx.run_until_parked();
    click(vcx, "background-task-expand");
    assert!(
        matches!(commands.try_recv(), Ok(Command::RuntimeCommand { session_id, command: jcode_sdk::api::RuntimeCommand::BackgroundOutput, args }) if session_id == "expandable" && args == ["task-1"])
    );
}

#[gpui::test]
fn bg_result_shows_structured_details(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = panel_with(cx, vec![Item::Tool {
        call_id: "bg-result".into(), name: "bg".into(),
        input: r#"{"action":"wait","task_id":"abc"}"#.into(),
        output: "Background task finished.\n\nTask: abc\nName: build\nStatus: completed\nDuration: 2s\nExit code: 0\n\nOutput preview:\n```text\nhello\n```".into(),
        done: true, error: None,
        ask: None,
    }]);
    click(vcx, "tool-header");
    assert!(vcx.debug_bounds("tool-bg-output-code").is_some());
    assert!(vcx.debug_bounds("tool-bg-exit-code").is_none());
    let text = document_text(&panel, vcx);
    assert!(text.contains("hello"));
    assert!(
        !text.contains("Task:")
            && !text.contains("task_id")
            && !text.contains("Output preview")
            && !text.contains("Full output")
    );
}

#[gpui::test]
fn bg_failed_row_loads_complete_output_without_metadata(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = panel_with(cx, vec![Item::Tool {
        call_id: "bg-failed".into(), name: "bg".into(),
        input: r#"{"action":"wait","task_id":"abc"}"#.into(),
        output: "Background task finished.\n\nTask: abc\nStatus: failed\nDuration: 2s\nExit code: 101\n\nOutput preview:\n```text\ntruncated...\n```".into(),
        done: true, error: None,
        ask: None,
    }]);
    assert!(vcx.debug_bounds("tool-bg-exit-code").is_some());
    click(vcx, "tool-header");
    let output = format!("{}last full line", "log line\n".repeat(300));
    panel.update(vcx, |panel, cx| {
        panel.apply(
            &ApiEvent::RuntimeCommandResult {
                session_id: "expandable".into(),
                command: jcode_sdk::api::RuntimeCommand::BackgroundOutput,
                data: serde_json::json!({"task_id": "abc", "output": output}),
                message: String::new(),
            },
            cx,
        )
    });
    vcx.run_until_parked();
    let text = document_text(&panel, vcx);
    assert!(text.contains("last full line"));
    assert!(
        !text.contains("Task:") && !text.contains("Output preview") && !text.contains("task_id")
    );
}

#[gpui::test]
fn tool_row_click_and_full_output_scroll(cx: &mut gpui::TestAppContext) {
    let output = format!("{}last output line", "output line\n".repeat(550));
    let (panel, vcx) = panel_with(
        cx,
        vec![Item::Tool {
            call_id: "bash-row".into(),
            name: "bash".into(),
            input: r#"{"command":"echo test","intent":"Run a command"}"#.into(),
            output,
            done: true,
            error: None,
            ask: None,
        }],
    );
    click(vcx, "tool-header");
    assert!(vcx.debug_bounds("tool-detail").is_some());
    assert!(vcx.debug_bounds("tool-title-0").is_none());
    assert!(vcx.debug_bounds("tool-detail-copy").is_none());
    let viewport = vcx.debug_bounds("tool-detail-0-scroll").unwrap();
    let handle = panel.read_with(&*vcx, |panel, _| {
        panel
            .swarm_scrolls
            .borrow()
            .get("bash-row")
            .unwrap()
            .clone()
    });
    assert!(handle.max_offset().y > px(0.));
    vcx.simulate_mouse_move(viewport.center(), None, gpui::Modifiers::default());
    for _ in 0..200 {
        vcx.simulate_event(gpui::ScrollEvent {
            position: viewport.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-100.))),
            ..Default::default()
        });
        vcx.run_until_parked();
    }
    assert_eq!(handle.offset().y, -handle.max_offset().y);
    let end = vcx.debug_bounds("tool-detail-end").unwrap();
    assert!(end.bottom() <= viewport.bottom() && end.top() >= viewport.top());
    assert!(document_text(&panel, vcx).contains("last output line"));
}

/// The daemon's refusal for an irreversible command, as the user sees it: the
/// first sentence is visible and the paragraphs that follow were unreachable.
fn irreversible_error() -> String {
    let mut text = String::from("Error: This command was not run. It is irreversible:\n\n");
    text.push_str("The target cannot be confirmed as the one the user named.\n");
    for n in 0..12 {
        text.push_str(&format!(
            "- Check {n}: did the user name this path, or did you infer it?\n"
        ));
    }
    text.push_str(
        "Re-issue the same call with a justification field explaining which request it serves.",
    );
    text
}

fn panel_with(
    cx: &mut gpui::TestAppContext,
    items: Vec<Item>,
) -> (Entity<Panel>, &mut gpui::VisualTestContext) {
    cx.update(crate::input::bind_keys);
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new(
            "expandable".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        *panel.items = items;
        panel.stick_to_bottom = false;
        panel
    });
    vcx.run_until_parked();
    (panel, vcx)
}

fn click(vcx: &mut gpui::VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    vcx.simulate_click(bounds.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
}

/// The text a drag selection or Ctrl-C would reach, built from the same items
/// and disclosure state the transcript paints.
fn document_text(panel: &Entity<Panel>, vcx: &mut gpui::VisualTestContext) -> String {
    panel.read_with(&*vcx, |panel, _| {
        let rows = panel.transcript_render_rows();
        let mut cache = text_document::TranscriptTextDocument::default();
        cache
            .sync(&panel.items, &rows, &panel.expanded_regions)
            .unwrap_or_default()
            .into_iter()
            .map(|(_, text)| text.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    })
}

#[gpui::test]
fn long_inline_prompt_fills_the_transcript_without_its_own_scrollbar(
    cx: &mut gpui::TestAppContext,
) {
    let prompt: String = (0..100)
        .map(|n| format!("Prompt line {n}: enough text to wrap.\n\n"))
        .collect();
    let (panel, vcx) = panel_with(cx, vec![Item::User(prompt.into())]);
    let window = vcx.window_handle();
    vcx.simulate_window_resize(window, gpui::size(px(600.), px(400.)));
    vcx.run_until_parked();
    let viewport = panel.read_with(&*vcx, |panel, _| panel.transcript_list.viewport_bounds());
    let full = vcx.debug_bounds("user-prompt-0").unwrap();
    assert!(
        full.size.height > viewport.size.height * 4.,
        "{full:?} vs {viewport:?}"
    );
    assert!(vcx.debug_bounds("prompt-scrollbar").is_none());
    assert!(vcx.debug_bounds("prompt-expand-0").is_none());
}

#[gpui::test]
fn tool_wheel_and_momentum_at_edge_do_not_scroll_transcript(cx: &mut gpui::TestAppContext) {
    let mut items = vec![Item::Tool {
        call_id: "long-output".into(),
        name: "bash".into(),
        input: r#"{"command":"echo test"}"#.into(),
        output: "output line\n".repeat(200),
        done: true,
        error: None,
        ask: None,
    }];
    items.extend((0..40).map(|n| Item::Assistant(format!("Response {n}"))));
    let (panel, vcx) = panel_with(cx, items);
    click(vcx, "tool-header");
    let position = vcx.debug_bounds("tool-detail-0-scroll").unwrap().center();
    let (handle, viewport) = panel.read_with(&*vcx, |panel, _| {
        (
            panel.swarm_scrolls.borrow()["long-output"].clone(),
            panel.transcript_list.viewport_bounds(),
        )
    });
    assert!(handle.max_offset().y > px(0.));
    let transcript_offset = |cx: &gpui::VisualTestContext| {
        panel.read_with(cx, |panel, _| {
            let offset = panel.transcript_list.logical_scroll_top();
            (offset.item_ix, offset.offset_in_item)
        })
    };
    let before = transcript_offset(vcx);
    let wheel = |cx: &mut gpui::VisualTestContext, position, delta, touch_phase| {
        cx.simulate_mouse_move(position, None, gpui::Modifiers::default());
        cx.simulate_event(gpui::ScrollEvent {
            position,
            delta,
            touch_phase,
            ..Default::default()
        });
        cx.run_until_parked();
        super::scroll_momentum_tests::settle(cx);
    };
    let pixels = gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-100.)));
    handle.set_offset(gpui::point(px(0.), px(5.) - handle.max_offset().y));
    wheel(vcx, position, pixels, gpui::TouchPhase::Started);
    assert_eq!(handle.offset().y, -handle.max_offset().y);
    assert_eq!(transcript_offset(vcx), before);
    wheel(vcx, position, pixels, gpui::TouchPhase::Moved);
    assert_eq!(
        transcript_offset(vcx),
        before,
        "trackpad must not chain at the edge"
    );
    wheel(
        vcx,
        position,
        gpui::ScrollDelta::default(),
        gpui::TouchPhase::Ended,
    );
    // macOS GPUI reports native momentum as Moved after the direct phase ends.
    wheel(vcx, position, pixels, gpui::TouchPhase::Moved);
    assert_eq!(
        transcript_offset(vcx),
        before,
        "momentum must not chain at the edge"
    );
    wheel(
        vcx,
        position,
        gpui::ScrollDelta::Lines(gpui::point(0., -3.)),
        gpui::TouchPhase::Moved,
    );
    assert_eq!(
        transcript_offset(vcx),
        before,
        "wheel must not chain at the edge"
    );
    wheel(
        vcx,
        gpui::point(viewport.left() + px(2.), position.y),
        pixels,
        gpui::TouchPhase::Started,
    );
    assert_ne!(
        transcript_offset(vcx),
        before,
        "outside the tool the transcript scrolls"
    );
}

#[gpui::test]
fn a_tool_without_scroll_range_passes_wheel_to_the_transcript(cx: &mut gpui::TestAppContext) {
    let mut items = vec![Item::Tool {
        call_id: "short-output".into(),
        name: "bash".into(),
        input: r#"{"command":"echo fixture"}"#.into(),
        output: "fixture".into(),
        done: true,
        error: None,
        ask: None,
    }];
    items.extend((0..40).map(|n| Item::Assistant(format!("Response {n}"))));
    let (panel, vcx) = panel_with(cx, items);
    click(vcx, "tool-header");
    let position = vcx.debug_bounds("tool-detail-0-scroll").unwrap().center();
    let transcript_offset = |cx: &gpui::VisualTestContext| {
        panel.read_with(cx, |panel, _| {
            let offset = panel.transcript_list.logical_scroll_top();
            (offset.item_ix, offset.offset_in_item)
        })
    };
    let before = transcript_offset(vcx);
    assert_eq!(
        panel.read_with(&*vcx, |panel, _| {
            panel.swarm_scrolls.borrow()["short-output"].max_offset().y
        }),
        px(0.)
    );
    vcx.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Lines(gpui::point(0., -3.)),
        ..Default::default()
    });
    vcx.run_until_parked();
    super::scroll_momentum_tests::settle(vcx);
    assert_ne!(transcript_offset(vcx), before);
}

#[gpui::test]
fn sticky_prompt_disclosure_keeps_the_original_transcript_row_offscreen(
    cx: &mut gpui::TestAppContext,
) {
    let mut items = vec![Item::User(
        "A long prompt paragraph.\n\n".repeat(100).into(),
    )];
    items.extend((0..40).map(|n| Item::Assistant(format!("Response {n}"))));
    let (panel, vcx) = panel_with(cx, items);
    panel.update(vcx, |panel, cx| {
        panel.stick_to_bottom = true;
        panel.transcript_list.scroll_to_end();
        cx.notify();
    });
    vcx.run_until_parked();
    let compact = vcx.debug_bounds("pinned-latest-prompt").unwrap();
    click(vcx, "prompt-expand-0");
    assert!(
        vcx.debug_bounds("pinned-latest-prompt")
            .unwrap()
            .size
            .height
            > compact.size.height
    );
    assert!(vcx.debug_bounds("transcript-row-0").is_none());
    click(vcx, "prompt-expand-0");
    assert_eq!(vcx.debug_bounds("pinned-latest-prompt").unwrap(), compact);
}

#[gpui::test]
fn tool_error_is_available_in_expanded_detail(cx: &mut gpui::TestAppContext) {
    let message = irreversible_error();
    let (panel, vcx) = panel_with(
        cx,
        vec![Item::Tool {
            call_id: "call".into(),
            name: "bash".into(),
            input: r#"{"command":"rm -rf /tmp/x"}"#.into(),
            output: String::new(),
            done: true,
            error: Some(message),
            ask: None,
        }],
    );
    assert!(!document_text(&panel, vcx).contains("justification field"));
    click(vcx, "tool-header");
    let full = document_text(&panel, vcx);
    assert!(full.contains("justification field") && full.contains("Check 11"));
    assert!(vcx.debug_bounds("tool-detail-0-scroll").is_some());
    assert!(vcx.debug_bounds("tool-error-copy").is_none());
    click(vcx, "tool-header");
    assert!(!panel.read_with(&*vcx, |panel, _| panel.expanded_regions.contains("call")));
}

#[gpui::test]
fn failed_session_search_shows_one_error_in_each_state(cx: &mut gpui::TestAppContext) {
    let message = "Error: invalid type: null, expected a string";
    let (panel, vcx) = panel_with(
        cx,
        vec![Item::Tool {
            call_id: "failed-search".into(),
            name: "session_search".into(),
            input: r#"{"query":"desktop polish"}"#.into(),
            output: message.into(),
            done: true,
            error: Some(message.into()),
            ask: None,
        }],
    );

    let collapsed = document_text(&panel, vcx);
    assert_eq!(collapsed.matches(message).count(), 1, "{collapsed}");
    assert!(vcx.debug_bounds("tool-error").is_some());

    click(vcx, "tool-header");
    let expanded = document_text(&panel, vcx);
    assert!(expanded.contains("query: desktop polish"), "{expanded}");
    assert_eq!(expanded.matches(message).count(), 1, "{expanded}");
    assert!(vcx.debug_bounds("tool-error").is_none());
}

#[gpui::test]
fn expanded_tool_failure_shows_the_error_once_and_keeps_distinct_output(
    cx: &mut gpui::TestAppContext,
) {
    let message = "Error: Pass to_session for summary";
    let items = vec![Item::Tool {
        call_id: "duplicate".into(),
        name: "swarm".into(),
        input: r#"{"action":"summary","mode":"all"}"#.into(),
        output: message.into(),
        done: true,
        error: Some(message.into()),
        ask: None,
    }];
    let (panel, vcx) = panel_with(cx, items);
    click(vcx, "tool-swarm-header");
    let detail = document_text(&panel, vcx);
    assert_eq!(detail.matches(message).count(), 1, "{detail}");
    assert!(vcx.debug_bounds("swarm-body-0").is_some());

    panel.update(vcx, |panel, cx| {
        let Item::Tool { output, .. } = &mut panel.items[0] else {
            unreachable!()
        };
        *output = "Other diagnostic from the tool".into();
        cx.notify();
    });
    vcx.run_until_parked();
    let detail = document_text(&panel, vcx);
    assert!(
        detail.contains("Other diagnostic from the tool"),
        "{detail}"
    );
    assert_eq!(detail.matches(message).count(), 1, "{detail}");
}

#[gpui::test]
fn tool_output_expands_past_the_old_clip_and_scrolls(cx: &mut gpui::TestAppContext) {
    let output: String = (0..200).map(|n| format!("output line {n}\n")).collect();
    let (panel, vcx) = panel_with(
        cx,
        vec![Item::Tool {
            call_id: "call".into(),
            name: "bash".into(),
            input: r#"{"command":"make build"}"#.into(),
            output,
            done: true,
            error: None,
            ask: None,
        }],
    );
    assert!(vcx.debug_bounds("tool-detail").is_none());
    click(vcx, "tool-output-size");
    let detail = vcx.debug_bounds("tool-detail").unwrap();
    assert!(vcx.debug_bounds("tool-detail-0-scroll").is_some());
    assert!(detail.size.height <= px(expandable::MAX_HEIGHT + 64.0));
    assert!(vcx.debug_bounds("tool-detail-copy").is_none());
    let text = document_text(&panel, vcx);
    assert!(text.contains("output line 0") && text.contains("output line 199"));
}

#[gpui::test]
fn tool_title_stays_one_line_when_expanded(cx: &mut gpui::TestAppContext) {
    let command = format!(
        "{} --and-then-some-more",
        "cargo test --workspace ".repeat(8)
    );
    let (panel, vcx) = panel_with(
        cx,
        vec![Item::Tool {
            call_id: "call".into(),
            name: "bash".into(),
            input: serde_json::json!({ "command": command }).to_string(),
            output: "ok".into(),
            done: true,
            error: None,
            ask: None,
        }],
    );
    let compact = vcx.debug_bounds("tool-header").unwrap().size;
    assert!(vcx.debug_bounds("tool-title-0").is_none());
    click(vcx, "tool-header");
    assert_eq!(
        vcx.debug_bounds("tool-header").unwrap().size.height,
        compact.height
    );
    assert!(document_text(&panel, vcx).contains("--and-then-some-more"));
    click(vcx, "tool-header");
    assert!(!panel.read_with(&*vcx, |panel, _| panel.expanded_regions.contains("call")));
}

#[gpui::test]
fn background_task_disclosure_stays_in_header_at_narrow_and_wide_widths(
    cx: &mut gpui::TestAppContext,
) {
    for done in [false, true] {
        let items = vec![Item::BackgroundTask {
            task_id: "task-1".into(),
            label: "Rollout outcome + snail push".into(),
            summary: "completed · 0.6s · exit 0".into(),
            detail: None,
            percent: None,
            done,
        }];
        let (_, vcx) = panel_with(cx, items);
        let handle = vcx.update(|window, _| window.window_handle());
        for width in [400., 1200.] {
            vcx.simulate_window_resize(handle, gpui::size(px(width), px(700.)));
            vcx.run_until_parked();
            assert!(vcx.debug_bounds("background-task-expand").is_some());
            assert!(vcx.debug_bounds("background-task-chevron-0").is_none());
        }
        click(vcx, "background-task-expand");
        assert!(vcx.debug_bounds("background-task-card").is_some());
    }
}

#[gpui::test]
fn background_task_row_expands_to_its_whole_summary(cx: &mut gpui::TestAppContext) {
    let summary = format!("completed · 12s · {}", "indexed files ".repeat(20));
    let items = vec![Item::BackgroundTask {
        task_id: "task-1".into(),
        label: "Rebuild the search index across every collection".into(),
        summary,
        detail: None,
        percent: None,
        done: true,
    }];
    let (panel, vcx) = panel_with(cx, items);
    let compact = vcx
        .debug_bounds("background-task-card")
        .expect("card paints")
        .size;
    click(vcx, "background-task-expand");
    panel.read_with(&*vcx, |panel, _| {
        assert!(
            panel
                .expanded_regions
                .contains(&expandable::Key::task("task-1"))
        );
    });
    let expanded = vcx
        .debug_bounds("background-task-card")
        .expect("card paints")
        .size;
    assert!(
        expanded.height > compact.height,
        "the row wraps: {compact:?} -> {expanded:?}"
    );
    // The document always carries the complete text.
    let text = document_text(&panel, vcx);
    assert!(text.contains("Rebuild the search index across every collection"));
    click(vcx, "background-task-expand");
    assert_eq!(
        vcx.debug_bounds("background-task-card")
            .unwrap()
            .size
            .height,
        compact.height
    );
}

#[gpui::test]
fn composer_worker_row_stays_one_line_at_narrow_width(cx: &mut gpui::TestAppContext) {
    let label = format!(
        "{} worker",
        "rewire the sidebar swarm rows and keep every label readable ".repeat(3)
    );
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.push_test_panel("expandable-swarm", cx);
        workspace
    });
    let panel = workspace.update(vcx, |workspace, _| workspace.test_panel(0).unwrap());
    let session: jcode_sdk::SessionInfo = serde_json::from_value(serde_json::json!({
        "session_id": "session_rose_1_a",
        "status": "idle",
        "parent_session_id": "lead",
        "swarm_status": "running",
        "agent_label": label,
    }))
    .unwrap();
    panel.update(vcx, |panel, cx| {
        panel.set_swarm_workers(
            vec![crate::swarm_view::Worker::from_session(&session, None, 0)],
            cx,
        );
        panel.swarm_list_open = true;
        cx.notify();
    });
    vcx.run_until_parked();
    let compact = vcx
        .debug_bounds("swarm-list-worker-0")
        .expect("worker row paints")
        .size;
    vcx.simulate_window_resize(vcx.window_handle(), gpui::size(px(300.), px(360.)));
    vcx.run_until_parked();
    let narrow = vcx
        .debug_bounds("swarm-list-worker-0")
        .expect("worker row paints in the narrow window")
        .size;
    assert_eq!(narrow.height, compact.height, "long names must not wrap");
    assert!(narrow.width <= px(300.));
}

/// The Workers panel used to spend a second line under each worker on its
/// spawn grant. The row is one line with or without a grant.
#[gpui::test]
fn worker_row_spends_no_second_line_on_a_spawn_grant(cx: &mut gpui::TestAppContext) {
    let worker = |name: &str, grant: bool| {
        let mut value = serde_json::json!({
            "session_id": format!("session_{name}_1_a"),
            "status": "idle",
            "parent_session_id": "lead",
            "swarm_status": "running",
        });
        if grant {
            value["spawn_grant"] = serde_json::json!({
                "spawn": {"depth": 1, "max_agents": 32},
                "limits": {"tool_calls": 600, "runtime_secs": 28}
            });
        }
        let session: jcode_sdk::SessionInfo = serde_json::from_value(value).unwrap();
        crate::swarm_view::Worker::from_session(&session, None, 0)
    };
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.push_test_panel("expandable-swarm", cx);
        workspace
    });
    let panel = workspace.update(vcx, |workspace, _| workspace.test_panel(0).unwrap());
    panel.update(vcx, |panel, cx| {
        panel.set_swarm_workers(vec![worker("rose", true), worker("tulip", true)], cx);
        panel.swarm_list_open = true;
        cx.notify();
    });
    vcx.run_until_parked();
    let first_with = vcx
        .debug_bounds("swarm-list-worker-0")
        .expect("worker row paints")
        .bottom();
    let gap_with = vcx
        .debug_bounds("swarm-list-worker-1")
        .expect("second worker row paints")
        .top()
        - first_with;

    panel.update(vcx, |panel, cx| {
        panel.set_swarm_workers(vec![worker("rose", false), worker("tulip", false)], cx);
        cx.notify();
    });
    vcx.run_until_parked();
    let first_without = vcx
        .debug_bounds("swarm-list-worker-0")
        .expect("worker row paints")
        .bottom();
    let gap_without = vcx
        .debug_bounds("swarm-list-worker-1")
        .expect("second worker row paints")
        .top()
        - first_without;
    assert_eq!(
        gap_with, gap_without,
        "a spawn grant must not add a second line under a worker row"
    );
}

#[gpui::test]
fn recovery_error_reveals_the_raw_provider_message(cx: &mut gpui::TestAppContext) {
    let raw = format!(
        "provider stream failed: {}",
        "unexpected frame from the upstream gateway ".repeat(10)
    );
    let (panel, vcx) = panel_with(cx, vec![Item::error(raw.clone())]);
    let compact = vcx
        .debug_bounds("recovery-error")
        .expect("error card paints")
        .size;
    assert!(vcx.debug_bounds("0-error-raw-scroll").is_none());
    click(vcx, "0-error-expand");
    panel.read_with(&*vcx, |panel, _| {
        assert!(
            panel
                .expanded_regions
                .contains(&expandable::Key::details(0))
        );
    });
    let expanded = vcx
        .debug_bounds("recovery-error")
        .expect("error card paints");
    assert!(expanded.size.height > compact.height);
    assert!(
        vcx.debug_bounds("0-error-raw-scroll").is_some(),
        "the raw message is painted in place"
    );
    let text = document_text(&panel, vcx);
    assert!(text.contains("unexpected frame from the upstream gateway"));
    click(vcx, "0-error-expand");
    assert_eq!(
        vcx.debug_bounds("recovery-error").unwrap().size.height,
        compact.height
    );
}

#[test]
fn every_truncated_class_shares_one_budget_shape() {
    // Each class cuts at a character or line budget and reports the cut, so the
    // toggle wording and the state key are the only per-site differences.
    for budget in [
        expandable::TITLE,
        expandable::ERROR,
        expandable::NOTICE,
        expandable::LABEL,
    ] {
        let long = "x".repeat(1000);
        assert!(expandable::collapsed(&long, budget).is_some());
        assert!(expandable::collapsed("short", budget).is_none());
    }
}
