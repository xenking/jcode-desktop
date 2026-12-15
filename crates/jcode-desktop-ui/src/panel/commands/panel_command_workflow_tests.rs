use super::*;

#[gpui::test]
fn workflow_stop_cancels_immediately_and_status_is_read_only(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    for name in ["/improve", "/refactor"] {
        let panel =
            cx.new(|cx| Panel::new("workflow-control".into(), None, None, bridge.clone(), cx));
        panel.update(cx, |panel, cx| {
            assert!(panel.handle_slash_command(&format!("{name} stop"), cx));
            assert!(panel.prompt_queue.paused);
            assert!(panel.pending_users.is_empty());
        });
        assert!(
            matches!(commands.try_recv(), Ok(Command::Cancel { session_id }) if session_id == "workflow-control")
        );
        panel.update(cx, |panel, cx| {
            assert!(panel.handle_slash_command(&format!("{name} status"), cx));
            assert!(panel.pending_users.is_empty());
        });
        assert!(commands.try_recv().is_err());
    }
}

#[gpui::test]
fn skills_is_a_runtime_operation_not_a_model_turn(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| Panel::new("skills-session".into(), None, None, bridge, cx));
    panel.update(cx, |panel, cx| {
        assert!(panel.handle_slash_command("/skills", cx));
        assert!(panel.pending_users.is_empty());
        assert!(!panel.items.iter().any(|item| matches!(item, Item::User(_))));
    });
    assert!(
        matches!(commands.try_recv(), Ok(Command::RuntimeCommand { session_id, command: jcode_sdk::api::RuntimeCommand::Skills, args }) if session_id == "skills-session" && args.is_empty())
    );
}

#[gpui::test]
fn mode_command_updates_the_skill_after_daemon_confirmation(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| Panel::new("mode-session".into(), None, None, bridge, cx));
    panel.update(cx, |panel, cx| {
        assert!(panel.handle_slash_command("/mode poteto-mode", cx));
        panel.apply_event(
            &ApiEvent::RuntimeCommandResult {
                session_id: "mode-session".into(),
                command: jcode_sdk::api::RuntimeCommand::Mode,
                data: serde_json::json!({"pinned_skill": "poteto-mode"}),
                message: "Session mode: poteto-mode".into(),
            },
            cx,
        );
        assert_eq!(panel.active_skill.as_deref(), Some("poteto-mode"));
        panel.apply_event(
            &ApiEvent::RuntimeCommandResult {
                session_id: "mode-session".into(),
                command: jcode_sdk::api::RuntimeCommand::Mode,
                data: serde_json::json!({"pinned_skill": null}),
                message: "Session mode: off".into(),
            },
            cx,
        );
        assert!(panel.active_skill.is_none());
    });
    assert!(matches!(commands.try_recv(), Ok(Command::RuntimeCommand {
        command: jcode_sdk::api::RuntimeCommand::Mode, args, ..
    }) if args == ["poteto-mode"]));
}

#[gpui::test]
fn skill_invocation_is_not_reported_as_unknown(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| Panel::new("skill-session".into(), None, None, bridge, cx));
    panel.update(cx, |panel, cx| {
        panel.load_history(vec![], vec![], cx);
        panel.skills = vec![("poteto-mode".into(), "Test skill".into())];
        assert!(panel.handle_slash_command("/poteto-mode hello", cx));
        assert!(
            !panel
                .items
                .iter()
                .any(|item| matches!(item, Item::Error(_)))
        );
    });
    assert!(
        matches!(commands.try_recv(), Ok(Command::QueuePrompt { session_id, prompt })
        if session_id == "skill-session" && prompt.content == "/skill:poteto-mode hello"
            && prompt.active_skill.is_none() && prompt.mode == jcode_sdk::api::QueuedPromptMode::Queue)
    );
}

#[gpui::test]
fn selfdev_skill_does_not_require_a_desktop_checkout(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| Panel::new("remote-selfdev".into(), None, None, bridge, cx));
    panel.update(cx, |panel, cx| {
        panel.load_history(vec![], vec![], cx);
        panel.skills = vec![("selfdev".into(), "Self development".into())];
        assert!(panel.handle_slash_command("/selfdev fix this", cx));
    });
    assert!(
        matches!(commands.try_recv(), Ok(Command::QueuePrompt { prompt, .. })
        if prompt.content == "/skill:selfdev fix this" && prompt.active_skill.is_none())
    );
}

#[gpui::test]
fn late_skill_catalog_does_not_pin_a_one_off_skill(cx: &mut gpui::TestAppContext) {
    let (bridge, _) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| Panel::new("catalog-race".into(), None, None, bridge, cx));
    panel.update(cx, |panel, cx| {
        panel.skills = vec![("selfdev".into(), "Self development".into())];
        assert!(panel.handle_slash_command("/selfdev", cx));
        panel.apply_event(&ApiEvent::RuntimeCommandResult {
            session_id: "catalog-race".into(),
            command: jcode_sdk::api::RuntimeCommand::Skills,
            data: serde_json::json!({"skills": [{"name":"selfdev","description":"Self development"}], "active_skill": null}),
            message: String::new(),
        }, cx);
        assert!(panel.active_skill.is_none());
    });
}

#[gpui::test]
fn composer_bare_skill_runs_once_without_pinning(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (bridge, commands) = crate::harness::spawn_recording();
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.set_test_bridge(bridge);
        workspace.push_test_panel("bare-skill", cx);
        workspace
    });
    let panel = workspace.read_with(vcx, |workspace, _| workspace.test_panel(0).unwrap());
    panel.update(vcx, |panel, cx| {
        panel.load_history(vec![], vec![], cx);
        panel.skills = vec![("interrogate".into(), "Review the change".into())];
        panel
            .input
            .update(cx, |input, cx| input.set_skills(panel.skills.clone(), cx));
    });
    vcx.update(|window, cx| {
        let handle = panel.read(cx).input.read(cx).editor_focus();
        window.focus(&handle, cx);
    });
    vcx.simulate_input("/interrogate");
    vcx.simulate_keystrokes("enter");
    assert!(
        matches!(commands.try_recv(), Ok(Command::QueuePrompt { prompt, .. })
        if prompt.content == "/skill:interrogate" && prompt.active_skill.is_none()
            && prompt.mode == jcode_sdk::api::QueuedPromptMode::Queue)
    );
    assert!(commands.try_recv().is_err());
    panel.read_with(vcx, |panel, _| assert!(panel.active_skill.is_none()));
}

#[gpui::test]
fn composer_sends_selected_skill_prompt_with_image(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (bridge, commands) = crate::harness::spawn_recording();
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.set_test_bridge(bridge);
        workspace.push_test_panel("skill-composer", cx);
        workspace
    });
    let panel = workspace.read_with(vcx, |workspace, _| workspace.test_panel(0).unwrap());
    panel.update(vcx, |panel, cx| {
        panel.load_history(vec![], vec![], cx);
        panel.skills = vec![("poteto-mode".into(), "Test skill".into())];
        panel
            .input
            .update(cx, |input, cx| input.set_skills(panel.skills.clone(), cx));
    });
    vcx.update(|window, cx| {
        let handle = panel.read(cx).input.read(cx).editor_focus();
        window.focus(&handle, cx);
    });
    vcx.simulate_input("/poteto-mode fix this please");
    panel.update(vcx, |panel, cx| {
        panel.input.update(cx, |input, cx| {
            input.attach_image(
                crate::clipboard_image::ClipboardImage {
                    media_type: "image/png".into(),
                    bytes: include_bytes!("../../../../../assets/previews/image-preview.png")
                        .to_vec(),
                    width: 24,
                    height: 16,
                },
                cx,
            );
        });
    });
    vcx.simulate_keystrokes("enter");
    assert!(
        matches!(commands.try_recv(), Ok(Command::QueuePrompt { prompt, .. })
        if prompt.content.starts_with("/skill:poteto-mode fix this please")
            && prompt.content.contains("[#image 1]") && prompt.images.len() == 1
            && prompt.active_skill.is_none())
    );
}

#[gpui::test]
fn composer_runs_compact_as_a_session_operation(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (bridge, commands) = crate::harness::spawn_recording();
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.set_test_bridge(bridge);
        workspace.push_test_panel("compact-composer", cx);
        workspace
    });
    let panel = workspace.read_with(vcx, |workspace, _| workspace.test_panel(0).unwrap());
    panel.update(vcx, |panel, cx| panel.load_history(vec![], vec![], cx));
    vcx.update(|window, cx| {
        let handle = panel.read(cx).input.read(cx).editor_focus();
        window.focus(&handle, cx);
    });
    vcx.simulate_input("/compact");
    vcx.simulate_keystrokes("enter");
    match commands.try_recv() {
        Ok(Command::SessionOperation {
            session_id,
            operation: SessionOperation::Compact,
        }) => assert_eq!(session_id, "compact-composer"),
        Ok(_) => panic!("received unexpected command"),
        Err(_) => panic!("no command"),
    }
    assert!(commands.try_recv().is_err());
}

#[gpui::test]
fn composer_dispatches_selected_command_even_when_prompts_are_queued(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(crate::input::bind_keys);
    let (bridge, commands) = crate::harness::spawn_recording();
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.set_test_bridge(bridge);
        workspace.push_test_panel("queued-commands", cx);
        workspace
    });
    let panel = workspace.read_with(vcx, |workspace, _| workspace.test_panel(0).unwrap());
    panel.update(vcx, |panel, cx| {
        panel.load_history(vec![], vec![], cx);
        panel.seed_screenshot_queued(1, 0);
    });
    vcx.update(|window, cx| {
        let handle = panel.read(cx).input.read(cx).editor_focus();
        window.focus(&handle, cx);
    });
    vcx.simulate_input("/skills please now");
    vcx.simulate_keystrokes("enter");
    assert!(matches!(
        commands.try_recv(),
        Ok(Command::RuntimeCommand {
            command: jcode_sdk::api::RuntimeCommand::Skills,
            args,
            ..
        }) if args == ["please", "now"]
    ));
}

#[gpui::test]
fn composer_routes_selected_workspace_command(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (bridge, commands) = crate::harness::spawn_recording();
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.set_test_bridge(bridge);
        workspace.push_test_panel("workspace-command", cx);
        workspace
    });
    let panel = workspace.read_with(vcx, |workspace, _| workspace.test_panel(0).unwrap());
    panel.update(vcx, |panel, cx| panel.load_history(vec![], vec![], cx));
    vcx.update(|window, cx| {
        let handle = panel.read(cx).input.read(cx).editor_focus();
        window.focus(&handle, cx);
    });
    vcx.simulate_input("/btw ask please");
    vcx.simulate_keystrokes("enter");
    assert!(
        matches!(commands.try_recv(), Ok(Command::SideQuestion { question, .. }) if question == "ask please")
    );
}

#[gpui::test]
fn composer_btw_with_pasted_image_never_sends_a_main_chat_message(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::input::bind_keys(cx);
        cx.set_global(crate::clipboard_image::TestPasteReader(|| {
            let bytes = include_bytes!("../../../../../assets/previews/image-preview.png");
            Ok(crate::clipboard_image::ClipboardContent::Image(
                crate::clipboard_image::from_bytes("image/png".into(), bytes.to_vec()).unwrap(),
            ))
        }));
    });
    for status in ["idle", "running_tools"] {
        for selected in [false, true] {
            let (bridge, commands) = crate::harness::spawn_recording();
            let (workspace, vcx) = cx.add_window_view(|_, cx| {
                let mut workspace =
                    crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
                workspace.set_test_bridge(bridge);
                workspace.push_test_panel("btw-image", cx);
                workspace
            });
            let panel = workspace.read_with(vcx, |workspace, _| workspace.test_panel(0).unwrap());
            panel.update(vcx, |panel, cx| {
                panel.load_history(vec![], vec![], cx);
                panel.status = status.into();
            });
            vcx.update(|window, cx| {
                let handle = panel.read(cx).input.read(cx).editor_focus();
                window.focus(&handle, cx);
            });
            if selected {
                vcx.simulate_input("/bt");
                vcx.simulate_keystrokes("tab");
                panel.read_with(vcx, |panel, cx| {
                    assert_eq!(panel.input.read(cx).snapshot().content.trim(), "/btw");
                });
                vcx.simulate_input(" ");
            } else {
                vcx.simulate_input("/btw ");
            }
            vcx.simulate_keystrokes("cmd-v");
            vcx.simulate_input(" what is this?");
            vcx.simulate_keystrokes("enter");
            match commands.try_recv() {
                Ok(Command::SideQuestion {
                    session_id,
                    question,
                    images,
                }) => {
                    assert_eq!(session_id, "btw-image");
                    assert!(question.contains("what is this?"), "{question}");
                    assert!(question.contains("[#image 1]"), "{question}");
                    assert_eq!(images.len(), 1);
                    assert_eq!(images[0].0, "image/png");
                    assert!(!images[0].1.is_empty());
                }
                _ => panic!("image /btw must not go to main chat: {status}, selected={selected}"),
            }
            assert!(commands.try_recv().is_err());
        }
    }
}

#[gpui::test]
fn unknown_commands_stay_local_and_do_not_start_model_work(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| Panel::new("unknown-session".into(), None, None, bridge, cx));
    panel.update(cx, |panel, cx| {
        assert!(panel.handle_slash_command("/not-a-command", cx));
        assert!(panel.pending_users.is_empty());
        assert!(matches!(panel.items.last(), Some(Item::Error(message)) if message.message.contains("Unknown command")));
    });
    assert!(commands.try_recv().is_err());
}

#[gpui::test]
fn typed_fork_commands_are_unknown_but_version_still_runs(cx: &mut gpui::TestAppContext) {
    cx.update(crate::bind_workspace_keys);
    cx.update(crate::input::bind_keys);
    let (bridge, commands) = crate::harness::spawn_recording();
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.set_test_bridge(bridge);
        workspace.push_test_panel("fork-command-test", cx);
        workspace
    });
    let panel = workspace.read_with(vcx, |workspace, _| workspace.test_panel(0).unwrap());
    vcx.update(|window, cx| {
        let input = panel.read(cx).input.read(cx);
        window.focus(&input.editor_focus(), cx);
    });
    while commands.try_recv().is_ok() {}

    for name in ["/fast-release", "/subscribe", "/thinking", "/feedback"] {
        vcx.simulate_input(&format!("{name} argument"));
        vcx.simulate_keystrokes("enter");
        panel.read_with(vcx, |panel, _| {
            assert!(
                matches!(panel.items.last(), Some(Item::Error(error))
                if error.message == command_unavailable_message(name)),
                "{name}"
            );
        });
    }
    vcx.simulate_input("/version");
    vcx.simulate_keystrokes("enter");
    panel.read_with(vcx, |panel, _| {
        assert!(matches!(panel.items.last(), Some(Item::Assistant(text)) if text.contains("Jcode Desktop")));
    });
    assert!(commands.try_recv().is_err());
}

#[gpui::test]
fn workflows_dispatch_expanded_prompts_and_preserve_arguments(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| Panel::new("workflow-session".into(), None, None, bridge, cx));
    panel.update(cx, |panel, cx| panel.load_history(vec![], vec![], cx));
    for name in ["/plan", "/test", "/improve", "/refactor", "/triage"] {
        panel.update(cx, |panel, cx| {
            panel.pending_users.clear();
            panel.handle_slash_command(&format!("{name} target 日本語"), cx);
        });
        let Command::Send {
            session_id,
            content,
            images,
            ..
        } = commands.try_recv().unwrap()
        else {
            panic!("{name} did not dispatch a prompt");
        };
        assert_eq!(session_id, "workflow-session");
        assert!(content.contains("target 日本語"));
        assert!(!content.starts_with(name));
        assert!(images.is_empty());
    }
}
