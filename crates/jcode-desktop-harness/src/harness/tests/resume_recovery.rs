use super::*;
use jcode_harness_api_server::translate::{BridgeState, Outbound};
use jcode_sdk::api::{ApiRequest, ClientFrame, ErrorCode, ServerFrame, read_frame, write_frame};
use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::Instant;

const SESSION: &str = "work-reconnect-fixture";
const CONFLICT: &str = "Session 'work-reconnect-fixture' is already live but could not be shared safely with this connection.";

#[derive(Clone, Copy)]
enum AttachReply {
    Accepted,
    LegacyConflict,
    InvalidRequest,
}

struct SocketTransport(UnixStream);

impl jcode_sdk::Transport for SocketTransport {
    fn shutdown_handle(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        let stream = self.0.try_clone().unwrap();
        Some(Arc::new(move || {
            let _ = stream.shutdown(Shutdown::Both);
        }))
    }

    fn split(
        self: Box<Self>,
    ) -> jcode_sdk::Result<(Box<dyn BufRead + Send>, Box<dyn Write + Send>)> {
        let writer = self.0.try_clone().unwrap();
        Ok((Box::new(BufReader::new(self.0)), Box::new(writer)))
    }
}

fn connect(
    reply: AttachReply,
    requests: Sender<(Instant, ApiRequest)>,
) -> (JcodeClient, UnixStream) {
    let (client, mut server) = UnixStream::pair().unwrap();
    let mut reader = BufReader::new(server.try_clone().unwrap());
    let shutdown = server.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut bridge = BridgeState::default();
        while let Ok(frame) = read_frame::<_, ClientFrame>(&mut reader) {
            let request = frame.request.clone();
            if !matches!(request, ApiRequest::Hello { .. } | ApiRequest::Ping) {
                let _ = requests.send((Instant::now(), request.clone()));
            }
            let response = match request {
                ApiRequest::Hello { .. } => ApiEvent::HelloOk {
                    version: jcode_sdk::api::API_VERSION_MAJOR,
                    server: "work-protocol-fixture".into(),
                    capabilities: vec![],
                    runtime_identity: None,
                },
                ApiRequest::Ping => ApiEvent::Pong,
                ApiRequest::AttachSession { ref session_id } => {
                    assert_eq!(session_id, SESSION);
                    let legacy =
                        bridge.api_request_to_legacy(&serde_json::to_value(&frame).unwrap());
                    let Outbound::Legacy(subscribe) = &legacy[0] else {
                        panic!("expected legacy subscribe, got {legacy:?}");
                    };
                    assert_eq!(subscribe["type"], "subscribe");
                    assert_eq!(subscribe["target_session_id"], SESSION);
                    assert_ne!(subscribe["allow_session_takeover"], true);
                    match reply {
                        AttachReply::LegacyConflict => {
                            let frames = bridge.legacy_event_to_api(&json!({
                                "type": "error", "id": subscribe["id"],
                                "message": CONFLICT, "retry_after_secs": 1,
                            }));
                            assert_eq!(frames.len(), 1);
                            assert_eq!(frames[0].reply_to, Some(frame.id));
                            write_frame(&mut server, &frames[0]).unwrap();
                            continue;
                        }
                        AttachReply::Accepted => ApiEvent::Attached {
                            session: super::remote_hosts::info(SESSION),
                            pending_ask_ids: None,
                        },
                        AttachReply::InvalidRequest => ApiEvent::Error {
                            code: ErrorCode::InvalidRequest,
                            message: "session attach is not allowed".into(),
                        },
                    }
                }
                ApiRequest::ListSessions { .. } => ApiEvent::Sessions {
                    sessions: vec![],
                    workers: Default::default(),
                },
                ApiRequest::PeekSession { .. } => ApiEvent::History {
                    session_id: SESSION.into(),
                    messages: vec![
                        serde_json::from_value(json!({"role":"user", "content":"saved"})).unwrap(),
                    ],
                    images: vec![],
                },
                ApiRequest::GetHistory { .. } => ApiEvent::History {
                    session_id: SESSION.into(),
                    messages: vec![],
                    images: vec![],
                },
                _ => ApiEvent::Ok,
            };
            if write_frame(&mut server, &ServerFrame::reply(frame.id, response)).is_err() {
                break;
            }
            if matches!(frame.request, ApiRequest::SendMessage { .. }) {
                let _ = write_frame(
                    &mut server,
                    &ServerFrame::event(ApiEvent::MessageAccepted {
                        session_id: SESSION.into(),
                    }),
                );
            }
        }
    });
    let client = JcodeClient::connect_with(
        Box::new(SocketTransport(client)),
        ConnectOptions {
            ensure_runtime: false,
            request_timeout: Some(Duration::from_secs(2)),
            ..Default::default()
        },
    )
    .unwrap();
    (client, shutdown)
}

fn work_id() -> String {
    remote::namespace("paired:aabbccddeeff00112233445566778899", SESSION)
}

fn send(commands: &Sender<SessionCommand>, content: &str) {
    commands
        .send(SessionCommand::Send {
            client_id: None,
            content: content.into(),
            images: vec![],
            attachments: vec![],
            resume_cache_pause: false,
        })
        .unwrap();
}

#[test]
fn work_tool_output_keeps_each_calls_prefix_before_the_final_frame() {
    let (commands, rx) = channel();
    let (tx, updates) = update_channel();
    let (initial, mut socket) = connect(AttachReply::Accepted, channel().0);
    initial.attach_session(SESSION).unwrap();
    let worker = std::thread::spawn(move || {
        session_worker_with_connector(work_id(), rx, tx, Some(initial), |_| panic!("reconnected"));
    });
    send(&commands, "load two skills");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut results = Vec::new();
    while results.len() < 2 && Instant::now() < deadline {
        let Ok(Update::Event { event, .. }) = updates.try_recv() else {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        };
        match event {
            ApiEvent::MessageAccepted { .. } => {
                let mut emit =
                    |event| write_frame(&mut socket, &ServerFrame::event(event)).unwrap();
                for (session, call, part) in [
                    (SESSION, "a", "начало "),
                    ("another", "a", "not ours"),
                    (SESSION, "b", "second "),
                    (SESSION, "a", "середина "),
                ] {
                    emit(ApiEvent::ToolOutputDelta {
                        session_id: session.into(),
                        call_id: call.into(),
                        delta: part.into(),
                    });
                }
                for (id, tail) in [("b", "end"), ("a", "конец")] {
                    emit(ApiEvent::ToolDone {
                        session_id: SESSION.into(),
                        call_id: id.into(),
                        name: "skill_manage".into(),
                        output: tail.into(),
                        error: None,
                        codemode: None,
                        ask: None,
                        memory: None,
                    });
                }
            }
            ApiEvent::ToolDone {
                session_id, output, ..
            } => {
                assert_eq!(session_id, work_id());
                results.push(output);
            }
            _ => {}
        }
    }
    let _ = commands.send(SessionCommand::Stop);
    worker.join().unwrap();
    assert_eq!(results, ["second end", "начало середина конец"]);
}

#[test]
fn work_resume_recovers_from_legacy_conflict_without_replaying_prompt() {
    let ui_id = work_id();
    let worker_id = ui_id.clone();
    let (commands, rx) = channel();
    let (tx, updates) = update_channel();
    let (observed, requests) = channel();
    let (initial, shutdown) = connect(AttachReply::Accepted, observed.clone());
    initial.attach_session(SESSION).unwrap();
    let worker = std::thread::spawn(move || {
        let mut replies = [AttachReply::LegacyConflict, AttachReply::Accepted].into_iter();
        session_worker_with_connector(worker_id, rx, tx, Some(initial), |_| {
            Ok(connect(replies.next().expect("one retry"), observed.clone()).0)
        });
    });
    send(&commands, "accepted before disconnect");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut attaching = false;
    let mut accepted = 0;
    while Instant::now() < deadline && accepted < 2 {
        match updates.try_recv() {
            Ok(Update::SessionAttaching { session_id }) => {
                assert_eq!(session_id, ui_id);
                assert!(!attaching, "one attaching update per retry episode");
                attaching = true;
                send(&commands, "queued during retry");
            }
            Ok(Update::Event {
                session_id,
                event: ApiEvent::MessageAccepted { .. },
            }) => {
                assert_eq!(session_id, ui_id);
                accepted += 1;
                if accepted == 1 {
                    shutdown.shutdown(Shutdown::Both).unwrap();
                }
            }
            Ok(Update::SessionGone { .. }) => {
                panic!("the bridge said the session was live, not gone")
            }
            Ok(Update::SessionLost { reason, .. })
                if reason == "runtime connection closed; reconnecting" => {}
            Ok(Update::SessionLost { reason, .. }) => panic!("unexpected lost update: {reason}"),
            Ok(_) | Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    let _ = commands.send(SessionCommand::Stop);
    worker.join().unwrap();
    assert!(attaching);
    assert_eq!(
        accepted, 2,
        "same session must recover and accept the pending prompt"
    );
    let requests: Vec<_> = requests.try_iter().collect();
    let attempts: Vec<_> = requests
        .iter()
        .filter_map(|(at, req)| matches!(req, ApiRequest::AttachSession { .. }).then_some(*at))
        .collect();
    assert_eq!(attempts.len(), 3);
    assert!(attempts[2] - attempts[1] >= Duration::from_secs(1));
    assert!(
        !requests
            .iter()
            .any(|(_, req)| matches!(req, ApiRequest::ListSessions { .. }))
    );
    let sends: Vec<_> = requests
        .iter()
        .filter_map(|(_, req)| match req {
            ApiRequest::SendMessage {
                session_id,
                content,
                ..
            } => Some((session_id.as_str(), content.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(
        sends,
        [
            (SESSION, "accepted before disconnect"),
            (SESSION, "queued during retry")
        ]
    );
}

#[test]
fn work_resume_keeps_waiting_after_persistent_conflict_until_panel_closes() {
    let (commands, rx) = channel();
    let (tx, updates) = update_channel();
    let (observed, requests) = channel();
    let ui_id = work_id();
    let worker = std::thread::spawn(move || {
        session_worker_with_connector(ui_id, rx, tx, None, |_| {
            Ok(connect(AttachReply::LegacyConflict, observed.clone()).0)
        });
    });
    let mut attempts = Vec::new();
    let mut peeks = 0;
    while attempts.len() < 4 {
        let (at, request) = requests.recv_timeout(Duration::from_secs(8)).unwrap();
        match request {
            ApiRequest::AttachSession { .. } => attempts.push(at),
            ApiRequest::PeekSession { session_id, .. } => {
                assert_eq!(session_id, SESSION);
                peeks += 1;
            }
            other => panic!("unexpected request during conflict: {other:?}"),
        }
    }
    send(&commands, "do not replay or lose this while reconnecting");
    assert!(
        matches!(
            requests.recv_timeout(Duration::from_millis(300)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ),
        "a persistent conflict must not kill the worker or bypass backoff"
    );
    drop(commands);
    worker.join().unwrap();
    assert_eq!(peeks, 1);
    for (pair, delay) in attempts.windows(2).zip([1, 2, 4]) {
        assert!(pair[1] - pair[0] >= Duration::from_secs(delay));
    }
    let mut previews = 0;
    for update in std::iter::from_fn(|| updates.try_recv().ok()) {
        match update {
            Update::SessionAttachPreview {
                session_id,
                messages,
            } => {
                assert_eq!(session_id, work_id());
                assert_eq!(messages[0].content, "saved");
                previews += 1;
            }
            Update::SessionGone { .. }
            | Update::SessionConnected { .. }
            | Update::SessionLost { .. } => {
                panic!("a conflict is neither a disconnect nor a successful resume")
            }
            _ => {}
        }
    }
    assert_eq!(previews, 1);
}

#[test]
fn work_resume_does_not_retry_revoked_auth_or_invalid_attach() {
    for auth_failure in [true, false] {
        let (_commands, rx) = channel();
        let (tx, updates) = update_channel();
        let (observed, _requests) = channel();
        let ui_id = work_id();
        let mut attempts = 0;
        session_worker_with_connector(ui_id.clone(), rx, tx, None, |_| {
            attempts += 1;
            assert_eq!(attempts, 1, "a permanent failure must not reconnect");
            if auth_failure {
                Err(jcode_sdk::Error::new(
                    jcode_sdk::ErrorKind::Paired(jcode_sdk::PairedFailure::Revoked),
                    "pairing token revoked",
                ))
            } else {
                Ok(connect(AttachReply::InvalidRequest, observed.clone()).0)
            }
        });
        assert_eq!(attempts, 1);
        let reason = if auth_failure {
            "pairing token revoked"
        } else {
            "session attach is not allowed"
        };
        assert!(std::iter::from_fn(|| updates.try_recv().ok()).any(|update| matches!(
            update, Update::SessionLost { session_id, reason: error } if session_id == ui_id && error.ends_with(reason)
        )));
    }
}
