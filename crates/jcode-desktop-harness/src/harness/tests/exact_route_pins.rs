fn exact_route_fixture() -> jcode_sdk::ModelRouteInfo {
    jcode_sdk::ModelRouteInfo {
        model: "claude-opus-4-8".into(),
        provider: "Anthropic".into(),
        api_method: "claude-oauth@work".into(),
        account: Some("claude:work".into()),
        icon: None,
        available: true,
        detail: String::new(),
        speed_options: Vec::new(),
        reasoning_efforts: None,
        usage: None,
    }
}

const PIN_EXPIRY: u64 = 1_900_000_000;

fn exact_route_reply(
    action: &jcode_sdk::RoutingIntentAction,
    effective: &mut Option<jcode_sdk::RoutingRoutePin>,
) -> ApiEvent {
    use jcode_sdk::RoutingIntentAction::*;
    match action {
        RoutePinStatus => {}
        RoutePinStatusForServer => return ApiEvent::RoutePinStatus { pin: None },
        PinRoute {
            model,
            provider,
            api_method,
            account,
            duration_secs,
        } => {
            assert_eq!(*duration_secs, Some(3_600));
            *effective = Some(jcode_sdk::RoutingRoutePin {
                model: model.clone(),
                provider: provider.clone(),
                api_method: api_method.clone(),
                account: account.clone(),
                scope: jcode_sdk::RoutingRoutePinScope::Session,
                expires_at: Some(PIN_EXPIRY),
            });
        }
        UnpinRoute => *effective = None,
        other => panic!("unexpected route action {other:?}"),
    }
    ApiEvent::RoutePinStatus {
        pin: effective.clone(),
    }
}

#[test]
fn exact_work_route_pin_state_survives_reconnect_without_replaying_stale_clicks() {
    use jcode_sdk::RoutingIntentAction::{PinRoute, UnpinRoute};
    let host = "paired:0123456789abcdef0123456789abcdef";
    let ui_id = remote::namespace(host, "same-id");
    let (commands, rx) = channel();
    let (tx, updates) = update_channel();
    let (ready, servers) = channel();
    let state = Arc::new(Mutex::new(None));
    let runtime_state = state.clone();
    let worker_id = ui_id.clone();
    let worker = std::thread::spawn(move || {
        session_worker_with_connector(worker_id, rx, tx, None, |address| {
            assert_eq!(address.host.as_deref(), Some(host));
            assert_eq!(address.session_id, "same-id");
            let (client, server) =
                Server::with_ledger(0, 0, None, None, Some(runtime_state.clone()));
            ready.send(server).unwrap();
            Ok(client)
        });
    });
    let first = servers.recv_timeout(Duration::from_secs(4)).unwrap();
    let view = || {
        let update = wait_update(
            &updates,
            |update| matches!(update, Update::RoutePins { session_id, .. } if session_id == &ui_id),
        );
        let Update::RoutePins { result, .. } = update else {
            unreachable!()
        };
        result.unwrap()
    };
    let reply = |id, succeeded| {
        wait_update(&updates, |update| {
            matches!(update, Update::RoutePinSettled { session_id, attachment_id, result }
            if session_id == &ui_id && *attachment_id == id && result.is_ok() == succeeded)
        });
    };
    commands.send(SessionCommand::RefreshRoutingView).unwrap();
    wait_update(
        &updates,
        |update| matches!(update, Update::SessionRoutingView { result: Ok(routes), .. } if routes.mode == "shadow"),
    );
    let initial = view();
    assert!(initial.effective.is_none());
    let route = exact_route_fixture();
    assert_eq!(initial.routes.unwrap(), vec![route.clone()]);
    let account = route.account.unwrap();
    let pin_action = PinRoute {
        model: route.model,
        provider: route.provider,
        api_method: route.api_method,
        account: account.clone(),
        duration_secs: Some(3_600),
    };
    commands
        .send(SessionCommand::UpdateRoutePin {
            attachment_id: initial.attachment_id,
            action: pin_action.clone(),
        })
        .unwrap();
    let snapshot = view();
    let effective = snapshot.effective.unwrap();
    assert_eq!(effective.account, account);
    assert_eq!(effective.expires_at, Some(PIN_EXPIRY));
    reply(initial.attachment_id, true);
    assert!(first.requests.try_iter().any(|request| matches!(request, ApiRequest::RoutingIntent { session_id, action } if session_id == "same-id" && action == pin_action)));

    first.disconnect();
    wait_update(
        &updates,
        |update| matches!(update, Update::SessionLost { session_id, .. } if session_id == &ui_id),
    );
    let replacement = servers.recv_timeout(Duration::from_secs(4)).unwrap();
    let reconnected = view();
    assert_ne!(initial.attachment_id, reconnected.attachment_id);
    assert_eq!(reconnected.effective, Some(effective.clone()));

    commands
        .send(SessionCommand::UpdateRoutePin {
            attachment_id: initial.attachment_id,
            action: UnpinRoute,
        })
        .unwrap();
    reply(initial.attachment_id, false);
    assert!(!replacement.requests.try_iter().any(|request| matches!(
        request,
        ApiRequest::RoutingIntent {
            action: UnpinRoute,
            ..
        }
    )));
    assert_eq!(*state.lock().unwrap(), Some(effective));

    commands
        .send(SessionCommand::UpdateRoutePin {
            attachment_id: reconnected.attachment_id,
            action: UnpinRoute,
        })
        .unwrap();
    assert!(view().effective.is_none());
    reply(reconnected.attachment_id, true);
    commands.send(SessionCommand::Stop).unwrap();
    worker.join().unwrap();
    replacement.disconnect();
}

#[test]
fn paired_routing_multiplier_roundtrips_set_and_clear() {
    let host = "paired:0123456789abcdef0123456789abcdef";
    let ui_id = remote::namespace(host, "same-id");
    let (commands, rx) = channel();
    let (tx, updates) = update_channel();
    let state = Arc::new(Mutex::new(None));
    let runtime_state = state.clone();
    let worker_id = ui_id.clone();
    let worker = std::thread::spawn(move || {
        session_worker_with_connector(worker_id, rx, tx, None, |address| {
            assert_eq!(address.host.as_deref(), Some(host));
            assert_eq!(address.session_id, "same-id");
            let (client, _server) =
                Server::with_ledger(0, 0, None, None, Some(runtime_state.clone()));
            Ok(client)
        });
    });
    let capacity = || {
        let update = wait_update(
            &updates,
            |update| matches!(update, Update::RoutingMultiplierResult { session_id, .. } if session_id == &ui_id),
        );
        let Update::RoutingMultiplierResult { result, .. } = update else {
            unreachable!()
        };
        result.unwrap().accounts[0]
            .capacity
            .clone()
            .expect("capacity")
    };
    commands
        .send(SessionCommand::SetRoutingMultiplier {
            account: "claude:team".into(),
            multiplier: Some(20.0),
        })
        .unwrap();
    let set = capacity();
    assert_eq!((set.multiplier, set.scale_source.as_str()), (20.0, "plan default"));
    commands
        .send(SessionCommand::SetRoutingMultiplier {
            account: "claude:team".into(),
            multiplier: None,
        })
        .unwrap();
    let cleared = capacity();
    assert_eq!(cleared.multiplier, 1.0);
    commands.send(SessionCommand::Stop).unwrap();
    worker.join().unwrap();
}
