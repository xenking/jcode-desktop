use super::*;

#[test]
fn recovery_classification_avoids_login_for_io_errors() {
    for message in [
        "I/O error: permission denied",
        "Connection closed",
        "Failed to read credentials file",
        "Unknown command",
        "I/O error reading /tmp/401/429.txt",
    ] {
        assert_eq!(recovery_kind(message), FailureKind::Other, "{message}");
    }
    for message in [
        "401 Unauthorized",
        "Authentication failed",
        "invalid_api_key",
    ] {
        assert_eq!(recovery_kind(message), FailureKind::Auth);
    }
    assert_eq!(recovery_kind("429 rate limit exceeded"), FailureKind::Quota);
    assert_eq!(recovery_kind("model does not exist"), FailureKind::Model);
}

#[test]
fn recovery_terminal_guidance_is_native_but_diagnostics_are_preserved() {
    let auth = "OpenAI token refresh failed; run /login to re-authenticate: invalid_grant";
    assert_eq!(recovery_kind(auth), FailureKind::Auth);
    let displayed = native_error_message(auth);
    assert!(!displayed.contains("/login"));
    assert!(displayed.contains("Log in again"));
    assert!(displayed.len() < 120);
    let model = "Model is not currently usable. Choose another model from `/model`.";
    assert_eq!(recovery_kind(model), FailureKind::Model);
    assert!(!native_error_message(model).contains("/model"));
}

fn error(message: &str) -> ApiEvent {
    ApiEvent::Error {
        code: jcode_sdk::api::ErrorCode::Internal,
        message: message.into(),
    }
}

#[gpui::test]
fn tool_output_timeout_does_not_create_a_recovery_card(cx: &mut gpui::TestAppContext) {
    let (bridge, _) = crate::harness::spawn_recording();
    let (panel, vcx) =
        cx.add_window_view(|_, cx| Panel::new("tool-test".into(), None, None, bridge, cx));
    panel.update(vcx, |panel, cx| {
        panel.load_history(vec![], vec![], cx);
        panel.apply(&ApiEvent::ToolStart { session_id: "tool-test".into(), call_id: "call".into(), name: "bg".into() }, cx);
        panel.apply(&ApiEvent::ToolDone { session_id: "tool-test".into(), call_id: "call".into(), name: "bg".into(), output: "grep: previous request timed out".into(), error: None, codemode: None, ask: None, memory: None }, cx);
        assert!(panel.items.iter().any(|item| matches!(item, Item::Tool { output, error: None, done: true, .. } if output.contains("timed out"))));
        assert!(!panel.items.iter().any(|item| matches!(item, Item::Error(_) | Item::Stopped(_))));
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("tool-inline").is_some());
    assert!(vcx.debug_bounds("recovery-error").is_none());
}

#[gpui::test]
fn local_error_text_is_not_reclassified_as_a_request_failure(cx: &mut gpui::TestAppContext) {
    let message = "Could not save a file named timed out.txt";
    let (bridge, _) = crate::harness::spawn_recording();
    let (panel, vcx) =
        cx.add_window_view(|_, cx| Panel::new("local-error".into(), None, None, bridge, cx));
    panel.update(vcx, |panel, cx| {
        panel.load_history(vec![], vec![], cx);
        panel.items.push(Item::error(message.into()));
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("recovery-error").is_some());
    // A local error has nothing to retry, but it can always be dismissed.
    assert!(vcx.debug_bounds("recovery-retry").is_none());
    assert!(vcx.debug_bounds("recovery-dismiss").is_some());
    let segments = super::super::text_document::segments_with_display(
        &Item::error(message.into()),
        0,
        expandable::Open::default(),
        &crate::config::display(),
    );
    assert!(segments.iter().any(|(_, text)| text.as_ref() == message));
}

#[gpui::test]
fn structured_runtime_failure_still_gets_friendly_summary(cx: &mut gpui::TestAppContext) {
    let (bridge, _) = crate::harness::spawn_recording();
    let (panel, vcx) =
        cx.add_window_view(|_, cx| Panel::new("runtime-error".into(), None, None, bridge, cx));
    panel.update(vcx, |panel, cx| {
        panel.load_history(vec![], vec![], cx);
        panel.apply(&error("provider request timed out"), cx);
        let item = panel
            .items
            .iter()
            .find(|item| matches!(item, Item::Error(_)))
            .unwrap();
        assert!(matches!(
            item,
            Item::Error(ErrorRow {
                source: ErrorSource::Runtime(jcode_sdk::api::ErrorCode::Internal),
                ..
            })
        ));
        let segments = super::super::text_document::segments_with_display(
            item,
            0,
            expandable::Open::default(),
            &crate::config::display(),
        );
        assert!(
            segments
                .iter()
                .any(|(_, text)| text.as_ref() == "The request timed out.")
        );
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("recovery-error").is_some());
}

#[gpui::test]
fn failed_tool_stays_in_its_row(cx: &mut gpui::TestAppContext) {
    let (bridge, _) = crate::harness::spawn_recording();
    let (panel, vcx) =
        cx.add_window_view(|_, cx| Panel::new("tool-failure".into(), None, None, bridge, cx));
    panel.update(vcx, |panel, cx| {
        panel.load_history(vec![], vec![], cx);
        panel.apply(&ApiEvent::ToolDone { session_id: "tool-failure".into(), call_id: "call".into(), name: "bash".into(), output: "output".into(), error: Some("command timed out".into()), codemode: None, ask: None, memory: None }, cx);
        assert!(matches!(panel.items.last(), Some(Item::Tool { error: Some(error), .. }) if error == "command timed out"));
        assert!(!panel.items.iter().any(|item| matches!(item, Item::Error(_) | Item::Stopped(_))));
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("tool-inline").is_some());
    assert!(vcx.debug_bounds("recovery-error").is_none());
}

fn failed_turn(panel: &mut Panel, message: &str, cx: &mut Context<Panel>) {
    panel.apply(
        &ApiEvent::TurnStopped {
            session_id: panel.session_id.clone(),
            reason: jcode_sdk::TurnStopReason::Failure,
            message: message.into(),
            provider_stop_reason: None,
        },
        cx,
    );
    panel.apply(&error(message), cx);
    panel.apply(
        &jcode_desktop_harness::synthetic_turn_done(&panel.session_id),
        cx,
    );
    assert!(matches!(panel.items.last(), Some(Item::Stopped(notice)) if notice.detail == message));
    assert!(
        !panel
            .items
            .iter()
            .any(|item| matches!(item, Item::Error(_))),
        "duplicate terminal error is suppressed"
    );
}

#[gpui::test]
fn temporary_access_check_offers_resume_not_a_login_or_model_switch(cx: &mut gpui::TestAppContext) {
    let message =
        "OpenAI API error 403 Forbidden: Unable to verify model access right now. Please retry.";
    assert_eq!(recovery_kind(message), RecoveryKind::AccessCheck);
    assert!(native_error_message(message).contains("model hasn't changed"));
    assert_eq!(
        recovery_kind("403 Forbidden: invalid credentials"),
        RecoveryKind::Auth
    );
    let (bridge, commands) = crate::harness::spawn_recording();
    let (panel, vcx) =
        cx.add_window_view(|_, cx| Panel::new("access-test".into(), None, None, bridge, cx));
    panel.update(vcx, |panel, cx| {
        panel.test_load_empty_history(cx);
        panel.items.push(Item::User("Original request".into()));
        failed_turn(panel, message, cx);
        panel.status = "idle".into();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("recovery-login").is_none());
    assert!(vcx.debug_bounds("recovery-choose-model").is_none());
    assert!(commands.try_recv().is_err());
    let resume = vcx.debug_bounds("recovery-resume").unwrap();
    vcx.simulate_click(resume.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        matches!(commands.try_recv(), Ok(Command::Send { content, .. }) if !content.contains("Original request"))
    );
    assert!(commands.try_recv().is_err());
}

#[gpui::test]
fn recovery_resume_click_sends_one_fresh_continuation_and_preserves_draft(
    cx: &mut gpui::TestAppContext,
) {
    for (status, stopped) in [("idle", false), ("connected", false), ("idle", true)] {
        let (bridge, commands) = crate::harness::spawn_recording();
        let (panel, vcx) =
            cx.add_window_view(|_, cx| Panel::new("resume-test".into(), None, None, bridge, cx));
        panel.update(vcx, |panel, cx| {
            panel.test_load_empty_history(cx);
            panel
                .items
                .push(Item::User("Original request must not be replayed".into()));
            panel.input.update(cx, |input, cx| {
                input.set_content("untouched draft".into(), cx)
            });
            if stopped {
                failed_turn(panel, "503 Service Unavailable: connection reset", cx);
            } else {
                panel.apply(&error("503 Service Unavailable: connection reset"), cx);
            }
            panel.status = status.into();
        });
        vcx.run_until_parked();
        assert!(commands.try_recv().is_err(), "no automatic replay");
        let resume = vcx
            .debug_bounds("recovery-retry")
            .expect("explicit Resume pill");
        vcx.simulate_click(resume.center(), gpui::Modifiers::default());
        vcx.run_until_parked();
        assert!(
            matches!(commands.try_recv(), Ok(Command::Send { content, images, .. })
            if content.starts_with("Continue the task from where you left off.")
                && !content.contains("Original request") && images.is_empty())
        );
        assert!(commands.try_recv().is_err());
        assert!(vcx.debug_bounds("recovery-retry").is_none());
        panel.update(vcx, |panel, cx| {
            // A stale painted click cannot submit twice while acceptance is pending.
            let row = ErrorRow::runtime(
                jcode_sdk::api::ErrorCode::Internal,
                "503 Service Unavailable: connection reset",
            );
            panel.retry_failed_turn(1, &row, cx);
            assert_eq!(panel.pending_users.len(), 1);
            assert_eq!(panel.input.read(cx).content.as_ref(), "untouched draft");
        });
        assert!(commands.try_recv().is_err());
    }
}

#[gpui::test]
fn cache_pause_resume_click_only_clears_the_owning_session_and_preserves_queue(
    cx: &mut gpui::TestAppContext,
) {
    use jcode_sdk::api::RuntimeCommand;

    let (bridge, commands) = crate::harness::spawn_recording();
    let (panel, vcx) =
        cx.add_window_view(|_, cx| Panel::new("work-cache-test".into(), None, None, bridge, cx));
    let failure = "Paused by cache protection: anthropic / claude sent 180001 uncached input tokens across 3 requests. No further model requests were sent. Use /cache resume to allow a new attempt.";
    panel.update(vcx, |panel, cx| {
        panel.load_history(vec![], vec![], cx);
        panel.items.push(Item::User("Original request".into()));
        panel.input.update(cx, |input, cx| {
            input.set_content("untouched draft".into(), cx)
        });
        let queue = serde_json::from_value(serde_json::json!({
            "ev": "queued_prompts", "session_id": "work-cache-test",
            "prompts": [{"client_id":"held", "content":"After yield", "mode":"after_yield"}]
        }))
        .unwrap();
        panel.apply(&queue, cx);
        failed_turn(panel, failure, cx);
    });
    vcx.run_until_parked();
    assert!(commands.try_recv().is_err());
    assert!(vcx.debug_bounds("recovery-retry").is_none());
    let selector = "recovery-cache-resume";
    let click_at = vcx
        .debug_bounds(selector)
        .expect("cache resume control")
        .center();
    vcx.simulate_click(click_at, gpui::Modifiers::default());
    vcx.simulate_click(click_at, gpui::Modifiers::default());
    vcx.run_until_parked();
    let assert_only_resume = || {
        assert!(matches!(commands.try_recv(), Ok(Command::RuntimeCommand {
            session_id, command: RuntimeCommand::Cache, args,
        }) if session_id == "work-cache-test" && args == ["resume"]));
        assert!(commands.try_recv().is_err());
    };
    assert_only_resume();

    panel.update(vcx, |panel, cx| {
        panel.apply(
            &ApiEvent::RuntimeCommandResult {
                session_id: "work-cache-test".into(),
                command: RuntimeCommand::Cache,
                data: serde_json::json!({"cache_resume_failed": true}),
                message: "Could not resume this session: unsupported command".into(),
            },
            cx,
        );
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("recovery-cache-resume-error").is_some());
    assert!(
        commands.try_recv().is_err(),
        "failure cannot retry automatically"
    );
    let retry_at = vcx
        .debug_bounds(selector)
        .expect("retry after failure")
        .center();
    vcx.simulate_click(retry_at, gpui::Modifiers::default());
    vcx.run_until_parked();
    assert_only_resume();

    panel.update(vcx, |panel, cx| {
        panel.apply(
            &ApiEvent::RuntimeCommandResult {
                session_id: "work-cache-test".into(),
                command: RuntimeCommand::Cache,
                data: serde_json::json!({"resumed": true}),
                message: "Cache protection cleared.".into(),
            },
            cx,
        );
        assert!(panel.has_queued_prompts());
        assert_eq!(panel.input.read(cx).content.as_ref(), "untouched draft");
        assert_eq!(
            panel
                .items
                .iter()
                .filter(|item| matches!(item, Item::User(_)))
                .count(),
            1
        );
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds(selector).is_none());
    assert!(commands.try_recv().is_err());

    panel.update(vcx, |panel, cx| {
        panel
            .items
            .push(Item::User("A subsequent explicit request".into()));
        failed_turn(panel, failure, cx);
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds(selector).is_some(),
        "the guard can trip again"
    );
    assert!(commands.try_recv().is_err());
}

#[gpui::test]
fn recovery_resume_never_bypasses_active_retry_or_queued_user_requests(
    cx: &mut gpui::TestAppContext,
) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let (panel, vcx) =
        cx.add_window_view(|_, cx| Panel::new("resume-test".into(), None, None, bridge, cx));
    for message in [
        "401 Unauthorized: connection reset",
        "400 bad request",
        "usage limit reached",
    ] {
        panel.update(vcx, |panel, cx| {
            panel.items.clear();
            panel.apply(&error(message), cx);
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("recovery-retry").is_none(), "{message}");
    }
    for provisional in [false, true] {
        panel.update(vcx, |panel, cx| {
            panel.items.clear();
            let mut notice = turn::StopNotice::from_event(
                if provisional {
                    &jcode_sdk::TurnStopReason::Failure
                } else {
                    &jcode_sdk::TurnStopReason::Interrupted
                },
                "connection reset",
                None,
            );
            notice.provisional = provisional;
            panel.record_stop(notice);
            cx.notify();
        });
        vcx.run_until_parked();
        assert!(
            vcx.debug_bounds("recovery-retry").is_none(),
            "cancellation/provisional loss is not permission to resume"
        );
    }
    panel.update(vcx, |panel, cx| {
        panel.items.clear();
        panel.apply(&error("connection reset"), cx);
        panel.apply(
            &ApiEvent::ConnectionPhase {
                session_id: "resume-test".into(),
                phase: "retrying in 2s (1/3)".into(),
            },
            cx,
        );
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("recovery-retry").is_none());
    panel.update(vcx, |panel, cx| {
        panel.submit_or_queue("queued user priority".into(), vec![], true, cx);
        panel.apply(&error("connection reset"), cx);
        let row = ErrorRow::runtime(jcode_sdk::api::ErrorCode::Internal, "connection reset");
        panel.retry_failed_turn(0, &row, cx);
        assert!(panel.has_queued_prompts());
        assert!(panel.prompt_queue.paused);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("recovery-retry").is_none());
    assert!(
        commands.try_recv().is_err(),
        "a synthetic continuation cannot jump the queue"
    );
}

#[gpui::test]
fn recovery_failover_preserves_cost_and_requires_model_choice_consent(
    cx: &mut gpui::TestAppContext,
) {
    let offer = jcode_base::provider::ProviderFailoverPrompt {
        from_provider: "openai".into(),
        from_label: "OpenAI".into(),
        to_provider: "minimax".into(),
        to_label: "MiniMax".into(),
        target_route: Some("minimax:new-model".into()),
        reason: "503 Service Unavailable".into(),
        estimated_input_chars: 48000,
        estimated_input_tokens: 12000,
    }
    .to_error_message();
    let native = native_error_message(&offer);
    assert!(native.contains("OpenAI") && native.contains("MiniMax"));
    assert!(native.contains("12000 input tokens") && native.contains("48000 characters"));
    assert!(native.contains("confirm") && !native.contains("[jcode-provider-failover]"));
    let (bridge, commands) = crate::harness::spawn_recording();
    let (panel, vcx) =
        cx.add_window_view(|_, cx| Panel::new("failover-test".into(), None, None, bridge, cx));
    vcx.update(|_, cx| Panel::connect_input(&panel, cx));
    panel.update(vcx, |panel, cx| {
        panel.available_models = vec!["minimax:new-model".into()];
        panel.input.update(cx, |input, cx| {
            input.set_command_models(panel.available_models.clone(), cx);
            input.set_content("keep draft".into(), cx);
        });
        failed_turn(panel, &offer, cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("recovery-retry").is_none());
    assert!(
        commands.try_recv().is_err(),
        "failover never switches providers automatically"
    );
    let copy = vcx.debug_bounds("recovery-copy").unwrap();
    vcx.simulate_click(copy.center(), gpui::Modifiers::default());
    vcx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some(offer.as_str())
        )
    });
    let choose = vcx.debug_bounds("recovery-choose-model").unwrap();
    vcx.simulate_click(choose.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        commands.try_recv().is_err(),
        "opening choices is not consent to switch"
    );
    let route = vcx.debug_bounds("slash-command-row-0").unwrap();
    vcx.simulate_click(route.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        matches!(commands.try_recv(), Ok(Command::SetModel { model, .. }) if model == "minimax:new-model")
    );
    assert!(
        commands.try_recv().is_err(),
        "choosing a route does not replay the request"
    );
    panel.read_with(vcx, |panel, cx| {
        assert_eq!(panel.input.read(cx).content.as_ref(), "keep draft")
    });
}

#[gpui::test]
fn recovery_actual_clicks_switch_models_copy_errors_and_open_login(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let (workspace, vcx) = cx.add_window_view(|_, cx| {
        let mut workspace =
            crate::workspace::Workspace::for_test(crate::learning::Coach::new(), cx);
        workspace.set_test_bridge(bridge);
        workspace.push_test_panel("session-a", cx);
        workspace
    });
    let panel = workspace
        .read_with(vcx, |workspace, _| workspace.test_panel(0))
        .unwrap();
    vcx.update(|_, cx| Panel::connect_input(&panel, cx));
    panel.update(vcx, |panel, cx| {
        panel.input.update(cx, |input, cx| {
            input.set_content("keep this draft".into(), cx)
        });
        panel.apply(
            &ApiEvent::RuntimeInfo {
                speed_mode: Default::default(),
                speed_options: Vec::new(),
                session_id: "session-a".into(),
                provider: None,
                model: None,
                reasoning_effort: None,
                auth_method: None,
                account_label: None,
                account_masked_email: None,
                routes: vec![
                    jcode_sdk::ModelRouteInfo {
                        account: None,
                        icon: None,
                        speed_options: Vec::new(),
                        reasoning_efforts: None,
                        usage: None,
                        model: "openai:test".into(),
                        provider: "openai".into(),
                        api_method: "openai-api-key".into(),
                        available: true,
                        detail: String::new(),
                    },
                    jcode_sdk::ModelRouteInfo {
                        account: None,
                        icon: None,
                        speed_options: Vec::new(),
                        reasoning_efforts: None,
                        usage: None,
                        model: "unavailable".into(),
                        provider: "openai".into(),
                        api_method: "openai-api-key".into(),
                        available: false,
                        detail: String::new(),
                    },
                ],
            },
            cx,
        );
        panel.apply(&error("429 rate limit exceeded"), cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("recovery-model-0-0").is_none());
    let choose = vcx
        .debug_bounds("recovery-choose-model")
        .expect("compact recovery action");
    vcx.simulate_click(choose.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    let row = vcx
        .debug_bounds("slash-command-row-0")
        .expect("native model choice");
    assert!(vcx.debug_bounds("recovery-model-picker-1").is_none());
    vcx.simulate_click(row.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        matches!(commands.try_recv(), Ok(Command::SetModel { session_id, model }) if session_id == "session-a" && model == "openai-api:test")
    );
    assert!(
        commands.try_recv().is_err(),
        "recovery never automatically resends a prompt"
    );
    panel.read_with(vcx, |panel, cx| {
        assert_eq!(panel.input.read(cx).content.as_ref(), "keep this draft")
    });

    panel.update(vcx, |panel, cx| {
        panel.items.clear();
        panel.apply(&error("I/O error: permission denied"), cx);
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("recovery-login").is_none());
    assert!(vcx.debug_bounds("recovery-model-0-0").is_none());
    let copy = vcx
        .debug_bounds("recovery-copy")
        .expect("generic errors have a relevant action");
    vcx.simulate_click(copy.center(), gpui::Modifiers::default());
    vcx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("I/O error: permission denied")
        )
    });

    panel.update(vcx, |panel, cx| panel.open_recovery_models(cx));
    vcx.run_until_parked();
    let row = vcx
        .debug_bounds("slash-command-row-0")
        .expect("native picker route");
    vcx.simulate_click(row.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        matches!(commands.try_recv(), Ok(Command::SetModel { model, .. }) if model == "openai-api:test")
    );
    assert!(vcx.debug_bounds("recovery-model-picker").is_none());

    panel.update(vcx, |panel, cx| {
        panel.items.clear();
        panel.apply(&error("401 Unauthorized"), cx);
    });
    vcx.run_until_parked();
    let login = vcx
        .debug_bounds("recovery-login")
        .expect("auth error login button");
    vcx.simulate_click(login.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    panel.read_with(vcx, |panel, cx| {
        assert!(panel.login.is_some());
        assert_eq!(panel.input.read(cx).content.as_ref(), "keep this draft");
    });
    assert!(commands.try_recv().is_err());
}

#[gpui::test]
fn recovery_empty_model_picker_offers_native_connect_and_refresh(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let (panel, vcx) =
        cx.add_window_view(|_, cx| Panel::new("empty-models".into(), None, None, bridge, cx));
    panel.update(vcx, |panel, cx| {
        panel.input.update(cx, |input, cx| {
            input.set_content("untouched draft".into(), cx)
        });
        panel.open_model_picker(cx);
        assert!(
            panel.items.is_empty(),
            "empty models no longer append slash-command instructions"
        );
    });
    vcx.run_until_parked();
    let refresh = vcx
        .debug_bounds("recovery-refresh-models")
        .expect("refresh button");
    vcx.simulate_click(refresh.center(), gpui::Modifiers::default());
    assert!(
        matches!(commands.try_recv(), Ok(Command::RefreshRuntime { session_id }) if session_id == "empty-models")
    );
    let connect = vcx
        .debug_bounds("recovery-connect-account")
        .expect("connect button");
    vcx.simulate_click(connect.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    panel.read_with(vcx, |panel, cx| {
        assert!(panel.login.is_some());
        assert!(!panel.recovery_picker_open);
        assert_eq!(panel.input.read(cx).content.as_ref(), "untouched draft");
    });
    assert!(commands.try_recv().is_err());
}

const REFRESH_TOKEN_ERROR: &str = "openai refresh token was previously rejected by the provider and cannot be refreshed. Run `jcode login --provider openai` to mint a fresh token.";

#[test]
fn recovery_refresh_token_error_and_arbitrary_cli_guidance_use_native_summaries() {
    for original in [
        REFRESH_TOKEN_ERROR,
        "Authentication failed. Please execute some-other-cli auth login --token foo.",
        "Model unavailable. Run `jcode --model another-model` in your terminal.",
    ] {
        let native = native_error_message(original);
        assert!(!native.contains("jcode"));
        assert!(!native.contains("some-other-cli"));
        assert!(!native.contains("--"));
        assert!(native.len() < 120);
    }
    assert_eq!(recovery_kind(REFRESH_TOKEN_ERROR), FailureKind::Auth);
    assert_eq!(
        native_error_message("I/O failure: read only"),
        "I/O failure: read only"
    );
}

#[gpui::test]
fn recovery_many_routes_stay_compact_until_choose_model_is_clicked(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let (panel, vcx) =
        cx.add_window_view(|_, cx| Panel::new("compact".into(), None, None, bridge, cx));
    vcx.update(|_, cx| Panel::connect_input(&panel, cx));
    panel.update(vcx, |panel, cx| {
        panel.available_models = (0..80).map(|n| format!("minimax:model-{n:02}")).collect();
        panel.input.update(cx, |input, cx| {
            input.set_command_models(panel.available_models.clone(), cx);
            input.set_content("preserve draft".into(), cx)
        });
        panel.apply(&error(REFRESH_TOKEN_ERROR), cx);
    });
    vcx.run_until_parked();
    let card = vcx.debug_bounds("recovery-error").expect("error card");
    assert!(
        card.size.height < px(130.),
        "error should not grow with route count: {card:?}"
    );
    assert!(vcx.debug_bounds("recovery-model-choices").is_none());
    assert!(vcx.debug_bounds("recovery-login").is_some());
    let copy = vcx.debug_bounds("recovery-copy").unwrap();
    vcx.simulate_click(copy.center(), gpui::Modifiers::default());
    vcx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some(REFRESH_TOKEN_ERROR)
        )
    });
    let choose = vcx.debug_bounds("recovery-choose-model").unwrap();
    vcx.simulate_click(choose.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    let picker = vcx
        .debug_bounds("slash-command-overlay")
        .expect("shared model menu");
    assert!(picker.top() >= px(0.), "menu must stay inside the viewport");
    assert!(picker.size.height <= px(490.));
    assert!(vcx.debug_bounds("recovery-model-picker").is_none());
    let row = vcx.debug_bounds("slash-command-row-0").unwrap();
    assert!(row.size.height >= px(20.));
    vcx.simulate_click(row.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        matches!(commands.try_recv(), Ok(Command::SetModel { model, .. }) if model == "minimax:model-00")
    );
    assert!(commands.try_recv().is_err());
    assert!(vcx.debug_bounds("recovery-model-picker").is_none());
    panel.read_with(vcx, |panel, cx| {
        assert_eq!(panel.input.read(cx).content.as_ref(), "preserve draft")
    });
}

#[gpui::test]
fn every_error_card_dismisses_and_a_stopped_failure_goes_with_it(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let (panel, vcx) =
        cx.add_window_view(|_, cx| Panel::new("dismiss-test".into(), None, None, bridge, cx));
    let refused = "The projected request to claude-opus-5-5 still needs ~154K tokens (target <150K); refusing to send it";
    panel.update(vcx, |panel, cx| {
        panel.load_history(vec![], vec![], cx);
        panel.items.push(Item::User("Long request".into()));
        failed_turn(panel, refused, cx);
    });
    vcx.run_until_parked();
    // Sending the same request again is refused the same way: no Retry.
    assert!(vcx.debug_bounds("recovery-retry").is_none());
    let dismiss = vcx
        .debug_bounds("recovery-dismiss")
        .expect("a failed turn can be dismissed");
    vcx.simulate_click(dismiss.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("recovery-error").is_none());
    assert!(vcx.debug_bounds("response-stop-notice").is_none());
    panel.read_with(vcx, |panel, _| {
        assert!(matches!(panel.items.last(), Some(Item::Stopped(notice)) if notice.dismissed));
        assert_eq!(super::super::clean_chat::active_error(&panel.items), None);
    });
    assert!(commands.try_recv().is_err(), "dismissing sends nothing");
}

#[gpui::test]
fn paused_recovery_offers_retry_which_continues_the_turn(cx: &mut gpui::TestAppContext) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let (panel, vcx) =
        cx.add_window_view(|_, cx| Panel::new("paused-test".into(), None, None, bridge, cx));
    panel.update(vcx, |panel, cx| {
        panel.load_history(vec![], vec![], cx);
        panel.items.push(Item::User("Original request".into()));
        failed_turn(panel, "stream error: connection reset by peer", cx);
        panel.report_error(
            ErrorRow::recovery_paused(3, "stream error: connection reset by peer".into()),
            cx,
        );
        panel.status = "idle".into();
    });
    vcx.run_until_parked();
    let retries = vcx
        .debug_bounds("recovery-retry")
        .expect("paused recovery can be retried");
    assert!(vcx.debug_bounds("recovery-dismiss").is_some());
    vcx.simulate_click(retries.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        matches!(commands.try_recv(), Ok(Command::Send { content, .. })
        if content.starts_with("Continue the task from where you left off."))
    );
    assert!(commands.try_recv().is_err());
}
