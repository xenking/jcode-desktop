use crate::harness::session::{SessionTransports, worker::session_worker_loop};

#[test]
fn malformed_protocol_frame_stops_worker_without_reconnect_or_prompt_replay() {
    for ui_id in [
        "same-id".to_owned(),
        remote::namespace("desktop", "same-id"),
    ] {
        let (client, server) = Server::new();
        let (_commands, rx) = channel();
        let (tx, updates) = update_channel();
        let (done_tx, done) = channel();
        let worker_id = ui_id.clone();
        let worker = std::thread::spawn(move || {
            session_worker_with_connector(worker_id, rx, tx, Some(client), |_| {
                panic!("corrupt protocol must not enter a reconnect loop")
            });
            done_tx.send(()).unwrap();
        });
        assert!(matches!(server.next(), ApiRequest::GetHistory { .. }));
        assert!(matches!(server.next(), ApiRequest::GetRuntimeInfo { .. }));
        {
            let mut writer = server.writer.lock().unwrap();
            writer.write_all(b"corrupt frame\n").unwrap();
            writer.flush().unwrap();
        }
        done.recv_timeout(Duration::from_secs(2))
            .expect("fatal protocol error must stop promptly");
        worker.join().unwrap();
        let mut reported = false;
        while let Ok(update) = updates.try_recv() {
            if let Update::CommandFailed { session_id, reason } = update {
                assert_eq!(session_id, ui_id);
                assert!(reason.contains("protocol") && reason.contains("reconnect stopped"));
                reported = true;
            }
        }
        assert!(reported, "fatal protocol error must be actionable");
        server.disconnect();
    }
}

#[test]
fn protocol_failure_during_connect_stops_after_one_attempt() {
    let (_commands, rx) = channel();
    let (tx, updates) = update_channel();
    let mut attempts = 0;
    session_worker_with_connector("same-id".into(), rx, tx, None, |_| {
        attempts += 1;
        assert_eq!(
            attempts, 1,
            "permanent handshake corruption must not reconnect"
        );
        Err(jcode_sdk::Error::new(
            jcode_sdk::ErrorKind::Protocol,
            "invalid handshake frame",
        ))
    });
    assert_eq!(attempts, 1);
    let mut received = Vec::new();
    while let Ok(update) = updates.try_recv() {
        received.push(update);
    }
    assert!(received.iter().any(|update| matches!(
        update,
        Update::OpenrigHostIdentity {
            self_host_id: None,
            ..
        }
    )));
    assert!(
        received
            .iter()
            .any(|update| matches!(update, Update::SessionLost { .. }))
    );
    assert!(
        received
            .iter()
            .any(|update| matches!(update, Update::CommandFailed { .. }))
    );
}

fn unknown_session_server(
    reject_attach: bool,
    reject_send: bool,
) -> (JcodeClient, UnixStream, std::thread::JoinHandle<()>) {
    let (socket, server) = UnixStream::pair().unwrap();
    let shutdown_handle = server.try_clone().unwrap();
    let mut reader = BufReader::new(server.try_clone().unwrap());
    let mut writer = server;
    let handle = std::thread::spawn(move || {
        while let Ok(frame) = read_frame::<_, ClientFrame>(&mut reader) {
            let event = match &frame.request {
                ApiRequest::Hello { .. } => ApiEvent::HelloOk {
                    version: jcode_sdk::api::API_VERSION_MAJOR,
                    server: "unknown-session-test".into(),
                    capabilities: vec![],
                    runtime_identity: None,
                },
                ApiRequest::Ping => ApiEvent::Pong,
                ApiRequest::AttachSession { session_id, .. } if reject_attach => ApiEvent::Error {
                    code: jcode_sdk::api::ErrorCode::UnknownSession,
                    message: format!(
                        "Unknown session '{session_id}' or session could not be loaded for attachment: No such file or directory (os error 2)"
                    ),
                },
                ApiRequest::AttachSession { session_id, .. } => ApiEvent::Attached {
                    session: info(session_id),
                    pending_ask_ids: None,
                },
                ApiRequest::GetHistory { session_id, .. } => ApiEvent::History {
                    session_id: session_id.clone(),
                    messages: vec![],
                    images: vec![],
                },
                ApiRequest::GetRuntimeInfo { session_id } => ApiEvent::RuntimeInfo {
                    session_id: session_id.clone(),
                    provider: None,
                    model: None,
                    routes: vec![],
                    reasoning_effort: None,
                    auth_method: None,
                    account_label: None,
                    account_masked_email: None,
                    speed_mode: Default::default(),
                    speed_options: Vec::new(),
                },
                ApiRequest::SendMessage { session_id, .. } if reject_send => ApiEvent::Error {
                    code: jcode_sdk::api::ErrorCode::UnknownSession,
                    message: format!("Unknown session '{session_id}'"),
                },
                ApiRequest::DetachSession { .. } => ApiEvent::Ok,
                _ => ApiEvent::Ok,
            };
            if write_frame(&mut writer, &ServerFrame::reply(frame.id, event)).is_err() {
                break;
            }
        }
    });
    let client = JcodeClient::connect_with(
        Box::new(Transport(socket)),
        ConnectOptions {
            ensure_runtime: false,
            request_timeout: Some(Duration::from_secs(2)),
            ..Default::default()
        },
    )
    .unwrap();
    (client, shutdown_handle, handle)
}

#[test]
fn unknown_local_session_during_attach_emits_missing_and_stops_immediately() {
    let ui_id = "session_mosquito_missing".to_owned();
    let (_commands, rx) = channel();
    let (tx, updates) = update_channel();
    let mut attempts = 0;
    let mut servers = Vec::new();
    session_worker_with_connector(ui_id.clone(), rx, tx, None, |_| {
        attempts += 1;
        assert_eq!(
            attempts, 1,
            "unknown_session must not retry attach in a loop"
        );
        let (client, shutdown, server) = unknown_session_server(true, false);
        servers.push((shutdown, server));
        Ok(client)
    });
    assert_eq!(attempts, 1);
    let mut missing = false;
    while let Ok(update) = updates.try_recv() {
        match update {
            Update::SessionMissing {
                session_id, reason, ..
            } => {
                assert_eq!(session_id, ui_id);
                assert!(reason.contains("Unknown session"), "reason: {reason}");
                missing = true;
            }
            Update::SessionLost { reason, .. } => {
                panic!("unknown_session must not emit SessionLost reconnect banner: {reason}");
            }
            _ => {}
        }
    }
    assert!(missing, "worker must emit Update::SessionMissing");
    for (shutdown, server) in servers {
        let _ = shutdown.shutdown(std::net::Shutdown::Both);
        let _ = server.join();
    }
}

#[test]
fn unknown_session_during_send_verifies_via_attach_and_emits_session_missing() {
    let (initial_client, initial_shutdown, initial_server) = unknown_session_server(false, true);
    let (commands, rx) = channel();
    let (tx, updates) = update_channel();
    let (done_tx, done) = channel();
    let reconnects = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let reconnects_worker = reconnects.clone();
    let worker = std::thread::spawn(move || {
        let mut servers = Vec::new();
        session_worker_with_connector(
            "session_evicted".into(),
            rx,
            tx,
            Some(initial_client),
            |_| {
                reconnects_worker.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let (client, shutdown, server) = unknown_session_server(true, false);
                servers.push((shutdown, server));
                Ok(client)
            },
        );
        for (shutdown, server) in servers {
            let _ = shutdown.shutdown(std::net::Shutdown::Both);
            let _ = server.join();
        }
        let _ = done_tx.send(());
    });
    wait_update(&updates, |u| matches!(u, Update::SessionConnected { .. }));
    commands
        .send(SessionCommand::Send {
            client_id: None,
            resume_cache_pause: false,
            content: "hi".into(),
            images: vec![],
            attachments: vec![],
        })
        .unwrap();
    done.recv_timeout(Duration::from_secs(3))
        .expect("worker must stop after confirming missing session");
    worker.join().unwrap();
    let _ = initial_shutdown.shutdown(std::net::Shutdown::Both);
    let _ = initial_server.join();
    assert_eq!(reconnects.load(std::sync::atomic::Ordering::SeqCst), 1);

    let mut saw_missing = false;
    while let Ok(update) = updates.try_recv() {
        match update {
            Update::SessionMissing { session_id, .. } => {
                assert_eq!(session_id, "session_evicted");
                saw_missing = true;
            }
            Update::SendFailed { reason, .. } => {
                panic!("missing session send must heal instead of SendFailed: {reason}");
            }
            _ => {}
        }
    }
    assert!(saw_missing, "worker must emit Update::SessionMissing");
}

#[test]
fn live_handoff_is_scoped_to_one_window_and_one_local_chat() {
    let first = SessionTransports::for_launch(Some("same-id".into()), Some("/first.sock".into()));
    let second = SessionTransports::for_launch(Some("same-id".into()), Some("/second.sock".into()));
    assert_eq!(
        first.socket_for("same-id"),
        Some(std::path::Path::new("/first.sock"))
    );
    assert_eq!(
        second.socket_for("same-id"),
        Some(std::path::Path::new("/second.sock"))
    );
    assert_eq!(first.socket_for("unrelated"), None);
    let remote = remote::namespace("example", "same-id");
    assert!(
        SessionTransports::for_launch(Some(remote), Some("/first.sock".into()))
            .live
            .is_none()
    );
    let bad = SessionTransports::for_launch(Some("same-id".into()), Some("relative".into()));
    assert!(
        matches!(bad.connect_local("same-id", "panel"), Err(error) if error.kind == jcode_sdk::ErrorKind::InvalidOption)
    );
}

#[test]
fn live_handoff_retries_the_same_id_instead_of_replacing_a_missing_session() {
    let (commands, rx) = channel();
    let (tx, updates) = update_channel();
    let worker = std::thread::spawn(move || {
        let mut servers = Vec::new();
        session_worker_loop("session_tui".into(), rx, tx, None, true, false, |address| {
            assert_eq!(address.session_id, "session_tui");
            assert!(address.host.is_none());
            let (client, shutdown, server) = unknown_session_server(servers.is_empty(), false);
            servers.push((shutdown, server));
            Ok(client)
        });
        assert_eq!(servers.len(), 2);
        for (shutdown, server) in servers {
            let _ = shutdown.shutdown(std::net::Shutdown::Both);
            server.join().unwrap();
        }
    });
    wait_update(&updates, |u| match u {
        Update::SessionConnected { session_id } => session_id == "session_tui",
        Update::SessionMissing { .. } => panic!("handoff must never request a replacement"),
        _ => false,
    });
    commands.send(SessionCommand::Stop).unwrap();
    worker.join().unwrap();
}

#[test]
fn clean_history_negotiates_before_first_page_and_loads_full_on_demand() {
    for supports_clean in [false, true] {
        let mut caps = vec!["bounded_history_v1".to_owned()];
        if supports_clean {
            caps.push("clean_history_v1".into());
        }
        let (client, server) = Server::with_fixture(0, 0, None, None, None, (vec![], vec![]), caps);
        let (commands, rx) = channel();
        let (tx, updates) = update_channel();
        let worker = std::thread::spawn(move || {
            session_worker_loop("same-id".into(), rx, tx, Some(client), false, true, |_| {
                panic!("unexpected reconnect")
            })
        });
        assert!(
            matches!(server.next(),ApiRequest::GetHistoryPage{before:None,clean_chat,compact_error_runs,..} if clean_chat==supports_clean && compact_error_runs!=supports_clean)
        );
        assert!(matches!(server.next(), ApiRequest::GetRuntimeInfo { .. }));
        let mut received = false;
        while let Ok(update) = updates.try_recv() {
            if let Update::BoundedHistory { clean_chat, .. } = update {
                assert_eq!(clean_chat, supports_clean.then_some(true));
                received = true;
            }
        }
        assert!(received);
        commands
            .send(SessionCommand::GetHistoryPage {
                before: None,
                clean_chat: false,
            })
            .unwrap();
        assert!(matches!(
            server.next(),
            ApiRequest::GetHistoryPage {
                before: None,
                clean_chat: false,
                compact_error_runs: true,
                ..
            }
        ));
        commands.send(SessionCommand::Stop).unwrap();
        worker.join().unwrap();
    }
}
