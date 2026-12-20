use super::*;
use jcode_sdk::api::RuntimeCommand;

const SESSION: &str = "advice-session";

fn advice(json: serde_json::Value) -> ApiEvent {
    let mut event = serde_json::json!({"v": 1, "ev": "skill_advice", "session_id": SESSION});
    event
        .as_object_mut()
        .unwrap()
        .extend(json.as_object().unwrap().clone());
    serde_json::from_value(event).unwrap()
}

fn suggesting() -> ApiEvent {
    advice(serde_json::json!({
        "suggestion": {"id": "sug-3", "skill": "review-helper",
            "reason": "The parser is done and untested.", "is_mode": false},
        "mode_states": [], "muted": false
    }))
}

fn open(
    cx: &mut gpui::TestAppContext,
) -> (
    Entity<Panel>,
    &mut gpui::VisualTestContext,
    std::sync::mpsc::Receiver<Command>,
) {
    cx.update(crate::input::bind_keys);
    cx.update(super::shortcuts::bind_keys);
    let (bridge, commands) = crate::harness::spawn_recording();
    let (panel, vcx) =
        cx.add_window_view(|_, cx| Panel::new(SESSION.into(), None, None, bridge, cx));
    vcx.update(|_, app| Panel::connect_input(&panel, app));
    panel.update(vcx, |panel, cx| {
        panel.load_history(vec![], vec![], cx);
        panel.skills = vec![
            ("review-helper".into(), "Review the change".into()),
            ("flow-mode".into(), "A staged workflow".into()),
        ];
        panel.apply_event(&suggesting(), cx);
    });
    vcx.run_until_parked();
    vcx.update(|window, app| window.focus(&panel.read(app).input_focus_handle(app), app));
    vcx.simulate_input("Keep this draft");
    while commands.try_recv().is_ok() {}
    (panel, vcx, commands)
}

fn sent(commands: &std::sync::mpsc::Receiver<Command>) -> Vec<Vec<String>> {
    std::iter::from_fn(|| commands.try_recv().ok())
        .filter_map(|command| match command {
            Command::RuntimeCommand {
                command: RuntimeCommand::SkillSuggestion,
                args,
                session_id,
            } => {
                assert_eq!(session_id, SESSION);
                Some(args)
            }
            _ => None,
        })
        .collect()
}

/// A button click from the keyboard needs the key's release too.
fn press(vcx: &mut gpui::VisualTestContext, key: &'static str) {
    let keystroke = gpui::Keystroke::parse(key).unwrap();
    vcx.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    vcx.simulate_event(gpui::KeyUpEvent { keystroke });
    vcx.run_until_parked();
}

fn draft(panel: &Entity<Panel>, vcx: &mut gpui::VisualTestContext) -> String {
    panel.read_with(vcx, |panel, cx| panel.input.read(cx).content.to_string())
}

#[gpui::test]
fn the_row_shows_the_skill_and_its_reason_on_one_line(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, _) = open(cx);
    let row = vcx.debug_bounds("skill-suggestion").unwrap();
    let input = vcx.debug_bounds("composer-text-slot").unwrap();
    assert!(
        row.bottom() <= input.top(),
        "the row sits above the composer"
    );
    assert_eq!(row.size.height, px(ROW_HEIGHT), "one line, never wrapped");
    for part in [
        "skill-suggestion-skill",
        "skill-suggestion-reason",
        "skill-suggestion-run",
        "skill-suggestion-dismiss",
        "skill-suggestion-mute",
    ] {
        let bounds = vcx.debug_bounds(part).unwrap();
        assert!(
            bounds.top() >= row.top() && bounds.bottom() <= row.bottom(),
            "{part}"
        );
    }
    // A long reason is cut, not wrapped, and keeps every button in the row.
    panel.update(vcx, |panel, cx| {
        panel.apply_event(
            &advice(
                serde_json::json!({"suggestion": {"id": "sug-4", "skill": "review-helper",
                "reason": "word ".repeat(200), "is_mode": false}}),
            ),
            cx,
        );
    });
    vcx.run_until_parked();
    let long = vcx.debug_bounds("skill-suggestion").unwrap();
    assert_eq!(long.size.height, px(ROW_HEIGHT));
    let mute = vcx.debug_bounds("skill-suggestion-mute").unwrap();
    assert!(mute.right() <= long.right() + px(0.5));
    assert!(mute.top() >= long.top());
}

#[gpui::test]
fn no_snapshot_and_an_empty_snapshot_show_no_row(cx: &mut gpui::TestAppContext) {
    let (bridge, _) = crate::harness::spawn_recording();
    let (panel, vcx) =
        cx.add_window_view(|_, cx| Panel::new(SESSION.into(), None, None, bridge, cx));
    panel.update(vcx, |panel, cx| panel.load_history(vec![], vec![], cx));
    vcx.run_until_parked();
    let input = vcx.debug_bounds("composer-text-slot").unwrap();
    assert!(vcx.debug_bounds("skill-suggestion").is_none());
    panel.update(vcx, |panel, cx| {
        panel.apply_event(&suggesting(), cx);
        panel.apply_event(
            &advice(serde_json::json!({"suggestion": null, "mode_states": [], "muted": false})),
            cx,
        );
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("skill-suggestion").is_none());
    assert_eq!(vcx.debug_bounds("composer-text-slot").unwrap(), input);
}

#[gpui::test]
fn dismiss_and_mute_send_the_contract_request_and_hide_at_once(cx: &mut gpui::TestAppContext) {
    for (button, expected) in [
        ("skill-suggestion-dismiss", vec!["dismiss", "sug-3"]),
        ("skill-suggestion-mute", vec!["dismiss", "sug-3", "--mute"]),
    ] {
        let (panel, vcx, commands) = open(cx);
        let bounds = vcx.debug_bounds(button).unwrap();
        vcx.simulate_click(bounds.center(), Default::default());
        // Hidden before any reply or new snapshot arrives.
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("skill-suggestion").is_none(), "{button}");
        assert_eq!(sent(&commands), vec![expected], "{button}");
        assert_eq!(draft(&panel, vcx), "Keep this draft");
        // The reply is the new snapshot and adds nothing to the transcript.
        let items = panel.read_with(vcx, |panel, _| panel.items.len());
        panel.update(vcx, |panel, cx| {
            panel.apply_event(
                &ApiEvent::RuntimeCommandResult {
                    session_id: SESSION.into(),
                    command: RuntimeCommand::SkillSuggestion,
                    data: serde_json::json!({"suggestion": null, "mode_states": [],
                        "muted": true, "changed": true}),
                    message: "Skill suggestions muted for this session.".into(),
                },
                cx,
            );
        });
        assert_eq!(panel.read_with(vcx, |panel, _| panel.items.len()), items);
    }
}

/// The skill each message command carries, for every message sent.
fn message_skills(commands: &std::sync::mpsc::Receiver<Command>) -> Vec<Option<String>> {
    std::iter::from_fn(|| commands.try_recv().ok())
        .filter_map(|command| match command {
            Command::Send { .. } => Some(None),
            Command::SendSkill { skill, .. } => Some(Some(skill)),
            Command::SendAfterCachePause { skill, .. } => Some(skill),
            Command::QueuePrompt { prompt, .. } => Some(prompt.active_skill),
            _ => None,
        })
        .collect()
}

fn accept_reply(panel: &Entity<Panel>, vcx: &mut gpui::VisualTestContext, data: serde_json::Value) {
    panel.update(vcx, |panel, cx| {
        panel.apply_event(
            &ApiEvent::RuntimeCommandResult {
                session_id: SESSION.into(),
                command: RuntimeCommand::SkillSuggestion,
                data,
                message: "Running /review-helper for the current task.".into(),
            },
            cx,
        );
    });
    vcx.run_until_parked();
}

#[gpui::test]
fn run_accepts_through_the_daemon_and_keeps_the_pinned_mode(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, commands) = open(cx);
    pin(&panel, vcx, &["flow-mode"]);
    while commands.try_recv().is_ok() {}
    let run = vcx.debug_bounds("skill-suggestion-run").unwrap();
    vcx.simulate_click(run.center(), Default::default());
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("skill-suggestion").is_none(),
        "hidden at once"
    );
    let sent_now: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok()).collect();
    assert!(
        matches!(sent_now.as_slice(), [Command::RuntimeCommand {
            command: RuntimeCommand::SkillSuggestion, args, session_id,
        }] if args == &["accept", "sug-3"] && session_id == SESSION),
        "exactly the accept request, no message: {}",
        sent_now.len()
    );
    assert_eq!(
        draft(&panel, vcx),
        "Keep this draft",
        "the draft is untouched"
    );
    // A plain skill leaves the pinned set as it was.
    accept_reply(
        &panel,
        vcx,
        serde_json::json!({"suggestion": null,
        "mode_states": [{"mode": "flow-mode", "state": "build", "label": "Building",
            "source": "judge"}],
        "muted": false, "changed": true,
        "accepted": {"skill": "review-helper", "is_mode": false},
        "pinned_skills": ["flow-mode"], "started": true}),
    );
    panel.read_with(vcx, |panel, _| {
        assert_eq!(panel.mode_names(), ["flow-mode"]);
        assert_eq!(
            panel.active_skill, None,
            "the plain skill is never Desktop's active skill"
        );
    });
    assert!(panel.read_with(vcx, |panel, _| {
        panel.skill_suggestion.mode_state("flow-mode").is_some()
    }));
    // The next plain message carries no skill that could replace the pins.
    vcx.update(|window, app| window.focus(&panel.read(app).input_focus_handle(app), app));
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let skills = message_skills(&commands);
    assert!(!skills.is_empty(), "the draft was sent");
    assert!(skills.iter().all(Option::is_none), "{skills:?}");
}

#[gpui::test]
fn accepting_a_mode_while_busy_sends_one_accept_and_keeps_the_draft(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, commands) = open(cx);
    pin(&panel, vcx, &["flow-mode"]);
    panel.update(vcx, |panel, cx| {
        panel.status = "busy".into();
        panel.apply_event(
            &advice(
                serde_json::json!({"suggestion": {"id": "sug-3", "skill": "build-mode",
                "reason": "The design is ready to build.", "is_mode": true}}),
            ),
            cx,
        );
        assert!(panel.activity_active());
    });
    let input = panel.read_with(vcx, |panel, _| panel.input.clone());
    input.update(vcx, |input, cx| {
        input.attach_image(
            crate::clipboard_image::ClipboardImage {
                media_type: "image/png".into(),
                bytes: include_bytes!("../../../../../../assets/previews/image-preview.png")
                    .to_vec(),
                width: 24,
                height: 16,
            },
            cx,
        );
    });
    let before = draft(&panel, vcx);
    while commands.try_recv().is_ok() {}
    vcx.run_until_parked();
    let run = vcx.debug_bounds("skill-suggestion-run").unwrap();
    vcx.simulate_click(run.center(), Default::default());
    vcx.run_until_parked();
    let sent: Vec<_> = std::iter::from_fn(|| commands.try_recv().ok()).collect();
    assert!(matches!(sent.as_slice(), [Command::RuntimeCommand {
        command: RuntimeCommand::SkillSuggestion, args, ..
    }] if args == &["accept", "sug-3"]));
    accept_reply(
        &panel,
        vcx,
        serde_json::json!({"suggestion": null, "mode_states": [],
        "muted": false, "changed": true,
        "accepted": {"skill": "build-mode", "is_mode": true}}),
    );
    assert_eq!(draft(&panel, vcx), before);
    panel.read_with(vcx, |panel, cx| {
        assert!(panel.input.read(cx).has_draft_images());
        assert_eq!(panel.mode_names(), ["flow-mode"]);
        assert_eq!(panel.active_skill, None);
    });
    assert!(vcx.debug_bounds("panel-mode-icon-layers-0").is_some());
    assert!(vcx.debug_bounds("panel-mode-icon-zap-1").is_none());
}

#[gpui::test]
fn a_busy_refusal_brings_the_row_back_and_a_stale_reply_hides_it(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, commands) = open(cx);
    let run = vcx.debug_bounds("skill-suggestion-run").unwrap();
    vcx.simulate_click(run.center(), Default::default());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("skill-suggestion").is_none());
    panel.update(vcx, |panel, cx| {
        panel.skill_accept_refused(
            "sug-3",
            "Session is busy. Retry this runtime command after the current turn.".into(),
            cx,
        );
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("skill-suggestion").is_some(),
        "back for a retry"
    );
    while commands.try_recv().is_ok() {}
    // Retry; this time the id went stale. Nothing starts and the row stays hidden.
    let run = vcx.debug_bounds("skill-suggestion-run").unwrap();
    vcx.simulate_click(run.center(), Default::default());
    vcx.run_until_parked();
    assert_eq!(sent(&commands), vec![vec!["accept", "sug-3"]]);
    let modes = panel.read_with(vcx, |panel, _| panel.mode_names().to_vec());
    accept_reply(
        &panel,
        vcx,
        serde_json::json!({"suggestion": null, "mode_states": [],
        "muted": false, "changed": false}),
    );
    assert!(vcx.debug_bounds("skill-suggestion").is_none());
    assert_eq!(
        panel.read_with(vcx, |panel, _| panel.mode_names().to_vec()),
        modes
    );
}

#[gpui::test]
fn every_action_is_reachable_from_the_keyboard(cx: &mut gpui::TestAppContext) {
    // Alt+S takes the row, arrows move like option rows, Enter presses.
    let (panel, vcx, commands) = open(cx);
    vcx.simulate_keystrokes("alt-s");
    vcx.run_until_parked();
    let focused = |panel: &Entity<Panel>, vcx: &mut gpui::VisualTestContext| {
        vcx.update(|window, app| {
            panel
                .read(app)
                .skill_suggestion
                .focus
                .iter()
                .position(|f| f.is_focused(window))
        })
    };
    assert_eq!(focused(&panel, vcx), Some(0));
    vcx.simulate_keystrokes("right");
    assert_eq!(focused(&panel, vcx), Some(1));
    vcx.simulate_keystrokes("left left");
    assert_eq!(focused(&panel, vcx), Some(2), "wraps like option rows");
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert_eq!(focused(&panel, vcx), None);
    vcx.update(|window, app| assert!(panel.read(app).input.read(app).is_focused(window)));
    vcx.simulate_keystrokes("alt-s right");
    press(vcx, "enter");
    assert_eq!(sent(&commands), vec![vec!["dismiss", "sug-3"]]);
    assert!(vcx.debug_bounds("skill-suggestion").is_none());
    vcx.update(|window, app| assert!(panel.read(app).input.read(app).is_focused(window)));
    assert_eq!(draft(&panel, vcx), "Keep this draft");

    // Single keys on the row: `m` mutes, `d` dismisses.
    for (key, expected) in [
        ("m", vec!["dismiss", "sug-3", "--mute"]),
        ("d", vec!["dismiss", "sug-3"]),
    ] {
        let (panel, vcx, commands) = open(cx);
        vcx.simulate_keystrokes(&format!("alt-s {key}"));
        vcx.run_until_parked();
        assert_eq!(sent(&commands), vec![expected], "{key}");
        assert_eq!(draft(&panel, vcx), "Keep this draft", "{key} types nothing");
    }

    // Space on Run accepts.
    let (_, vcx, commands) = open(cx);
    vcx.simulate_keystrokes("alt-s");
    press(vcx, "space");
    assert_eq!(sent(&commands), vec![vec!["accept", "sug-3"]]);
}

#[gpui::test]
fn alt_s_types_on_when_nothing_is_suggested(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, _) = open(cx);
    panel.update(vcx, |panel, cx| {
        panel.apply_event(&advice(serde_json::json!({"suggestion": null})), cx);
    });
    vcx.run_until_parked();
    vcx.simulate_keystrokes("alt-s");
    vcx.run_until_parked();
    vcx.update(|window, app| assert!(panel.read(app).input.read(app).is_focused(window)));
}

fn pin(panel: &Entity<Panel>, vcx: &mut gpui::VisualTestContext, modes: &[&str]) {
    panel.update(vcx, |panel, cx| {
        panel.apply_event(
            &ApiEvent::RuntimeCommandResult {
                session_id: SESSION.into(),
                command: RuntimeCommand::Skills,
                data: serde_json::json!({"pinned_skills": modes, "skills": [
                    {"name": "flow-mode", "description": "Workflow", "mode": true, "icon": "layers"},
                    {"name": "build-mode", "description": "Build", "mode": true, "icon": "zap"},
                    {"name": "plain-mode", "description": "Plain", "mode": true, "icon": "moon"},
                    {"name": "quiet-mode", "description": "Quiet", "mode": true, "icon": "crown"}
                ]}),
                message: String::new(),
            },
            cx,
        );
    });
    vcx.run_until_parked();
}

#[gpui::test]
fn mode_states_update_inside_the_picker_without_resizing_the_footer(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, _) = open(cx);
    let modes = ["flow-mode", "build-mode", "plain-mode", "quiet-mode"];
    pin(&panel, vcx, &modes);
    let before = vcx.debug_bounds("panel-mode").unwrap();
    panel.update(vcx, |panel, cx| {
        panel.open_picker_search(PickerKind::Context, cx)
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("panel-mode-state-flow-mode").is_none());
    panel.update(vcx, |panel, cx| {
        panel.apply_event(
            &advice(serde_json::json!({"mode_states": [
                {"mode": "flow-mode", "state": "verify", "label": "Verifying", "icon": "check",
                    "source": "todo"},
                {"mode": "build-mode", "state": "build", "label": "Building", "icon": "🔨",
                    "source": "judge"},
                {"mode": "plain-mode", "state": "plan", "label": "plan", "source": "todo"}
            ]})),
            cx,
        );
    });
    vcx.run_until_parked();
    assert_eq!(vcx.debug_bounds("panel-mode").unwrap().size, before.size);
    let list = vcx.debug_bounds("slash-command-scroll").unwrap();
    for name in [
        "panel-mode-state-build-mode",
        "panel-mode-state-plain-mode",
        "panel-mode-state-text",
    ] {
        let mark = vcx.debug_bounds(name).unwrap();
        assert!(list.contains(&mark.center()), "{name} outside picker");
    }
    assert!(vcx.debug_bounds("panel-mode-state-glyph-check").is_some());
    assert!(vcx.debug_bounds("panel-mode-state-quiet-mode").is_none());

    // The next snapshot replaces the states; an empty one restores the bar.
    panel.update(vcx, |panel, cx| {
        panel.apply_event(&advice(serde_json::json!({"mode_states": []})), cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("panel-mode-state-flow-mode").is_none());
    assert_eq!(vcx.debug_bounds("panel-mode").unwrap().size, before.size);
}

#[gpui::test]
fn the_skills_reply_carries_the_snapshot(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, _) = open(cx);
    panel.update(vcx, |panel, cx| {
        panel.apply_event(&advice(serde_json::json!({"suggestion": null})), cx);
        panel.apply_event(
            &ApiEvent::RuntimeCommandResult {
                session_id: SESSION.into(),
                command: RuntimeCommand::Skills,
                data: serde_json::json!({"pinned_skills": ["flow-mode"], "skills": [
                    {"name": "flow-mode", "description": "Workflow", "mode": true}],
                    "skill_advice": {"suggestion": null, "muted": false, "mode_states": [
                        {"mode": "flow-mode", "state": "plan", "label": "Planning",
                         "icon": "📝", "source": "todo"}]}}),
                message: String::new(),
            },
            cx,
        );
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("panel-mode-state-flow-mode").is_none());
    panel.update(vcx, |panel, cx| {
        panel.open_picker_search(PickerKind::Context, cx)
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("panel-mode-state-flow-mode").is_some());
    // An older daemon's reply has no snapshot and leaves the current one.
    pin(&panel, vcx, &["flow-mode"]);
    assert!(vcx.debug_bounds("panel-mode-state-flow-mode").is_some());
}

#[gpui::test]
fn hover_reveals_package_description_and_reason(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, _) = open(cx);
    panel.update(vcx, |panel, cx| {
        panel
            .mode_catalog
            .entry("review-helper".into())
            .or_default()
            .package = Some("Poteto".into());
        cx.notify();
    });
    vcx.run_until_parked();
    let package = vcx.debug_bounds("skill-suggestion-package").unwrap();
    vcx.simulate_mouse_move(package.center(), None, Default::default());
    vcx.run_until_parked();
    vcx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    vcx.run_until_parked();
    for selector in [
        "skill-advice-tooltip-title",
        "skill-advice-tooltip-row-0",
        "skill-advice-tooltip-row-1",
    ] {
        assert!(vcx.debug_bounds(selector).is_some(), "{selector}");
    }
}

#[gpui::test]
fn long_skill_advice_stays_in_the_window(cx: &mut gpui::TestAppContext) {
    let (panel, vcx, _) = open(cx);
    let handle = vcx.update(|window, _| window.window_handle());
    vcx.simulate_window_resize(handle, gpui::size(px(620.), px(410.)));
    panel.update(vcx, |panel, cx| {
        panel.skills[0].1 = "Run a review and check requirements before shipping. ".repeat(44);
        cx.notify();
    });
    vcx.run_until_parked();
    let skill = vcx.debug_bounds("skill-suggestion-skill").unwrap();
    vcx.simulate_mouse_move(skill.center(), None, Default::default());
    vcx.run_until_parked();
    vcx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    vcx.run_until_parked();
    let tip = vcx.debug_bounds("skill-advice-tooltip").unwrap();
    assert!(tip.top() >= px(0.) && tip.bottom() <= px(410.), "{tip:?}");
    let description = vcx.debug_bounds("skill-advice-tooltip-row-0").unwrap();
    let reason = vcx.debug_bounds("skill-advice-tooltip-row-1").unwrap();
    assert!(description.bottom() < reason.top());
    assert!(
        description.size.height > tip.size.height,
        "{description:?} {tip:?}"
    );
    vcx.simulate_mouse_move(tip.center(), None, Default::default());
    vcx.run_until_parked();
    vcx.simulate_event(gpui::ScrollEvent {
        source: gpui::ScrollSource::Pointer,
        position: tip.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-3000.))),
        touch_phase: gpui::TouchPhase::Moved,
        modifiers: Default::default(),
    });
    vcx.run_until_parked();
    let scrolled = vcx.debug_bounds("skill-advice-tooltip-row-1").unwrap();
    assert!(
        scrolled.bottom() <= tip.bottom() && scrolled.top() >= tip.top(),
        "{scrolled:?} {tip:?}"
    );
}
