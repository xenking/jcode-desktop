use super::*;

include!("queue_card_tests.rs");

#[gpui::test]
fn effort_command_during_running_turn_is_immediate_not_a_steer(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (bridge, commands) = crate::harness::spawn_recording();
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new("active-session".into(), None, None, bridge, cx);
        panel.history_loaded = true;
        panel.status = "running".into();
        panel.provider = Some("openai".into());
        panel.model = Some("gpt-6.1-sol".into());
        panel
    });
    vcx.update(|window, cx| {
        Panel::connect_input(&panel, cx);
        let handle = panel.read(cx).input.read(cx).editor_focus();
        window.focus(&handle, cx);
    });
    vcx.simulate_input("/effort high");
    vcx.simulate_keystrokes("enter");
    vcx.simulate_keystrokes("enter");
    assert!(matches!(commands.try_recv(), Ok(Command::SessionOperation {
        operation: SessionOperation::SetEffort(level), ..
    }) if level == "high"));
    assert!(commands.try_recv().is_err());
}
use serde_json::json;

#[gpui::test]
fn editing_fifo_prompt_keeps_fifo_mode(cx: &mut gpui::TestAppContext) {
    use jcode_sdk::api::QueuedPromptMode::Queue;
    let (_, vcx, commands) = queue_edit_panel(cx, vec![editing_test_prompt("a", "first", Queue)]);
    let edit = vcx.debug_bounds("remote-queue-edit-0").unwrap();
    vcx.simulate_click(edit.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("queue-edit-mode-fifo").is_some());
    let save = vcx.debug_bounds("queue-edit-save").unwrap();
    vcx.simulate_click(save.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    let sent = drain_commands(&commands);
    assert!(sent.iter().any(
        |command| matches!(command, Command::EditQueuedPrompt { prompt_id, .. } if prompt_id == "a")
    ));
    assert!(
        !sent
            .iter()
            .any(|command| matches!(command, Command::SetQueuedPromptMode { .. }))
    );
}

#[gpui::test]
fn legacy_fifo_combines_when_batch_is_explicit(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| {
        let mut panel = Panel::new("legacy-batch".into(), None, None, bridge, cx);
        panel.history_loaded = true;
        panel.status = "running".into();
        panel
    });
    panel.update(cx, |panel, cx| {
        panel.submit_or_queue(
            "first [#image 1]".into(),
            vec![("image/png".into(), "one".into())],
            true,
            cx,
        );
        panel.submit_or_queue(
            "second [#image 1]".into(),
            vec![("image/png".into(), "two".into())],
            true,
            cx,
        );
        panel.interrupt_queue_section(jcode_sdk::api::QueuedPromptMode::Queue, cx);
    });
    assert!(
        matches!(commands.try_recv(), Ok(Command::Send { content, images, .. }) if content == "first [#image 1]\n\nsecond [#image 2]" && images.len() == 2 && images[0].1 == "one" && images[1].1 == "two")
    );
    assert!(commands.try_recv().is_err());
}

#[gpui::test]
fn legacy_fifo_does_not_merge_without_explicit_batch(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| {
        let mut panel = Panel::new("legacy-fifo".into(), None, None, bridge, cx);
        panel.history_loaded = true;
        panel.status = "running".into();
        panel
    });
    panel.update(cx, |panel, cx| {
        panel.submit_or_queue(
            "first".into(),
            vec![("image/png".into(), "one".into())],
            true,
            cx,
        );
        panel.submit_or_queue(
            "second".into(),
            vec![("image/png".into(), "two".into())],
            true,
            cx,
        );
        panel.status = "idle".into();
        panel.send_queued_prompts(cx);
    });
    assert!(
        matches!(commands.try_recv(), Ok(Command::Send { content, images, .. }) if content == "first" && images[0].1 == "one")
    );
    panel.read_with(cx, |panel, _| {
        assert_eq!(panel.prompt_queue.prompts.len(), 1);
        assert_eq!(panel.prompt_queue.prompts[0].content, "second");
        assert_eq!(panel.prompt_queue.prompts[0].images[0].1, "two");
    });
    assert!(commands.try_recv().is_err());
}

#[gpui::test]
fn ctrl_enter_queues_two_fifo_prompts_until_explicit_batch(cx: &mut gpui::TestAppContext) {
    use jcode_sdk::api::QueuedPromptMode::Queue;
    cx.update(crate::input::bind_keys);
    let (bridge, commands) = crate::harness::spawn_recording();
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new("fifo-test".into(), None, None, bridge, cx);
        panel.history_loaded = true;
        panel.status = "running".into();
        panel.prompt_queue.remote_supported = true;
        panel
    });
    vcx.update(|window, cx| {
        Panel::connect_input(&panel, cx);
        window.focus(&panel.read(cx).input.read(cx).editor_focus(), cx);
    });
    for text in ["first", "second"] {
        vcx.simulate_input(text);
        vcx.simulate_keystrokes("ctrl-enter");
    }
    vcx.run_until_parked();
    let prompts: Vec<_> = (0..2)
        .map(|_| match commands.try_recv().unwrap() {
            Command::QueuePrompt { prompt, .. } => prompt,
            _ => panic!("expected queue command"),
        })
        .collect();
    assert_eq!(
        prompts
            .iter()
            .map(|p| p.content.as_str())
            .collect::<Vec<_>>(),
        ["first", "second"]
    );
    assert!(prompts.iter().all(|p| p.mode == Queue));
    assert!(
        commands.try_recv().is_err(),
        "queueing does not interrupt or batch"
    );
    assert!(vcx.debug_bounds("queue-section-fifo").is_some());
    let send = vcx.debug_bounds("queue-send-all-fifo").expect("send batch");
    vcx.simulate_click(send.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        matches!(commands.try_recv(), Ok(Command::InterruptQueuedPrompts { ids, .. }) if ids == prompts.iter().map(|p| p.client_id.clone()).collect::<Vec<_>>())
    );
}

#[gpui::test]
fn queued_skill_is_preserved_per_prompt_in_daemon_queue(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| {
        let mut panel = Panel::new("queued-skills".into(), None, None, bridge, cx);
        panel.history_loaded = true;
        panel.prompt_queue.remote_supported = true;
        panel.status = "running".into();
        panel
    });
    panel.update(cx, |panel, cx| {
        panel.active_skill = Some("poteto-mode".into());
        panel.submit_or_queue("first".into(), vec![], true, cx);
        panel.active_skill = Some("selfdev".into());
        panel.submit_or_queue("second".into(), vec![], true, cx);
    });
    assert!(
        matches!(commands.try_recv(), Ok(Command::QueuePrompt { prompt, .. })
        if prompt.content == "first" && prompt.active_skill.as_deref() == Some("poteto-mode"))
    );
    assert!(
        matches!(commands.try_recv(), Ok(Command::QueuePrompt { prompt, .. })
        if prompt.content == "second" && prompt.active_skill.as_deref() == Some("selfdev"))
    );
}

#[gpui::test]
fn restored_unconfirmed_remote_prompt_retries_with_same_id(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let source = cx.new(|cx| {
        let mut panel = Panel::new("queue-restore".into(), None, None, bridge, cx);
        panel
            .prompt_queue
            .pending_remote
            .push(jcode_sdk::api::QueuedPrompt {
                client_id: "restore-id".into(),
                active_skill: Some("poteto-mode".into()),
                content: "keep me".into(),
                images: vec![],
                attachments: vec![],
                mode: jcode_sdk::api::QueuedPromptMode::Steer,
                editing: false,
            });
        panel
    });
    let bytes = source.read_with(cx, |panel, cx| {
        serde_json::to_vec(&panel.snapshot(cx)).unwrap()
    });
    let snapshot: PanelSnapshot = serde_json::from_slice(&bytes).unwrap();
    source.update(cx, |panel, cx| {
        panel.restore_snapshot(snapshot, cx);
        panel.apply(&event(json!({"ev":"queued_prompts", "prompts":[]})), cx);
    });
    assert!(
        matches!(commands.try_recv(), Ok(Command::QueuePrompt { prompt, .. }) if prompt.client_id == "restore-id" && prompt.content == "keep me" && prompt.active_skill.as_deref() == Some("poteto-mode"))
    );
}

#[gpui::test]
fn pending_remote_steer_does_not_offer_retry_before_failure(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new("queue-pending".into(), None, None, bridge, cx);
        panel.prompt_queue.remote_supported = true;
        panel
            .prompt_queue
            .pending_remote
            .push(jcode_sdk::api::QueuedPrompt {
                client_id: "pending-id".into(),
                active_skill: None,
                content: "pending".into(),
                images: vec![],
                attachments: vec![],
                mode: jcode_sdk::api::QueuedPromptMode::Steer,
                editing: false,
            });
        panel
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("queue-section-steer").is_some());
    assert!(
        vcx.debug_bounds("queue-send-control").is_none(),
        "in-flight send is not a failure"
    );
    panel.update(vcx, |panel, cx| {
        panel.queue_prompt_failed("pending-id", "connection lost".into(), cx)
    });
    vcx.run_until_parked();
    let retry = vcx
        .debug_bounds("queue-send-control")
        .expect("real failure offers Retry");
    panel.read_with(vcx, |panel, _| {
        assert_eq!(
            panel.prompt_queue.remote_failures["pending-id"],
            "connection lost"
        )
    });
    vcx.simulate_click(retry.center(), Default::default());
    vcx.run_until_parked();
    assert!(
        matches!(commands.try_recv(), Ok(Command::QueuePrompt { prompt, .. }) if prompt.client_id == "pending-id")
    );
    assert!(vcx.debug_bounds("queue-send-control").is_none());
}

#[gpui::test]
fn unconfirmed_steer_survives_serialized_panel_snapshot(cx: &mut gpui::TestAppContext) {
    let panel = cx.new(|cx| {
        let mut panel = Panel::new(
            "queue-persist".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        panel.history_loaded = true;
        panel.status = "running".into();
        panel
    });
    let snapshot = panel.update(cx, |panel, cx| {
        panel.submit_or_queue("preserve this steer".into(), vec![], false, cx);
        serde_json::to_vec(&panel.snapshot(cx)).unwrap()
    });
    let restored: PanelSnapshot = serde_json::from_slice(&snapshot).unwrap();
    let other = cx.new(|cx| {
        Panel::new(
            "queue-persist".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        )
    });
    other.update(cx, |panel, cx| {
        panel.restore_snapshot(restored, cx);
        assert_eq!(
            panel.steered_prompt_count(),
            1,
            "unconfirmed steering must survive quit and relaunch"
        );
    });
}

#[gpui::test]
fn peer_prompts_and_skill_reminder_survive_live_and_history(cx: &mut gpui::TestAppContext) {
    let panel = cx.new(|cx| {
        let mut panel = Panel::new(
            "queue-test".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        panel.history_loaded = true;
        panel
    });
    panel.update(cx, |panel, cx| {
        for content in ["plain external prompt", "begin the task"] {
            panel.apply(
                &event(json!({"ev":"peer_user_message", "content":content})),
                cx,
            );
        }
        let users: Vec<_> = panel
            .items
            .iter()
            .filter_map(|item| match item {
                Item::User(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(users, ["plain external prompt", "begin the task"]);
    });
    let restored = cx.new(|cx| {
        Panel::new(
            "queue-test".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        )
    });
    restored.update(cx, |panel, cx| {
        let messages = serde_json::from_value(json!([
            {"role":"user", "content":"plain external prompt"},
            {"role":"assistant", "content":"answer"},
            {"role":"system", "content":"skill instructions"},
            {"role":"user", "content":"begin the task"}
        ]))
        .unwrap();
        panel.load_history(messages, vec![], cx);
        let users: Vec<_> = panel
            .items
            .iter()
            .filter_map(|item| match item {
                Item::User(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(users, ["plain external prompt", "begin the task"]);
        assert!(
            !panel.items.iter().any(
                |item| matches!(item, Item::User(text) if text.contains("skill instructions"))
            )
        );
    });
}

#[gpui::test]
fn external_steer_is_visible_live_and_after_history_reload(cx: &mut gpui::TestAppContext) {
    let panel = cx.new(|cx| {
        let mut panel = Panel::new(
            "queue-test".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        panel.history_loaded = true;
        panel
    });
    panel.update(cx, |panel, cx| {
        panel.apply(&event(json!({"ev":"text_delta", "text":"before"})), cx);
        panel.apply(&event(json!({"ev":"soft_interrupt_injected", "content":"steer from another client", "point":"D", "client_ids":[]})), cx);
        panel.apply(&event(json!({"ev":"text_delta", "text":"after"})), cx);
        panel.flush_streaming();
        assert!(panel.items.iter().any(|i| matches!(i, Item::User(text) if text == "steer from another client")));
        let index = panel.items.iter().position(|i| matches!(i, Item::User(text) if text == "steer from another client")).unwrap();
        assert!(panel.items[..index].iter().any(|i| matches!(i, Item::Assistant(text) if text == "before")));
        assert!(panel.items[index + 1..].iter().any(|i| matches!(i, Item::Assistant(text) if text == "after")));
    });
    let restored = cx.new(|cx| {
        Panel::new(
            "queue-test".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        )
    });
    restored.update(cx, |panel, cx| {
        let messages = serde_json::from_value(json!([
            {"role":"assistant","content":"before"}, {"role":"user","content":"steer from another client"},
            {"role":"assistant","content":"after"}
        ])).unwrap();
        panel.load_history(messages, vec![], cx);
        assert!(panel.items.iter().any(|i| matches!(i, Item::User(text) if text == "steer from another client")));
    });
}

#[gpui::test]
fn external_injection_is_idempotent_and_system_injections_are_not_prompts(
    cx: &mut gpui::TestAppContext,
) {
    let panel = cx.new(|cx| {
        Panel::new(
            "queue-test".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        )
    });
    panel.update(cx, |panel, cx| {
        let injected = event(json!({"ev":"soft_interrupt_injected", "content":"external steer", "point":"D", "client_ids":["foreign-1"]}));
        panel.apply(&injected, cx);
        panel.apply(&injected, cx);
        panel.apply(&event(json!({"ev":"soft_interrupt_injected", "content":"internal", "point":"D", "display_role":"system", "client_ids":[]})), cx);
        assert_eq!(panel.items.iter().filter(|item| matches!(item, Item::User(text) if text == "external steer")).count(), 1);
        assert!(!panel.items.iter().any(|item| matches!(item, Item::User(text) if text == "internal")));
    });
}

#[gpui::test]
fn tagged_steer_waits_for_its_own_delivery_even_when_a_peer_sends_identical_text(
    cx: &mut gpui::TestAppContext,
) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| Panel::new("queue-test".into(), None, None, bridge, cx));
    panel.update(cx, |panel, cx| {
        panel.test_load_empty_history(cx);
        while commands.try_recv().is_ok() {}
        panel.status = "running".into();
        panel.send_prompt_with_skill_files("same text".into(), vec![], vec![], None, false, cx);
        let Ok(Command::Send { client_id: Some(id), .. }) = commands.try_recv() else {
            panic!("the local steer must carry a correlation ID");
        };
        let received = |id: &str| event(json!({
            "ev":"soft_interrupt_injected", "content":"same text", "point":"D", "client_ids":[id]
        }));
        panel.apply(&received("foreign"), cx);
        assert_eq!(panel.steered_prompt_count(), 1);
        panel.apply(&received(&id), cx);
        assert_eq!(panel.steered_prompt_count(), 0);
        assert_eq!(panel.items.iter().filter(|item| matches!(item, Item::User(text) if text == "same text")).count(), 2);
    });
}

#[gpui::test]
fn mixed_known_and_external_injection_keeps_all_text(cx: &mut gpui::TestAppContext) {
    let panel = cx.new(|cx| {
        Panel::new(
            "queue-test".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        )
    });
    panel.update(cx, |panel, cx| {
        panel.prompt_queue.pending_remote.push(jcode_sdk::api::QueuedPrompt {
            client_id: "known".into(), active_skill: None, content: "local".into(), images: vec![], attachments: vec![],
            mode: jcode_sdk::api::QueuedPromptMode::Steer, editing: false,
        });
        panel.apply(&event(json!({"ev":"soft_interrupt_injected", "content":"local\n\nexternal", "point":"D", "client_ids":["known", "foreign"]})), cx);
        assert!(panel.items.iter().any(|item| matches!(item, Item::User(text) if text.contains("external"))));
    });
}

#[gpui::test]
fn active_empty_queue_has_no_default_mode_label(cx: &mut gpui::TestAppContext) {
    let (_panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new(
            "empty-queue".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        panel.status = "running".into();
        panel.prompt_queue.remote_supported = true;
        panel
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("queue-default-mode").is_none());
    assert!(vcx.debug_bounds("queue-section-steer").is_none());
}

#[gpui::test]
fn queued_image_uses_chip_and_opens_preview(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new(
            "queue-image".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        panel.prompt_queue.waiting_for_connection = true;
        let image = super::image_preview::fixture_image();
        panel.prompt_queue.prompts.push(QueuedPrompt {
            legacy_steer_id: None,
            content: "Look [#image 1] here".into(),
            active_skill: None,
            images: vec![(image.media_type, image.data)],
            files: vec![],
            after_yield: true,
            fifo_queue: false,
            send_now: false,
        });
        panel
    });
    vcx.run_until_parked();
    let chip = vcx
        .debug_bounds("queue-image-chip")
        .expect("image is a chip, not marker text");
    assert!(vcx.debug_bounds("queue-image-thumbnail").is_some());
    assert!(vcx.debug_bounds("queue-image-label").is_some());
    vcx.simulate_click(chip.center(), Default::default());
    vcx.run_until_parked();
    assert!(panel.read_with(vcx, |panel, _| panel.image_preview.is_some()));
}

#[gpui::test]
fn remote_and_steered_queue_images_use_same_chip(cx: &mut gpui::TestAppContext) {
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new(
            "queue-image-paths".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        );
        panel.status = "running".into();
        panel.prompt_queue.remote_supported = true;
        let image = super::image_preview::fixture_image();
        panel
            .prompt_queue
            .remote
            .push(jcode_sdk::api::QueuedPrompt {
                client_id: "remote-image".into(),
                active_skill: None,
                content: "Look [#image 1]".into(),
                images: vec![(image.media_type, image.data)],
                attachments: vec![],
                mode: jcode_sdk::api::QueuedPromptMode::Steer,
                editing: false,
            });
        panel
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("queue-image-thumbnail").is_some());
    let chip = vcx.debug_bounds("queue-image-chip").unwrap();
    vcx.simulate_click(chip.center(), Default::default());
    vcx.run_until_parked();
    assert!(panel.read_with(vcx, |panel, _| panel.image_preview.is_some()));
    panel.update(vcx, |panel, cx| {
        let remote = panel.prompt_queue.remote.pop().unwrap();
        panel.image_preview = None;
        panel.prompt_queue.steered.push(QueuedPrompt {
            legacy_steer_id: None,
            content: remote.content,
            active_skill: None,
            images: remote.images,
            files: vec![],
            after_yield: false,
            fifo_queue: false,
            send_now: false,
        });
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("steered-prompt-0").is_some());
    assert!(vcx.debug_bounds("queue-image-thumbnail").is_some());
    let chip = vcx.debug_bounds("queue-image-chip").unwrap();
    vcx.simulate_click(chip.center(), Default::default());
    vcx.run_until_parked();
    assert!(panel.read_with(vcx, |panel, _| panel.image_preview.is_some()));
}

#[test]
fn queue_edit_rejects_unrestorable_attachments() {
    let attachment = jcode_sdk::api::Attachment::PastedText {
        text: "must not disappear".into(),
        anchor: None,
    };
    assert!(Files::restorable(&[attachment]).is_none());
}

#[gpui::test]
fn queued_file_reaches_daemon_without_losing_bytes(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| {
        let mut panel = Panel::new("queue-file".into(), None, None, bridge, cx);
        panel.history_loaded = true;
        panel.status = "running".into();
        panel.prompt_queue.remote_supported = true;
        panel
    });
    panel.update(cx, |panel, cx| {
        panel.submit_or_queue_with_files(
            "Read notes".into(),
            vec![],
            vec![crate::input::SubmittedAttachment::File(
                crate::input::SubmittedFile {
                    name: "notes.txt".into(),
                    mime: "text/plain".into(),
                    size: 3,
                    data: "YWJj".into(),
                },
            )],
            true,
            cx,
        );
    });
    let prompt = match commands.try_recv().unwrap() {
        Command::QueuePrompt { prompt, .. } => prompt,
        _ => panic!("expected queued prompt"),
    };
    let prompt = serde_json::to_value(prompt).unwrap();
    assert_eq!(prompt["attachments"][0]["name"], "notes.txt");
    assert_eq!(prompt["attachments"][0]["data"], "YWJj");
}

#[gpui::test]
fn daemon_queue_modes_and_pickup_are_not_duplicated(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| {
        let mut panel = Panel::new("queue-test".into(), None, None, bridge, cx);
        panel.history_loaded = true;
        panel.status = "running".into();
        panel
    });
    panel.update(cx, |panel, cx| {
        panel.apply(&event(json!({"ev":"queued_prompts", "prompts":[]})), cx);
        panel.submit_or_queue("steer me".into(), vec![], false, cx);
        panel.submit_or_queue("afterwards".into(), vec![], true, cx);
    });
    let first = match commands.try_recv().unwrap() {
        Command::QueuePrompt { prompt, .. } => prompt,
        _ => panic!("expected queued prompt"),
    };
    let second = match commands.try_recv().unwrap() {
        Command::QueuePrompt { prompt, .. } => prompt,
        _ => panic!("expected queued prompt"),
    };
    assert_eq!(first.mode, jcode_sdk::api::QueuedPromptMode::Steer);
    assert_eq!(second.mode, jcode_sdk::api::QueuedPromptMode::Queue);
    panel.update(cx, |panel, cx| {
        panel.apply(&event(json!({"ev":"queued_prompts", "prompts":[first, second]})), cx);
        panel.apply(&event(json!({"ev":"soft_interrupt_injected", "content":"steer me", "point":"D", "client_ids":[first.client_id]})), cx);
        panel.apply(&event(json!({"ev":"soft_interrupt_injected", "content":"steer me", "point":"D", "client_ids":[first.client_id]})), cx);
    });
    panel.read_with(cx, |panel, _| {
        assert_eq!(panel.prompt_queue.remote.len(), 1);
        assert!(panel.prompt_queue.pending_remote.is_empty());
        assert_eq!(
            panel
                .items
                .iter()
                .filter(|item| matches!(item, Item::User(text) if text == "steer me"))
                .count(),
            1
        );
    });
}

#[gpui::test]
fn prompt_before_history_and_queue_handshake_does_not_use_legacy_send(
    cx: &mut gpui::TestAppContext,
) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| Panel::new("queue-test".into(), None, None, bridge, cx));
    panel.update(cx, |panel, cx| {
        assert!(!panel.history_loaded);
        panel.submit_or_queue("early send".into(), vec![], false, cx);
    });
    assert!(
        commands.try_recv().is_err(),
        "must not issue legacy Send before queue support is known"
    );
    panel.update(cx, |panel, cx| {
        panel.apply(&event(json!({"ev":"queued_prompts", "prompts":[]})), cx);
        panel.history_loaded = true;
        panel.status = "running".into();
        panel.send_queued_prompts(cx);
    });
    assert!(
        matches!(commands.try_recv(), Ok(Command::QueuePrompt { prompt, .. }) if prompt.content == "early send" && prompt.mode == jcode_sdk::api::QueuedPromptMode::Steer)
    );
}

#[gpui::test]
fn pending_connection_prompts_remain_separate_daemon_turns(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| {
        let mut panel = Panel::new("queue-test".into(), None, None, bridge, cx);
        panel.history_loaded = true;
        panel.status = "connected".into();
        panel.prompt_queue.remote_supported = true;
        panel.prompt_queue.waiting_for_connection = true;
        panel.prompt_queue.prompts = vec![
            QueuedPrompt {
                legacy_steer_id: None,
                content: "one".into(),
                active_skill: None,
                images: vec![],
                files: vec![],
                after_yield: true,
                fifo_queue: false,
                send_now: false,
            },
            QueuedPrompt {
                legacy_steer_id: None,
                content: "two".into(),
                active_skill: None,
                images: vec![],
                files: vec![],
                after_yield: true,
                fifo_queue: false,
                send_now: false,
            },
        ];
        panel
    });
    panel.update(cx, |panel, cx| panel.send_queued_prompts(cx));
    for expected in ["one", "two"] {
        assert!(
            matches!(commands.try_recv(), Ok(Command::QueuePrompt { prompt, .. }) if prompt.content == expected && prompt.mode == jcode_sdk::api::QueuedPromptMode::AfterYield)
        );
    }
}

#[gpui::test]
fn configurable_default_applies_to_active_turn_and_survives_restore(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| {
        let mut panel = Panel::new("queue-test".into(), None, None, bridge, cx);
        panel.history_loaded = true;
        panel.status = "running".into();
        panel.set_default_send_after_yield(true, cx);
        let saved = serde_json::to_string(&panel.prompt_queue).unwrap();
        panel.prompt_queue = serde_json::from_str(&saved).unwrap();
        panel
    });
    panel.update(cx, |panel, cx| {
        panel.apply(&event(json!({"ev":"queued_prompts", "prompts":[]})), cx);
        panel.submit_or_queue("configured default".into(), vec![], false, cx);
    });
    assert!(
        matches!(commands.try_recv(), Ok(Command::QueuePrompt { prompt, .. }) if prompt.mode == jcode_sdk::api::QueuedPromptMode::AfterYield)
    );
}

#[gpui::test]
fn send_after_turn_done_still_uses_atomic_daemon_queue(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| {
        let mut panel = Panel::new("queue-test".into(), None, None, bridge, cx);
        panel.history_loaded = true;
        panel.status = "running".into();
        panel
    });
    panel.update(cx, |panel, cx| {
        panel.apply(&event(json!({"ev":"queued_prompts", "prompts":[]})), cx);
        panel.apply(&event(json!({"ev":"turn_done"})), cx);
        panel.apply(&event(json!({"ev":"session_status", "status":"idle"})), cx);
        panel.submit_or_queue("race prompt".into(), vec![], false, cx);
    });
    let prompt = match commands.try_recv() {
        Ok(Command::QueuePrompt { prompt, .. }) => prompt,
        _ => panic!("expected atomic queue submission"),
    };
    assert_eq!(prompt.content, "race prompt");
    assert_eq!(prompt.mode, jcode_sdk::api::QueuedPromptMode::Steer);
    panel.update(cx, |panel, cx| {
        panel.apply(&event(json!({"ev":"soft_interrupt_injected", "content":"race prompt", "point":"turn_start", "client_ids":[prompt.client_id]})), cx);
        assert!(panel.activity_active(), "queued turn must show as running before model output");
    });
}

#[gpui::test]
fn retry_after_reload_does_not_duplicate_delivered_history(cx: &mut gpui::TestAppContext) {
    let (bridge, _) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| {
        let mut panel = Panel::new("queue-test".into(), None, None, bridge, cx);
        panel.history_loaded = true;
        panel.items.push(Item::User("already delivered".into()));
        panel
            .prompt_queue
            .pending_remote
            .push(jcode_sdk::api::QueuedPrompt {
                client_id: "lost-ack".into(),
                active_skill: None,
                content: "already delivered".into(),
                images: vec![],
                attachments: vec![],
                mode: jcode_sdk::api::QueuedPromptMode::AfterYield,
                editing: false,
            });
        panel
    });
    panel.update(cx, |panel, cx| {
        panel.apply(&event(json!({"ev":"soft_interrupt_injected", "content":"already delivered", "point":"already_delivered", "client_ids":["lost-ack"]})), cx);
        assert!(panel.prompt_queue.pending_remote.is_empty());
        assert_eq!(panel.items.iter().filter(|item| matches!(item, Item::User(text) if text == "already delivered")).count(), 1);
    });
}

#[gpui::test]
fn retry_keeps_a_new_prompt_identical_to_older_history(cx: &mut gpui::TestAppContext) {
    let (bridge, _) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| {
        let mut panel = Panel::new("queue-test".into(), None, None, bridge, cx);
        panel.history_loaded = true;
        panel.items.push(Item::User("repeat".into()));
        panel
            .prompt_queue
            .pending_remote
            .push(jcode_sdk::api::QueuedPrompt {
                client_id: "new-repeat".into(),
                active_skill: None,
                content: "repeat".into(),
                images: vec![],
                attachments: vec![],
                mode: jcode_sdk::api::QueuedPromptMode::AfterYield,
                editing: false,
            });
        panel
            .prompt_queue
            .pending_remote_history_counts
            .insert("new-repeat".into(), 1);
        panel
    });
    panel.update(cx, |panel, cx| {
        panel.apply(&event(json!({"ev":"soft_interrupt_injected", "content":"repeat", "point":"already_delivered", "client_ids":["new-repeat"]})), cx);
        assert_eq!(panel.items.iter().filter(|item| matches!(item, Item::User(text) if text == "repeat")).count(), 2);
    });
}

fn automation_receipt(id: &str, point: &str) -> ApiEvent {
    event(json!({
        "ev": "soft_interrupt_injected",
        "content": "Review the changes",
        "author": {"kind": "automation", "source": "review-hub"},
        "display_role": "system",
        "point": point,
        "client_ids": [id],
        "timestamp_ms": 1_800_000_000_000_i64,
    }))
}

fn assert_automation_rows(panel: &Panel, expected: usize) {
    let rows = panel.transcript_render_rows_with_display(&crate::config::display());
    assert_eq!(
        rows.len(),
        expected,
        "each automation delivery has one visible row"
    );
    for row in rows {
        assert!(
            matches!(&panel.items[row.index], Item::AgentMessage { from_name: Some(name), message, .. }
            if name == "Automation review-hub" && message == "Review the changes")
        );
    }
}

#[gpui::test]
fn replayed_automation_receipt_does_not_duplicate_live_prompt(cx: &mut gpui::TestAppContext) {
    let panel = cx.new(|cx| {
        Panel::new(
            "queue-test".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        )
    });
    panel.update(cx, |panel, cx| {
        panel.set_clean_chat(Some(true), cx);
        panel.apply(&automation_receipt("review-1", "turn_start"), cx);
        assert_automation_rows(panel, 1);
        panel.apply(&automation_receipt("review-1", "turn_start"), cx);
        panel.apply(&automation_receipt("review-1", "already_delivered"), cx);
        assert_automation_rows(panel, 1);
        panel.apply(&automation_receipt("review-2", "turn_start"), cx);
        assert_automation_rows(panel, 2);
    });
}

#[gpui::test]
fn already_delivered_automation_receipt_does_not_duplicate_restored_history(
    cx: &mut gpui::TestAppContext,
) {
    let panel = cx.new(|cx| {
        Panel::new(
            "queue-test".into(),
            None,
            None,
            crate::harness::spawn_inert(),
            cx,
        )
    });
    panel.update(cx, |panel, cx| {
        panel.set_clean_chat(Some(true), cx);
        panel.load_history(
            vec![jcode_sdk::HistoryMessage {
                id: None,
                role: "user".into(),
                content: "Review the changes".into(),
                author: Some(jcode_session_types::MessageAuthor::Automation {
                    source: "review-hub".into(),
                }),
                timestamp_ms: Some(1_800_000_000_000),
                attachments: Vec::new(),
                response_stats: None,
                tool: None,
                ask: None,
                memory: None,
            }],
            vec![],
            cx,
        );
        assert_automation_rows(panel, 1);
        panel.apply(&automation_receipt("review-1", "already_delivered"), cx);
        assert_automation_rows(panel, 1);

        let mut later = automation_receipt("review-2", "already_delivered");
        if let ApiEvent::SoftInterruptInjected { timestamp_ms, .. } = &mut later {
            *timestamp_ms = Some(1_800_000_001_000);
        }
        panel.apply(&later, cx);
        assert_automation_rows(panel, 2);
    });
}

fn event(mut value: serde_json::Value) -> ApiEvent {
    if value.get("session_id").is_none() {
        value["session_id"] = json!("queue-test");
    }
    serde_json::from_value(value).unwrap()
}

#[gpui::test]
fn queue_sections_group_modes_and_keep_row_actions_in_order(cx: &mut gpui::TestAppContext) {
    use jcode_sdk::api::QueuedPromptMode::{AfterYield, Steer};
    let (_, vcx, _) = queue_edit_panel(
        cx,
        vec![
            editing_test_prompt("a", "first after yield", AfterYield),
            editing_test_prompt("b", "first steer", Steer),
            editing_test_prompt("c", "second after yield", AfterYield),
            editing_test_prompt("d", "second steer", Steer),
        ],
    );
    let mut bounds = |selector: &'static str| vcx.debug_bounds(selector).unwrap();
    let steer = bounds("queue-section-steer");
    let after_yield = bounds("queue-section-after-yield");
    assert!(steer.bottom() <= after_yield.top());
    for (section, [first, second, send, edit, delete]) in [
        (
            steer,
            [
                "remote-queue-row-1",
                "remote-queue-row-3",
                "queue-row-send-now-1",
                "remote-queue-edit-1",
                "remote-queue-delete-1",
            ],
        ),
        (
            after_yield,
            [
                "remote-queue-row-0",
                "remote-queue-row-2",
                "queue-row-send-now-0",
                "remote-queue-edit-0",
                "remote-queue-delete-0",
            ],
        ),
    ] {
        let first_row = bounds(first);
        let second_row = bounds(second);
        assert!(section.top() < first_row.top());
        assert!(first_row.bottom() <= second_row.top());
        assert!(second_row.bottom() <= section.bottom());
        let (send, edit, delete) = (bounds(send), bounds(edit), bounds(delete));
        assert!(send.right() <= edit.left() && edit.right() <= delete.left());
        assert!(first_row.right() - delete.right() <= px(8.));
    }
}

#[gpui::test]
fn queue_row_send_promotes_after_yield_and_interrupts_only_the_steered_row(
    cx: &mut gpui::TestAppContext,
) {
    use jcode_sdk::api::QueuedPromptMode::{AfterYield, Steer};
    let (_, vcx, commands) = queue_edit_panel(
        cx,
        vec![
            editing_test_prompt("a", "first", AfterYield),
            editing_test_prompt("b", "second", Steer),
            editing_test_prompt("c", "third", Steer),
        ],
    );
    let after_yield = vcx.debug_bounds("queue-row-send-now-0").unwrap();
    vcx.simulate_click(after_yield.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        matches!(commands.try_recv(), Ok(Command::SetQueuedPromptMode { client_id, mode: Steer, .. }) if client_id == "a")
    );
    let steer = vcx.debug_bounds("queue-row-send-now-1").unwrap();
    vcx.simulate_click(steer.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        matches!(commands.try_recv(), Ok(Command::InterruptQueuedPrompt { client_id, .. }) if client_id == "b")
    );
    assert!(commands.try_recv().is_err());
}

#[gpui::test]
fn queue_send_all_now_only_interrupts_its_own_section(cx: &mut gpui::TestAppContext) {
    use jcode_sdk::api::QueuedPromptMode::{AfterYield, Steer};
    let (_, vcx, commands) = queue_edit_panel(
        cx,
        vec![
            editing_test_prompt("a", "first", AfterYield),
            editing_test_prompt("b", "second", Steer),
            editing_test_prompt("c", "third", AfterYield),
        ],
    );
    for (selector, expected) in [
        ("queue-send-all-steer", vec!["b"]),
        ("queue-send-all-after-yield", vec!["a", "c"]),
    ] {
        let send = vcx.debug_bounds(selector).unwrap();
        vcx.simulate_click(send.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(
            matches!(commands.try_recv(), Ok(Command::InterruptQueuedPrompts { ids, .. }) if ids == expected)
        );
    }
    assert!(commands.try_recv().is_err());
}

#[gpui::test]
fn queue_send_all_keeps_unconfirmed_text_and_deduplicates_image_receipts(
    cx: &mut gpui::TestAppContext,
) {
    use jcode_sdk::api::QueuedPromptMode::Steer;
    let mut image = editing_test_prompt("image", "", Steer);
    image.images.push(("image/png".into(), "aW1hZ2U=".into()));
    let (panel, vcx, commands) = queue_edit_panel(
        cx,
        vec![
            image,
            editing_test_prompt("text", "independent text", Steer),
        ],
    );
    let send = vcx.debug_bounds("queue-send-all-steer").unwrap();
    vcx.simulate_click(send.center(), Default::default());
    vcx.run_until_parked();
    assert!(
        matches!(commands.try_recv(), Ok(Command::InterruptQueuedPrompts { ids, refresh_first: false, .. })
        if ids == ["image", "text"])
    );

    panel.update(vcx, |panel, cx| {
        panel.apply(&event(json!({"ev":"queued_prompts", "prompts":[]})), cx);
        let delivered = event(json!({"ev":"soft_interrupt_injected", "content":"", "point":"turn_start", "client_ids":["image"]}));
        panel.apply(&delivered, cx);
        panel.apply(&delivered, cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("queue-send-all-steer").is_none());

    let snapshot = panel.read_with(vcx, |panel, cx| {
        serde_json::from_slice(&serde_json::to_vec(&panel.snapshot(cx)).unwrap()).unwrap()
    });
    panel.update(vcx, |panel, cx| {
        panel.restore_snapshot(snapshot, cx);
        panel.apply(&event(json!({"ev":"queued_prompts", "prompts":[]})), cx);
    });
    vcx.run_until_parked();
    assert!(
        commands.try_recv().is_err(),
        "reload must not resend unknown delivery"
    );

    let retry = vcx
        .debug_bounds("queue-send-control")
        .expect("uncertain text remains recoverable");
    vcx.simulate_click(retry.center(), Default::default());
    vcx.run_until_parked();
    assert!(
        matches!(commands.try_recv(), Ok(Command::QueuePrompt { prompt, .. })
        if prompt.client_id == "text")
    );
    assert!(commands.try_recv().is_err());

    panel.update(vcx, |panel, cx| {
        let delivered = event(
            json!({"ev":"soft_interrupt_injected", "point":"turn_start", "client_ids":["text"]}),
        );
        panel.apply(&delivered, cx);
        panel.apply(&delivered, cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("queue-section-steer").is_none());
    panel.read_with(vcx, |panel, _| {
        assert_eq!(
            panel
                .items
                .iter()
                .filter(|item| matches!(item, Item::Image(_)))
                .count(),
            1
        );
        assert_eq!(
            panel
                .items
                .iter()
                .filter(|item| matches!(item, Item::User(text) if text == "independent text"))
                .count(),
            1
        );
    });
}

#[gpui::test]
fn retry_missing_pending_prompt_requeues_once_with_same_id(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, commands) = queue_edit_panel(cx, vec![]);
    panel.update(vcx, |panel, cx| {
        panel.submit_or_queue("did this arrive?".into(), vec![], false, cx);
    });
    let Ok(Command::QueuePrompt { prompt, .. }) = commands.try_recv() else {
        panic!("initial prompt must be submitted");
    };
    let id = prompt.client_id;
    panel.update(vcx, |panel, cx| panel.interrupt_all_queued_prompts(cx));
    assert!(
        matches!(commands.try_recv(), Ok(Command::InterruptQueuedPrompts { ids, .. })
        if ids == [id.clone()])
    );
    panel.update(vcx, |panel, cx| {
        panel.queue_prompt_failed(&id, "lost acknowledgement".into(), cx);
        panel.queue_interrupt_missing(std::slice::from_ref(&id), cx);
        panel.apply(&event(json!({"ev":"queued_prompts", "prompts":[]})), cx);
    });
    vcx.run_until_parked();
    let retry = vcx
        .debug_bounds("queue-send-control")
        .expect("Retry remains available");
    vcx.simulate_click(retry.center(), Default::default());
    vcx.run_until_parked();
    assert!(
        matches!(commands.try_recv(), Ok(Command::QueuePrompt { prompt, .. }) if prompt.client_id == id)
    );
    assert!(commands.try_recv().is_err());
    assert!(
        vcx.debug_bounds("queue-send-control").is_none(),
        "a second click must not send again before the runtime answers"
    );
    vcx.debug_bounds("queue-pending-ack")
        .expect("the row says it is waiting for the runtime");
}

#[gpui::test]
fn deleted_pending_prompt_stays_deleted_after_late_acknowledgement(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, commands) = queue_edit_panel(cx, vec![]);
    panel.update(vcx, |panel, cx| {
        panel.submit_or_queue("never mind".into(), vec![], false, cx);
    });
    let Ok(Command::QueuePrompt { prompt, .. }) = commands.try_recv() else {
        panic!("initial prompt must be submitted");
    };
    vcx.run_until_parked();
    let delete = vcx
        .debug_bounds(format!("queue-cancel-{}", prompt.client_id).leak())
        .expect("an unacknowledged row can be deleted");
    vcx.simulate_click(delete.center(), Default::default());
    vcx.run_until_parked();
    assert!(
        matches!(commands.try_recv(), Ok(Command::RemoveQueuedPrompt { prompt: removed, edit: false, .. }) if removed.client_id == prompt.client_id)
    );
    assert!(!panel.read_with(vcx, |panel, _| panel.has_queued_prompts()));

    let acknowledged = event(json!({"ev":"queued_prompts", "prompts":[prompt.clone()]}));
    panel.update(vcx, |panel, cx| panel.apply(&acknowledged, cx));
    vcx.run_until_parked();
    assert!(
        !panel.read_with(vcx, |panel, _| panel.has_queued_prompts()),
        "a late acknowledgement must not bring the row back"
    );
    assert!(vcx.debug_bounds("queue-card").is_none());
    assert!(
        commands.try_recv().is_err(),
        "the removal already in flight covers it"
    );

    panel.update(vcx, |panel, cx| {
        panel.queue_removal_settled(
            prompt.clone(),
            false,
            Ok(jcode_sdk::api::QueuedPromptRemovalOutcome::NotFound),
            cx,
        );
    });
    vcx.run_until_parked();
    assert!(commands.try_recv().is_err());
    panel.read_with(vcx, |panel, cx| {
        assert!(
            !panel
                .items
                .iter()
                .any(|item| matches!(item, Item::Error(_)))
        );
        assert!(
            !serde_json::to_string(&panel.snapshot(cx))
                .unwrap()
                .contains(&prompt.client_id),
            "a settled removal is forgotten"
        );
    });
}

#[gpui::test]
fn deleted_pending_prompt_stays_deleted_across_reload(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, commands) = queue_edit_panel(cx, vec![]);
    panel.update(vcx, |panel, cx| {
        panel.submit_or_queue("never mind".into(), vec![], false, cx);
    });
    let Ok(Command::QueuePrompt { prompt, .. }) = commands.try_recv() else {
        panic!("initial prompt must be submitted");
    };
    vcx.run_until_parked();
    let delete = vcx
        .debug_bounds(format!("queue-cancel-{}", prompt.client_id).leak())
        .expect("an unacknowledged row can be deleted");
    vcx.simulate_click(delete.center(), Default::default());
    vcx.run_until_parked();
    assert!(matches!(
        commands.try_recv(),
        Ok(Command::RemoveQueuedPrompt { .. })
    ));

    let snapshot: PanelSnapshot = panel.read_with(vcx, |panel, cx| {
        serde_json::from_slice(&serde_json::to_vec(&panel.snapshot(cx)).unwrap()).unwrap()
    });
    panel.update(vcx, |panel, cx| {
        panel.restore_snapshot(snapshot, cx);
        panel.prompt_queue.remote_mutations_supported = true;
        panel.apply(
            &event(json!({"ev":"queued_prompts", "prompts":[prompt.clone()]})),
            cx,
        );
    });
    vcx.run_until_parked();
    assert!(
        !panel.read_with(vcx, |panel, _| panel.has_queued_prompts()),
        "a reload must not bring the deleted row back"
    );
    assert!(vcx.debug_bounds("queue-card").is_none());
    let sent = drain_commands(&commands);
    assert!(
        matches!(&sent[..], [Command::RemoveQueuedPrompt { prompt: removed, edit: false, .. }] if removed.client_id == prompt.client_id),
        "the removal is sent again after the reload: {}",
        sent.len()
    );

    panel.update(vcx, |panel, cx| {
        panel.queue_removal_settled(
            prompt.clone(),
            false,
            Ok(jcode_sdk::api::QueuedPromptRemovalOutcome::Removed),
            cx,
        );
    });
    panel.read_with(vcx, |panel, cx| {
        assert!(
            !serde_json::to_string(&panel.snapshot(cx))
                .unwrap()
                .contains(&prompt.client_id),
            "a confirmed removal is forgotten"
        );
    });
}

#[gpui::test]
fn unacknowledged_pending_prompt_becomes_retryable(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, commands) = queue_edit_panel(cx, vec![]);
    panel.update(vcx, |panel, cx| {
        panel.submit_or_queue("are you there?".into(), vec![], false, cx);
    });
    let Ok(Command::QueuePrompt { prompt, .. }) = commands.try_recv() else {
        panic!("initial prompt must be submitted");
    };
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("queue-pending-ack").is_some());
    assert!(vcx.debug_bounds("queue-send-control").is_none());

    vcx.executor()
        .advance_clock(std::time::Duration::from_secs(16));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("queue-pending-ack").is_none());
    let retry = vcx
        .debug_bounds("queue-send-control")
        .expect("a send the runtime never confirmed offers Retry");
    vcx.simulate_click(retry.center(), Default::default());
    vcx.run_until_parked();
    let sent = drain_commands(&commands);
    assert!(
        matches!(&sent[..], [Command::QueuePrompt { prompt: retried, .. }] if retried.client_id == prompt.client_id),
        "Retry asks again under the same id exactly once: {}",
        sent.len()
    );

    panel.update(vcx, |panel, cx| {
        panel.apply(
            &event(json!({"ev":"queued_prompts", "prompts":[prompt.clone()]})),
            cx,
        )
    });
    vcx.executor()
        .advance_clock(std::time::Duration::from_secs(16));
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("queue-send-control").is_none(),
        "an acknowledged prompt is no longer retryable"
    );
}

#[gpui::test]
fn unconfirmed_prompts_resolve_from_server_queue_and_history(cx: &mut gpui::TestAppContext) {
    use jcode_sdk::api::QueuedPromptMode::AfterYield;
    let (panel, vcx, commands) = queue_edit_panel(cx, vec![]);
    let queued = editing_test_prompt("still-queued", "first after yield", AfterYield);
    let delivered = editing_test_prompt("delivered", "second after yield", AfterYield);
    panel.update(vcx, |panel, cx| {
        panel.prompt_queue.pending_remote = vec![queued.clone(), delivered.clone()];
        panel.queue_interrupt_missing(&["still-queued".into(), "delivered".into()], cx);
    });
    vcx.run_until_parked();
    assert_eq!(
        panel.read_with(vcx, |panel, _| panel.prompt_queue.uncertain_remote.len()),
        2
    );

    panel.update(vcx, |panel, cx| {
        panel.apply(
            &event(json!({"ev":"queued_prompts", "prompts":[queued.clone()]})),
            cx,
        );
        let history: Vec<jcode_sdk::HistoryMessage> = serde_json::from_value(json!([
            {"role":"user", "content":"initial"},
            {"id":"queue-edit:queued:[\"delivered\"]:1:0:0", "role":"user", "content":"second after yield"}
        ]))
        .unwrap();
        panel.load_history(history, Vec::new(), cx);
    });
    vcx.run_until_parked();
    panel.read_with(vcx, |panel, _| {
        assert!(panel.prompt_queue.uncertain_remote.is_empty());
        assert!(panel.prompt_queue.pending_remote.is_empty());
        assert_eq!(panel.prompt_queue.remote, [queued.clone()]);
    });
    assert!(vcx.debug_bounds("queue-send-control").is_none());
    assert!(
        drain_commands(&commands).iter().all(|command| !matches!(
            command,
            Command::QueuePrompt { .. } | Command::InterruptQueuedPrompts { .. }
        )),
        "resolving from server state sends nothing"
    );
}

#[gpui::test]
fn split_queue_offers_explicit_batch_across_both_sections(cx: &mut gpui::TestAppContext) {
    use jcode_sdk::api::QueuedPromptMode::{AfterYield, Steer};
    let (_, vcx, commands) = queue_edit_panel(
        cx,
        vec![
            editing_test_prompt("a", "first", AfterYield),
            editing_test_prompt("b", "second", Steer),
            editing_test_prompt("c", "third", AfterYield),
        ],
    );
    assert!(commands.try_recv().is_err());
    let batch = vcx.debug_bounds("queue-send-batch").expect("batch action");
    vcx.simulate_click(batch.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        matches!(commands.try_recv(), Ok(Command::InterruptQueuedPrompts { ids, .. }) if ids == ["a", "b", "c"])
    );
    assert!(commands.try_recv().is_err());
}

#[gpui::test]
fn batch_does_not_send_a_prompt_edited_by_another_client(cx: &mut gpui::TestAppContext) {
    use jcode_sdk::api::QueuedPromptMode::{AfterYield, Steer};
    let mut held = editing_test_prompt("held", "editing", AfterYield);
    held.editing = true;
    let mut image = editing_test_prompt("image", "see [#image 1]", AfterYield);
    image.images.push(("image/png".into(), "aW1hZ2U=".into()));
    let (_, vcx, commands) = queue_edit_panel(
        cx,
        vec![held, editing_test_prompt("steer", "first", Steer), image],
    );
    let batch = vcx.debug_bounds("queue-send-batch").expect("batch action");
    vcx.simulate_click(batch.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        matches!(commands.try_recv(), Ok(Command::InterruptQueuedPrompts { ids, .. }) if ids == ["steer", "image"])
    );
    assert!(commands.try_recv().is_err());
}

#[gpui::test]
fn queue_edit_mode_is_staged_until_save(cx: &mut gpui::TestAppContext) {
    use jcode_sdk::api::QueuedPromptMode::{AfterYield, Steer};
    let (_, vcx, commands) =
        queue_edit_panel(cx, vec![editing_test_prompt("a", "queued", AfterYield)]);
    let mut click = |selector| {
        let position = vcx.debug_bounds(selector).unwrap().center();
        vcx.simulate_click(position, gpui::Modifiers::default());
        vcx.run_until_parked();
    };
    click("remote-queue-edit-0");
    click("queue-edit-mode-steer");
    click("queue-edit-cancel");
    assert!(matches!(
        drain_commands(&commands).as_slice(),
        [
            Command::SetQueuedPromptEditing { editing: true, .. },
            Command::SetQueuedPromptEditing { editing: false, .. }
        ]
    ));
    click("remote-queue-edit-0");
    click("queue-edit-mode-steer");
    click("queue-edit-save");
    assert!(
        matches!(drain_commands(&commands).as_slice(), [Command::SetQueuedPromptEditing { editing: true, .. }, Command::SetQueuedPromptMode { client_id, mode: Steer, .. }, Command::EditQueuedPrompt { prompt_id, .. }] if client_id == "a" && prompt_id == "a")
    );
}

#[gpui::test]
fn enter_appends_behind_previously_submitted_prompts(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (bridge, commands) = crate::harness::spawn_recording();
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new("queue-test".into(), None, None, bridge, cx);
        panel.history_loaded = true;
        panel.status = "running".into();
        panel
    });
    vcx.update(|window, cx| {
        Panel::connect_input(&panel, cx);
        panel.update(cx, |p, cx| p.apply(&event(json!({"ev":"queued_prompts", "prompts":[{"client_id":"a","content":"first","mode":"steer"},{"client_id":"b","content":"second","mode":"after_yield"}]})), cx));
        let focus = panel.read(cx).input.read(cx).editor_focus();
        window.focus(&focus, cx);
    });
    vcx.simulate_input("new text");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let sent = drain_commands(&commands);
    assert!(
        matches!(sent.as_slice(), [Command::QueuePrompt { prompt, .. }]
        if prompt.content == "new text" && prompt.mode == jcode_sdk::api::QueuedPromptMode::Queue)
    );
    panel.read_with(vcx, |p, _| {
        let mode = |id: &str| {
            p.prompt_queue
                .remote
                .iter()
                .find(|prompt| prompt.client_id == id)
                .map(|prompt| prompt.mode)
        };
        assert_eq!(mode("a"), Some(jcode_sdk::api::QueuedPromptMode::Steer));
        assert_eq!(
            mode("b"),
            Some(jcode_sdk::api::QueuedPromptMode::AfterYield),
            "the after-yield prompt still waits for the turn to yield"
        );
    });
}

#[gpui::test]
fn cache_pause_idle_enter_starts_only_the_typed_continuation(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, commands) = queue_edit_panel(cx, vec![]);
    let message = "Paused by cache protection: anthropic / claude sent 180001 uncached input tokens across 3 requests. No further model requests were sent. Use /cache resume to allow a new attempt.";
    panel.update(vcx, |panel, cx| {
        for mut wire in [
            json!({"ev":"queued_prompts", "prompts":[{"client_id":"follow-up", "content":"Keep this follow-up", "mode":"after_yield"}]}),
            json!({"ev":"text_delta", "text":"Partial answer"}),
            json!({"ev":"turn_stopped", "reason":"failure", "message":message}),
            json!({"ev":"error", "code":"internal", "message":message}),
            json!({"ev":"turn_done"}),
            json!({"ev":"session_status", "status":"idle"}),
        ] {
            wire["session_id"] = json!("queue-edit");
            panel.apply(&event(wire), cx);
        }
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("queue-section-after-yield").is_some());
    assert!(vcx.debug_bounds("transcript-activity").is_none());
    assert!(commands.try_recv().is_err(), "failure and idle cannot send");

    vcx.simulate_input("A second follow-up to keep queued");
    vcx.simulate_keystrokes("ctrl-enter");
    vcx.run_until_parked();
    assert!(matches!(
        drain_commands(&commands).as_slice(),
        [Command::QueuePrompt { prompt, .. }]
            if prompt.content == "A second follow-up to keep queued"
    ));

    vcx.simulate_input("Continue with this new instruction");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert!(
        matches!(
            drain_commands(&commands).as_slice(),
            [Command::SendAfterCachePause { session_id, content, .. }]
                if session_id == "queue-edit" && content == "Continue with this new instruction"
        ),
        "the fresh prompt should start a normal turn without an interrupt or replay"
    );
    panel.update(vcx, |panel, cx| {
        panel.apply(
            &event(json!({"ev":"message_accepted", "session_id":"queue-edit"})),
            cx,
        );
    });
    panel.read_with(vcx, |panel, cx| {
        let user_messages: Vec<_> = panel
            .items
            .iter()
            .filter_map(|item| match item {
                Item::User(content) => Some(content.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            user_messages,
            ["initial", "Continue with this new instruction"]
        );
        assert!(
            panel
                .items
                .iter()
                .any(|item| matches!(item, Item::Assistant(text) if text == "Partial answer"))
        );
        assert_eq!(panel.prompt_queue.remote.len(), 1);
        assert_eq!(panel.prompt_queue.remote[0].client_id, "follow-up");
        assert!(panel.input.read(cx).content.is_empty());
    });
}

#[gpui::test]
fn enter_while_pending_preserves_submission_order_once_connected(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (bridge, commands) = crate::harness::spawn_recording();
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        Panel::new(Panel::STARTUP_SESSION_ID.into(), None, None, bridge, cx)
    });
    vcx.update(|window, cx| {
        Panel::connect_input(&panel, cx);
        let handle = panel.read(cx).input.read(cx).editor_focus();
        window.focus(&handle, cx);
    });
    vcx.simulate_input("after yield prompt");
    vcx.simulate_keystrokes("ctrl-enter");
    vcx.simulate_input("send this now");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert!(commands.try_recv().is_err(), "nothing leaves before attach");
    panel.update(vcx, |p, cx| {
        p.attach_startup_session(attached_session("session-ready"), cx);
        p.status = "running".into();
        p.apply(
            &event(json!({"ev":"queued_prompts", "session_id":"session-ready", "prompts":[]})),
            cx,
        );
        p.load_history(vec![], vec![], cx);
    });
    vcx.run_until_parked();
    let sent = drain_commands(&commands);
    let queued: Vec<_> = sent
        .iter()
        .filter_map(|command| match command {
            Command::QueuePrompt { prompt, .. } => Some(prompt.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(queued.len(), 2, "both prompts reach the daemon queue");
    assert_eq!(queued[0].content, "after yield prompt");
    assert_eq!(queued[1].content, "send this now");
    assert!(
        queued
            .iter()
            .all(|p| p.mode == jcode_sdk::api::QueuedPromptMode::Queue)
    );
    assert!(
        !sent
            .iter()
            .any(|c| matches!(c, Command::InterruptQueuedPrompts { .. }))
    );
}

#[gpui::test]
fn enter_on_legacy_local_queue_does_not_overtake_earlier_prompt(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| {
        let mut panel = Panel::new("queue-test".into(), None, None, bridge, cx);
        panel.history_loaded = true;
        panel.status = "running".into();
        panel
    });
    panel.update(cx, |p, cx| {
        p.submit_or_queue("after yield prompt".into(), vec![], true, cx);
        p.submit_or_queue("send this now".into(), vec![], false, cx);
    });
    cx.run_until_parked();
    assert!(drain_commands(&commands).is_empty());
    panel.read_with(cx, |p, _| {
        assert_eq!(
            p.prompt_queue
                .prompts
                .iter()
                .map(|p| p.content.as_str())
                .collect::<Vec<_>>(),
            ["after yield prompt", "send this now"]
        );
        assert!(
            p.prompt_queue
                .prompts
                .iter()
                .all(|p| p.fifo_queue && !p.send_now)
        );
    });
}

#[gpui::test]
fn empty_enter_with_queue_interrupts_now(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (bridge, commands) = crate::harness::spawn_recording();
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new("queue-test".into(), None, None, bridge, cx);
        panel.history_loaded = true;
        panel.status = "running".into();
        panel
    });
    vcx.update(|window, cx| {
        Panel::connect_input(&panel, cx);
        panel.update(cx, |p, cx| p.apply(&event(json!({"ev":"queued_prompts", "prompts":[{"client_id":"a","content":"first","mode":"steer"},{"client_id":"b","content":"second","mode":"after_yield"}]})), cx));
        let focus = panel.read(cx).input.read(cx).editor_focus();
        window.focus(&focus, cx);
    });
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert!(
        matches!(commands.try_recv(), Ok(Command::InterruptQueuedPrompts { ids, .. }) if ids == ["a", "b"]),
        "empty Enter must trigger batch interrupt"
    );
}

#[gpui::test]
fn unconfirmed_batch_escalates_and_shows_reason(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| {
        let mut panel = Panel::new("queue-test".into(), None, None, bridge, cx);
        panel.history_loaded = true;
        panel.status = "running".into();
        panel.apply(&event(json!({"ev":"queued_prompts", "prompts":[{"client_id":"a","content":"first","mode":"after_yield"}]})), cx);
        panel
    });
    panel.update(cx, |p, cx| p.interrupt_all_queued_prompts(cx));
    assert!(matches!(
        commands.try_recv(),
        Ok(Command::InterruptQueuedPrompts { .. })
    ));
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(3));
    cx.run_until_parked();
    assert!(matches!(commands.try_recv(), Ok(Command::Cancel { .. })));
    panel.read_with(cx, |p, _| {
        assert!(p.prompt_queue.remote_failures["a"].contains("blocked"))
    });
}

#[gpui::test]
fn rollout_hold_renders_banner_and_never_escalates_a_queued_send(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new("queue-test".into(), None, None, bridge, cx);
        panel.history_loaded = true;
        panel.startup_layout = None;
        panel.items.push(Item::User("initial".into()));
        panel.status = "running".into();
        panel.apply(&event(json!({"ev":"queued_prompts", "prompts":[{"client_id":"a","content":"first","mode":"after_yield"}]})), cx);
        panel
    });
    panel.update(vcx, |p, cx| p.interrupt_all_queued_prompts(cx));
    assert!(matches!(
        commands.try_recv(),
        Ok(Command::InterruptQueuedPrompts { .. })
    ));
    panel.update(vcx, |p, cx| {
        p.apply(
            &event(json!({"ev":"rollout_admission", "hold": {
                "rollout_id":"rollout_sample", "phase":"checkpointing", "blockers": [],
                "deadline_unix_ms": 2_000_000_000_000_u64, "cancellable":true
            }})),
            cx,
        );
        assert!(p.render_rollout_banner(cx).is_some());
    });
    vcx.executor()
        .advance_clock(std::time::Duration::from_secs(3));
    vcx.run_until_parked();
    assert!(
        commands.try_recv().is_err(),
        "rollout must not send a turn cancel"
    );
    assert!(vcx.debug_bounds("queue-rollout-hold-0").is_some());
    let button = vcx
        .debug_bounds("cancel-rollout")
        .expect("rollout cancel button");
    vcx.simulate_click(button.center(), Default::default());
    assert!(
        matches!(commands.try_recv(), Ok(Command::CancelRollout { session_id, rollout_id })
        if session_id == "queue-test" && rollout_id == "rollout_sample")
    );
    panel.update(vcx, |p, cx| {
        assert!(!p.prompt_queue.remote_failures.contains_key("a"));
        p.apply(&event(json!({"ev":"rollout_admission", "hold":null})), cx);
        assert!(p.render_rollout_banner(cx).is_none());
    });
}

#[gpui::test]
fn hidden_retry_output_resumes_queue_without_acceptance_but_cancelled_retry_does_not(
    cx: &mut gpui::TestAppContext,
) {
    for cancelled in [false, true] {
        for output in [
            json!({"ev":"text_delta", "text":"Recovered"}),
            json!({"ev":"reasoning_delta", "text":"Checking again"}),
            json!({"ev":"tool_start", "call_id":"retry-tool", "name":"read"}),
        ] {
            let (bridge, commands) = crate::harness::spawn_recording();
            let panel = cx.new(|cx| {
                let mut panel = Panel::new("queue-test".into(), None, None, bridge, cx);
                panel.history_loaded = true;
                panel.status = "running".into();
                panel
            });
            panel.update(cx, |panel, cx| {
                panel.submit_or_queue("follow up".into(), vec![], true, cx);
                panel.apply(
                    &event(json!({"ev":"error", "code":"internal", "message":"connection reset"})),
                    cx,
                );
                panel.apply(
                    &event(json!({"ev":"connection_phase", "phase":"retrying in 1s (1/3)"})),
                    cx,
                );
                if cancelled {
                    panel.apply(&event(json!({"ev":"connection_phase", "phase":""})), cx);
                }
                panel.apply(&event(output), cx);
            });
            cx.run_until_parked();
            assert!(
                commands.try_recv().is_err(),
                "retry output is not turn completion"
            );
            panel.update(cx, |panel, cx| {
                panel.apply(
                    &event(json!({"ev":"turn_done", "session_id":"queue-test"})),
                    cx,
                );
                panel.apply(&event(json!({"ev":"session_status", "status":"idle"})), cx);
            });
            cx.run_until_parked();
            if cancelled {
                assert!(commands.try_recv().is_err());
                panel.read_with(cx, |panel, _| assert!(panel.prompt_queue.paused));
            } else {
                assert!(
                    matches!(commands.try_recv(), Ok(Command::Send { content, .. }) if content == "follow up")
                );
                assert!(commands.try_recv().is_err(), "queue sends only once");
            }
        }
    }
}

#[gpui::test]
fn queued_follow_up_resumes_after_retry_but_not_after_user_stop(cx: &mut gpui::TestAppContext) {
    for cancel in [false, true] {
        let (bridge, commands) = crate::harness::spawn_recording();
        let panel = cx.new(|cx| {
            let mut p = Panel::new("queue-test".into(), None, None, bridge, cx);
            p.history_loaded = true;
            p.status = "running".into();
            p
        });
        panel.update(cx, |p, cx| {
            p.submit_or_queue("follow up".into(), vec![], true, cx);
            p.apply(&event(json!({"ev":"error", "code":"internal", "message":"connection reset"})), cx);
            p.apply(&event(json!({"ev":"turn_done", "session_id":"queue-test"})), cx);
            p.apply(&event(json!({"ev":"connection_phase", "session_id":"queue-test", "phase":"retrying in 1s (1/3)"})), cx);
        });
        cx.run_until_parked();
        assert!(
            commands.try_recv().is_err(),
            "failed attempt must not drain queue"
        );
        panel.update(cx, |p, cx| {
            if cancel {
                p.pause_queue_for_stop();
            }
            p.apply(&event(json!({"ev":"message_accepted", "session_id":"queue-test"})), cx);
            p.apply(&event(json!({"ev":"text_delta", "session_id":"queue-test", "text":"Recovered answer"})), cx);
        });
        cx.run_until_parked();
        assert!(commands.try_recv().is_err(), "retry is still responding");
        panel.update(cx, |p, cx| {
            p.apply(
                &event(json!({"ev":"turn_done", "session_id":"queue-test"})),
                cx,
            );
            p.apply(
                &event(json!({"ev":"session_status", "session_id":"queue-test", "status":"idle"})),
                cx,
            );
        });
        cx.run_until_parked();
        if cancel {
            assert!(
                commands.try_recv().is_err(),
                "user stop must keep queue paused"
            );
            panel.read_with(cx, |p, _| assert_eq!(p.prompt_queue.prompts.len(), 1));
        } else {
            assert!(
                matches!(commands.try_recv(), Ok(Command::Send { content, .. }) if content == "follow up")
            );
            assert!(
                commands.try_recv().is_err(),
                "completion must send only once"
            );
        }
    }
}

#[gpui::test]
fn ctrl_enter_and_later_enter_keep_the_remaining_fifo_order(cx: &mut gpui::TestAppContext) {
    cx.update(crate::input::bind_keys);
    let (bridge, commands) = crate::harness::spawn_recording();
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new("queue-test".into(), None, None, bridge, cx);
        panel.history_loaded = true;
        panel.status = "running".into();
        panel
    });
    vcx.update(|window, cx| {
        Panel::connect_input(&panel, cx);
        let handle = panel.read(cx).input.read(cx).editor_focus();
        window.focus(&handle, cx);
    });
    vcx.simulate_input("first queued prompt");
    vcx.simulate_keystrokes("ctrl-enter");
    vcx.simulate_input("second queued prompt");
    vcx.simulate_keystrokes("ctrl-enter");
    vcx.run_until_parked();
    assert!(
        commands.try_recv().is_err(),
        "queue must not steer the active turn"
    );
    let queue = vcx.debug_bounds("prompt-queue").unwrap();
    let input = vcx.debug_bounds("prompt-input").unwrap();
    assert!(
        queue.bottom() <= input.top(),
        "queue must be above the input"
    );
    panel.read_with(vcx, |p, cx| {
        assert_eq!(p.prompt_queue.prompts.len(), 2);
        assert!(p.input.read(cx).content.is_empty());
        assert!(
            p.items.is_empty(),
            "waiting prompts are not transcript messages yet"
        );
    });
    panel.update(vcx, |p, cx| {
        p.apply(
            &event(json!({"ev":"turn_done", "session_id":"queue-test"})),
            cx,
        );
        p.apply(
            &event(json!({"ev":"session_status", "session_id":"queue-test", "status":"idle"})),
            cx,
        );
    });
    vcx.run_until_parked();
    assert!(
        matches!(commands.try_recv(), Ok(Command::Send { content, images, .. })
        if content == "first queued prompt" && images.is_empty())
    );
    assert!(
        commands.try_recv().is_err(),
        "duplicate completion must not replay the queue"
    );
    panel.read_with(vcx, |p, _| {
        assert_eq!(p.prompt_queue.prompts.len(), 1);
        assert_eq!(p.prompt_queue.prompts[0].content, "second queued prompt");
    });

    vcx.simulate_input("third prompt");
    vcx.simulate_keystrokes("enter");
    assert!(commands.try_recv().is_err());
    panel.read_with(vcx, |p, _| {
        assert_eq!(
            p.prompt_queue
                .prompts
                .iter()
                .map(|p| p.content.as_str())
                .collect::<Vec<_>>(),
            ["second queued prompt", "third prompt"]
        )
    });
}

#[gpui::test]
fn queue_survives_reload_with_images_and_pauses_on_cancel(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| {
        let mut p = Panel::new("queue-test".into(), None, None, bridge, cx);
        p.history_loaded = true;
        p.status = "running".into();
        p
    });
    let images = vec![("image/png".into(), "image bytes".into())];
    panel.update(cx, |p, cx| {
        p.submit_or_queue("look at this".into(), images.clone(), true, cx);
        let snapshot = serde_json::to_vec(&p.snapshot(cx)).unwrap();
        p.prompt_queue = Default::default();
        p.restore_snapshot(serde_json::from_slice(&snapshot).unwrap(), cx);
        assert_eq!(p.prompt_queue.prompts[0].images, images);
        p.apply(
            &event(json!({"ev":"session_status", "session_id":"queue-test", "status":"cancelled"})),
            cx,
        );
        p.apply(
            &event(json!({"ev":"turn_done", "session_id":"queue-test"})),
            cx,
        );
    });
    cx.run_until_parked();
    assert!(commands.try_recv().is_err());
    panel.update(cx, |p, cx| {
        assert!(p.prompt_queue.paused);
        p.prompt_queue.paused = false;
        p.send_queued_prompts(cx);
    });
    assert!(
        matches!(commands.try_recv(), Ok(Command::Send { content, images: actual, .. })
        if content == "look at this" && actual == images)
    );
}

#[gpui::test]
fn idle_queue_shortcut_sends_and_unaccepted_prompt_gates_next_queue(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let panel = cx.new(|cx| {
        let mut p = Panel::new("queue-test".into(), None, None, bridge, cx);
        p.history_loaded = true;
        p.status = "idle".into();
        p
    });
    panel.update(cx, |p, cx| {
        p.submit_or_queue("idle prompt".into(), vec![], true, cx);
        p.submit_or_queue("waiting for acceptance".into(), vec![], true, cx);
        p.apply(
            &event(json!({"ev":"session_status", "session_id":"queue-test", "status":"idle"})),
            cx,
        );
    });
    cx.run_until_parked();
    assert!(
        matches!(commands.try_recv(), Ok(Command::Send { content, .. }) if content == "idle prompt")
    );
    assert!(commands.try_recv().is_err());
    panel.update(cx, |p, cx| {
        p.apply(
            &event(json!({"ev":"message_accepted", "session_id":"queue-test"})),
            cx,
        );
        p.apply(
            &event(json!({"ev":"turn_done", "session_id":"queue-test"})),
            cx,
        );
    });
    cx.run_until_parked();
    assert!(
        matches!(commands.try_recv(), Ok(Command::Send { content, .. }) if content == "waiting for acceptance")
    );
}

fn attached_session(id: &str) -> jcode_sdk::SessionInfo {
    serde_json::from_value(json!({
        "session_id": id, "title": "Connected session", "status": "idle"
    }))
    .unwrap()
}

#[path = "panel_queue_more_tests.rs"]
mod more;
use more::*;
