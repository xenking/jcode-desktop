//! Exercise the real bridge command loop and SDK clients with socket pairs.
//! Only SSH authentication is substituted. The pool itself has separate tests.
use super::*;
use jcode_sdk::api::{ApiRequest, ClientFrame, ServerFrame, read_frame, write_frame};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

struct SocketTransport(UnixStream);
impl jcode_sdk::Transport for SocketTransport {
    fn shutdown_handle(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        let socket = self.0.try_clone().ok()?;
        Some(Arc::new(move || {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }))
    }

    fn split(
        self: Box<Self>,
    ) -> jcode_sdk::Result<(Box<dyn BufRead + Send>, Box<dyn Write + Send>)> {
        let writer = self.0.try_clone().unwrap();
        Ok((Box::new(BufReader::new(self.0)), Box::new(writer)))
    }
}

fn session(id: &str) -> SessionInfo {
    serde_json::from_value(serde_json::json!({
        "session_id": id, "working_dir": "/remote", "title": "test", "status": "idle"
    }))
    .unwrap()
}

struct Fixture {
    pool: transport::RemoteTransports,
    connections: Receiver<(String, usize, UnixStream)>,
    requests: Receiver<(usize, ApiRequest)>,
    closed: Receiver<usize>,
}

impl Fixture {
    fn new() -> Self {
        Self::with_queue(false)
    }

    fn with_queue(queue: bool) -> Self {
        let mut capabilities = vec!["runtime_commands"];
        if queue {
            capabilities.push("queued_prompts");
        }
        Self::with_capabilities(capabilities)
    }

    fn with_capabilities(capabilities: Vec<&'static str>) -> Self {
        Self::with_reported_accounts(capabilities, false)
    }

    fn with_reported_accounts(capabilities: Vec<&'static str>, report_accounts: bool) -> Self {
        let (connections_tx, connections) = channel();
        let (requests_tx, requests) = channel();
        let (closed_tx, closed) = channel();
        let count = AtomicUsize::new(0);
        let pool = transport::RemoteTransports::testing(move |host| {
            let index = count.fetch_add(1, Ordering::SeqCst);
            let (socket, server) = UnixStream::pair().unwrap();
            let connections = connections_tx.clone();
            let host = host.to_owned();
            let requests = requests_tx.clone();
            let closed = closed_tx.clone();
            let capabilities = capabilities.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(server.try_clone().unwrap());
                let mut writer = server;
                let mut classified = false;
                let mut report = false;
                while let Ok(frame) = read_frame::<_, ClientFrame>(&mut reader) {
                    if !classified
                        && !matches!(frame.request, ApiRequest::Hello { .. } | ApiRequest::Ping)
                    {
                        classified = true;
                        report = report_accounts
                            || !matches!(frame.request, ApiRequest::GetAccountUsage);
                        if report {
                            let _ = connections.send((
                                host.clone(),
                                index,
                                writer.try_clone().unwrap(),
                            ));
                        }
                    }
                    let event = match &frame.request {
                        ApiRequest::Hello { .. } => ApiEvent::HelloOk {
                            runtime_identity: None,
                            version: jcode_sdk::api::API_VERSION_MAJOR,
                            server: "pool-integration-test".into(),
                            capabilities: capabilities.iter().map(|cap| (*cap).into()).collect(),
                        },
                        ApiRequest::Ping => ApiEvent::Pong,
                        ApiRequest::ListDraftModels => ApiEvent::DraftModels {
                            current: Some(format!("{host}-default")),
                            routes: vec![jcode_sdk::ModelRouteInfo {
                                model: format!("{host}-default"),
                                provider: "openai".into(),
                                api_method: format!("openai-oauth@{host}"),
                                available: true,
                                detail: String::new(),
                                speed_options: vec![],
                                reasoning_efforts: None,
                                usage: None,
                                account: Some(format!("openai:{host}")),
                                icon: None,
                            }],
                        },
                        ApiRequest::GetAccountUsage => ApiEvent::AccountUsage {
                            anthropic: vec![jcode_sdk::api::AccountUsageSnapshot {
                                label: "work".into(),
                                email: None,
                                exhausted: false,
                                primary_label: None,
                                five_hour_ratio: Some(0.4),
                                five_hour_resets_at: None,
                                secondary_label: None,
                                seven_day_ratio: None,
                                seven_day_resets_at: None,
                                resets_at: None,
                                error: None,
                                additional_windows: vec![],
                                banked_resets: None,
                                banked_usable: None,
                                banked_cached_source: None,
                                banked_expires_at: None,
                                banked_next_at: None,
                            }],
                            openai: vec![],
                            providers: Some(vec![]),
                        },
                        ApiRequest::CreateSession { .. } => ApiEvent::Attached {
                            pending_ask_ids: None,
                            session: session(&format!("created-{index}")),
                        },
                        ApiRequest::AttachSession { session_id } => ApiEvent::Attached {
                            pending_ask_ids: None,
                            session: session(session_id),
                        },
                        ApiRequest::GetHistory { session_id } => ApiEvent::History {
                            session_id: session_id.clone(),
                            messages: vec![],
                            images: vec![],
                        },
                        ApiRequest::GetQueuedPrompts { session_id } => ApiEvent::QueuedPrompts {
                            session_id: session_id.clone(),
                            prompts: vec![],
                        },
                        ApiRequest::GetRuntimeInfo { session_id } => ApiEvent::RuntimeInfo {
                            speed_mode: Default::default(),
                            speed_options: Vec::new(),
                            session_id: session_id.clone(),
                            provider: None,
                            model: None,
                            routes: vec![],
                            reasoning_effort: None,
                            auth_method: None,
                            account_label: None,
                            account_masked_email: None,
                        },
                        ApiRequest::RuntimeCommand {
                            session_id,
                            command,
                            ..
                        } => ApiEvent::RuntimeCommandResult {
                            session_id: session_id.clone(),
                            command: *command,
                            data: serde_json::json!({"connection": index}),
                            message: "Remote result".into(),
                        },
                        ApiRequest::ForkSession { .. } => ApiEvent::SessionForked {
                            session: session(&format!("fork-{index}")),
                        },
                        ApiRequest::ListSideQuestions { parent_session_id } => {
                            ApiEvent::SideQuestions {
                                topics: vec![serde_json::from_value(serde_json::json!({
                                "session_id": "btw-a", "parent_session_id": parent_session_id,
                                "created_at_ms": 3, "message_start": 42,
                                "context": { "model": "side-model", "reasoning_effort": "high" }
                            })).unwrap()],
                            }
                        }
                        ApiRequest::GetSideQuestionHistory { session_id } => ApiEvent::History {
                            session_id: session_id.clone(),
                            messages: serde_json::from_value(serde_json::json!([
                                {"role":"user","content":"Topic A"},
                                {"role":"assistant","content":"Saved answer A"},
                            ]))
                            .unwrap(),
                            images: vec![],
                        },
                        _ => ApiEvent::Ok,
                    };
                    if report
                        && !matches!(frame.request, ApiRequest::Hello { .. } | ApiRequest::Ping)
                    {
                        let _ = requests.send((index, frame.request));
                    }
                    if write_frame(&mut writer, &ServerFrame::reply(frame.id, event)).is_err() {
                        break;
                    }
                }
                if report {
                    let _ = closed.send(index);
                }
            });
            JcodeClient::connect_with(
                Box::new(SocketTransport(socket)),
                ConnectOptions {
                    ensure_runtime: false,
                    request_timeout: Some(Duration::from_secs(1)),
                    ..Default::default()
                },
            )
        });
        Self {
            pool,
            connections,
            requests,
            closed,
        }
    }
}

fn bridge_loop(
    pool: transport::RemoteTransports,
) -> (Sender<Command>, UpdateReceiver, std::thread::JoinHandle<()>) {
    let (commands, rx) = channel();
    let (updates, updates_rx) = update_channel();
    let internal = commands.clone();
    let handle = std::thread::spawn(move || run_with_transports(updates, rx, internal, pool));
    (commands, updates_rx, handle)
}

fn until(updates: &UpdateReceiver, predicate: impl Fn(&Update) -> bool) -> Update {
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        assert!(Instant::now() < deadline, "bridge update deadline");
        if let Ok(update) = updates.try_recv() {
            if predicate(&update) {
                return update;
            }
        } else {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn remote_draft_catalog_reads_the_destination_without_attaching_a_session() {
    for capabilities in [vec!["draft_model_catalog"], vec![]] {
        let supported = !capabilities.is_empty();
        let fixture = Fixture::with_capabilities(capabilities);
        let (commands, updates, bridge) = bridge_loop(fixture.pool);
        let request_id = "startup://draft/remote/work/1";
        commands
            .send(Command::LoadRemoteDraftModels {
                request_id: request_id.into(),
            })
            .unwrap();
        let update = until(&updates, |update| {
            matches!(update, Update::RemoteDraftModels { .. })
        });
        let Update::RemoteDraftModels {
            request_id: id,
            result,
        } = update
        else {
            unreachable!()
        };
        assert_eq!(id, request_id);
        let catalog = result.unwrap();
        if supported {
            let (host, index, _server) = fixture
                .connections
                .recv_timeout(Duration::from_secs(3))
                .unwrap();
            assert_eq!(host, "work");
            let (request_index, request) = fixture
                .requests
                .recv_timeout(Duration::from_secs(3))
                .unwrap();
            assert_eq!(request_index, index);
            assert!(matches!(request, ApiRequest::ListDraftModels));
            assert_eq!(catalog.current.as_deref(), Some("work-default"));
            assert_eq!(catalog.routes[0].account.as_deref(), Some("openai:work"));
        } else {
            assert!(catalog.current.is_none() && catalog.routes.is_empty());
        }
        assert!(fixture.requests.try_recv().is_err());
        commands.send(Command::Shutdown).unwrap();
        bridge.join().unwrap();
    }
}

#[test]
fn ssh_and_cloud_accounts_use_read_only_remote_connections() {
    let fixture = Fixture::with_reported_accounts(vec!["runtime_commands"], true);
    let (commands, updates, bridge) = bridge_loop(fixture.pool);
    for host in ["example-ssh", "cloud:ai-core"] {
        commands
            .send(Command::AttachMachine {
                host: Some(host.into()),
            })
            .unwrap();
        commands
            .send(Command::AttachMachine {
                host: Some(host.into()),
            })
            .unwrap();
        let (connected_host, index, _server) = fixture
            .connections
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        assert_eq!(connected_host, host);
        let (request_index, request) = fixture
            .requests
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        assert_eq!(request_index, index);
        assert!(matches!(request, ApiRequest::GetAccountUsage));
        let update = until(
            &updates,
            |update| matches!(update, Update::MachineAccounts { host: found, accounts: Some(_) } if found == host),
        );
        let Update::MachineAccounts {
            accounts: Some(accounts),
            ..
        } = update
        else {
            unreachable!();
        };
        assert_eq!(
            accounts[0].usage_reports[0].account_label.as_deref(),
            Some("work")
        );
        assert_eq!(accounts[0].usage_reports[0].limits[0].usage_percent, 40.0);
    }
    assert!(
        fixture
            .connections
            .recv_timeout(Duration::from_millis(200))
            .is_err()
    );
    assert!(fixture.requests.try_recv().is_err());
    commands.send(Command::Shutdown).unwrap();
    bridge.join().unwrap();
}

#[test]
fn watching_a_remote_session_loads_its_accounts() {
    let fixture = Fixture::new();
    let (commands, updates, bridge) = bridge_loop(fixture.pool);
    for host in ["example-ssh", "cloud:ai-core"] {
        commands
            .send(Command::Watch {
                session_id: remote::remote_session_id(host, "session"),
            })
            .unwrap();
        let update = until(
            &updates,
            |update| matches!(update, Update::MachineAccounts { host: found, accounts: Some(_) } if found == host),
        );
        let Update::MachineAccounts {
            accounts: Some(accounts),
            ..
        } = update
        else {
            unreachable!();
        };
        assert_eq!(
            accounts[0].usage_reports[0].account_label.as_deref(),
            Some("work")
        );
    }
    commands.send(Command::Shutdown).unwrap();
    bridge.join().unwrap();
}

#[test]
fn queue_capability_precedes_connected_and_history() {
    let fixture = Fixture::with_queue(true);
    let (commands, updates, bridge) = bridge_loop(fixture.pool);
    commands
        .send(Command::CreateRemoteSession {
            host: "queue-host".into(),
            working_dir: None,
            request_id: Some("draft".into()),
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut capability = false;
    let mut connected = false;
    while !connected {
        assert!(Instant::now() < deadline, "connection deadline");
        match updates.try_recv() {
            Ok(Update::Event {
                event: ApiEvent::QueuedPrompts { .. },
                ..
            }) => capability = true,
            Ok(Update::SessionConnected { .. }) => {
                assert!(
                    capability,
                    "queue capability must precede connection readiness"
                );
                connected = true;
            }
            Ok(Update::History { .. }) => {
                assert!(capability, "queue capability must precede history")
            }
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    commands.send(Command::Shutdown).unwrap();
    bridge.join().unwrap();
}

#[test]
fn two_remote_creates_keep_request_correlation_and_adopt_without_extra_connections() {
    let fixture = Fixture::new();
    let (commands, updates, bridge) = bridge_loop(fixture.pool);
    for request in ["draft-one", "draft-two"] {
        commands
            .send(Command::CreateRemoteSession {
                host: "same-host".into(),
                working_dir: None,
                request_id: Some(request.into()),
            })
            .unwrap();
    }
    let mut created = std::collections::HashMap::new();
    let mut connected = HashSet::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    while created.len() < 2 || connected.len() < 2 {
        assert!(Instant::now() < deadline, "both creates must be adopted");
        match updates.try_recv() {
            Ok(Update::SessionCreated {
                session,
                request_id,
            }) => {
                created.insert(request_id.unwrap(), session.session_id);
            }
            Ok(Update::SessionConnected { session_id }) => {
                connected.insert(session_id);
            }
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    assert!(created.contains_key("draft-one"));
    assert!(created.contains_key("draft-two"));
    assert_ne!(created["draft-one"], created["draft-two"]);
    assert!(created.values().all(|id| connected.contains(id)));
    let mut sockets = Vec::new();
    for _ in 0..2 {
        let (host, index, socket) = fixture
            .connections
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        assert_eq!(host, "same-host");
        assert!(connected.contains(&remote::namespace(&host, &format!("created-{index}"))));
        sockets.push(socket);
    }
    assert!(
        fixture.connections.try_recv().is_err(),
        "adoption never opens another API client"
    );
    commands.send(Command::Shutdown).unwrap();
    bridge.join().unwrap();
    let creates = fixture
        .requests
        .try_iter()
        .filter(|(_, request)| matches!(request, ApiRequest::CreateSession { .. }))
        .count();
    assert_eq!(creates, 2, "one create on each independent API connection");
    drop(sockets);
}

#[test]
fn fork_prompt_adopts_same_host_child_and_preserves_parent() {
    let fixture = Fixture::new();
    let (commands, updates, bridge) = bridge_loop(fixture.pool);
    let parent_id = remote::namespace("fork-host", "parent");
    commands
        .send(Command::Watch {
            session_id: parent_id.clone(),
        })
        .unwrap();
    let (host, parent_index, parent_socket) = fixture
        .connections
        .recv_timeout(Duration::from_secs(3))
        .unwrap();
    assert_eq!(host, "fork-host");
    until(
        &updates,
        |update| matches!(update, Update::SessionConnected { session_id } if session_id == &parent_id),
    );
    commands
        .send(Command::ForkWithPrompt {
            session_id: parent_id.clone(),
            prompt: "child-only question".into(),
        })
        .unwrap();
    let (child_host, child_index, child_socket) = fixture
        .connections
        .recv_timeout(Duration::from_secs(3))
        .unwrap();
    assert_eq!(child_host, "fork-host");
    assert_ne!(parent_index, child_index);
    let child_native = format!("fork-{parent_index}");
    let child_id = remote::namespace("fork-host", &child_native);
    let forked = until(
        &updates,
        |update| matches!(update, Update::SessionForked { session, .. } if session.session_id == child_id),
    );
    assert!(
        matches!(&forked, Update::SessionForked { prompt: Some(prompt), .. } if prompt == "child-only question"),
        "the fork update carries the prompt the panel must echo"
    );
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        assert!(Instant::now() < deadline, "child prompt was not submitted");
        let (index, request) = fixture
            .requests
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        if let ApiRequest::SendMessage {
            session_id,
            content,
            ..
        } = request
        {
            assert_eq!(index, child_index);
            assert_eq!(session_id, child_native);
            assert_eq!(content, "child-only question");
            break;
        }
    }
    commands
        .send(Command::Watch {
            session_id: child_id,
        })
        .unwrap();
    commands
        .send(Command::SetModel {
            session_id: parent_id,
            model: "parent-still-attached".into(),
        })
        .unwrap();
    loop {
        let (index, request) = fixture
            .requests
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        if let ApiRequest::SetModel { session_id, model } = request {
            assert_eq!(index, parent_index);
            assert_eq!(session_id, "parent");
            assert_eq!(model, "parent-still-attached");
            break;
        }
    }
    assert!(
        fixture.connections.try_recv().is_err(),
        "UI Watch must reuse adopted child"
    );
    commands.send(Command::Shutdown).unwrap();
    bridge.join().unwrap();
    drop((parent_socket, child_socket));
}

#[test]
fn side_question_history_on_an_older_bridge_never_falls_back_to_the_catalog() {
    let fixture = Fixture::new();
    let (commands, updates, bridge) = bridge_loop(fixture.pool);
    let parent_session_id = remote::namespace("older-bridge", "parent");
    commands
        .send(Command::ListSideQuestions {
            parent_session_id: parent_session_id.clone(),
            request_id: 17,
        })
        .unwrap();
    let received = until(&updates, |update| {
        matches!(update, Update::SideQuestionHistory { request_id: 17, .. })
    });
    assert!(matches!(received, Update::SideQuestionHistory {
        parent_session_id: parent, result: Err(error), ..
    } if parent == parent_session_id && error.contains("requires an updated runtime and bridge")));
    assert!(
        fixture.requests.try_recv().is_err(),
        "must not list, attach or send"
    );
    commands.send(Command::Shutdown).unwrap();
    bridge.join().unwrap();
}

#[test]
fn side_question_history_reads_an_unattached_child_then_continues_the_same_id() {
    let fixture = Fixture::with_capabilities(vec![jcode_sdk::SIDE_QUESTIONS_CAPABILITY]);
    let (commands, updates, bridge) = bridge_loop(fixture.pool);
    let parent = remote::namespace("btw-host", "parent");
    let child = remote::namespace("btw-host", "btw-a");
    commands
        .send(Command::ListSideQuestions {
            parent_session_id: parent.clone(),
            request_id: 1,
        })
        .unwrap();
    assert!(
        matches!(until(&updates, |update| matches!(update, Update::SideQuestionHistory { .. })),
        Update::SideQuestionHistory { result: Ok(topics), .. }
            if topics.len() == 1 && topics[0].session_id == child && topics[0].question == "Topic A")
    );
    commands
        .send(Command::OpenSideQuestion {
            parent_session_id: parent,
            session_id: child.clone(),
            request_id: 2,
        })
        .unwrap();
    assert!(
        matches!(until(&updates, |update| matches!(update, Update::SideQuestionOpened { .. })),
        Update::SideQuestionOpened { result: Ok(thread), .. }
            if thread.session.session_id == child && thread.turns.len() == 1
                && thread.turns[0].answer == "Saved answer A"
                && thread.session.context.as_ref().is_some_and(|c|
                    c.model.as_deref() == Some("side-model") && c.reasoning_effort.as_deref() == Some("high")))
    );
    let reads: Vec<_> = fixture
        .requests
        .try_iter()
        .map(|(_, request)| request)
        .collect();
    assert!(
        reads.iter().all(|request| matches!(request,
            ApiRequest::ListSideQuestions { parent_session_id } if parent_session_id == "parent"
        ) || matches!(request,
            ApiRequest::GetSideQuestionHistory { session_id } if session_id == "btw-a"
        )),
        "reading an existing topic must not attach or send: {reads:?}"
    );
    assert!(
        reads
            .iter()
            .any(|request| matches!(request, ApiRequest::GetSideQuestionHistory { .. }))
    );
    commands
        .send(Command::ContinueSideQuestion {
            session_id: child,
            question: "Continue A".into(),
        })
        .unwrap();
    let mut attached = false;
    loop {
        match fixture
            .requests
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .1
        {
            ApiRequest::AttachSession { session_id } => {
                assert_eq!(session_id, "btw-a");
                attached = true;
            }
            ApiRequest::SendMessage {
                session_id,
                content,
                ..
            } => {
                assert!(attached);
                assert_eq!(
                    (session_id.as_str(), content.as_str()),
                    ("btw-a", "Continue A")
                );
                break;
            }
            ApiRequest::ForkSession { .. }
            | ApiRequest::ForkSideQuestion { .. }
            | ApiRequest::ArchiveSession { .. } => panic!("follow-up must not fork or archive"),
            _ => {}
        }
    }
    commands.send(Command::Shutdown).unwrap();
    bridge.join().unwrap();
}

#[test]
fn side_question_answers_in_a_hidden_fork_and_leaves_the_parent_alone() {
    for status in ["idle", "running_tools"] {
        assert_side_question_reaches_hidden_fork(status);
    }
}

fn assert_side_question_reaches_hidden_fork(status: &str) {
    let fixture = Fixture::with_capabilities(vec!["runtime_commands", "queued_model_switch_v1"]);
    let (commands, updates, bridge) = bridge_loop(fixture.pool);
    let parent_id = remote::namespace("btw-host", "parent");
    commands
        .send(Command::Watch {
            session_id: parent_id.clone(),
        })
        .unwrap();
    let (host, parent_index, mut parent_socket) = fixture
        .connections
        .recv_timeout(Duration::from_secs(3))
        .unwrap();
    assert_eq!(host, "btw-host");
    until(
        &updates,
        |update| matches!(update, Update::SessionConnected { session_id } if session_id == &parent_id),
    );
    write_frame(
        &mut parent_socket,
        &ServerFrame::event(ApiEvent::SessionStatus {
            session_id: "parent".into(),
            status: status.into(),
            pending_soft_interrupts: None,
        }),
    )
    .unwrap();
    until(&updates, |update| {
        matches!(update,
            Update::Event { session_id, event: ApiEvent::SessionStatus { status: observed, .. }, .. }
                if session_id == &parent_id && observed == status
        )
    });
    commands
        .send(Command::SideQuestion {
            session_id: parent_id.clone(),
            question: "why is the retry gone?".into(),
            images: vec![("image/png".into(), "cG5n".into())],
        })
        .unwrap();
    let (child_host, child_index, child_socket) = fixture
        .connections
        .recv_timeout(Duration::from_secs(3))
        .unwrap();
    assert_eq!(child_host, "btw-host");
    assert_ne!(parent_index, child_index);
    // The daemon names the fork after the connection that asked for it.
    let child_native = format!("fork-{parent_index}");
    let child_id = remote::namespace("btw-host", &child_native);
    until(&updates, |update| {
        matches!(
            update,
            Update::SideQuestionStarted { parent_session_id, session, question }
                if parent_session_id == &parent_id
                    && session.session_id == child_id
                    && question == "why is the retry gone?"
        )
    });
    // The child is archived so an unpromoted side question stays out of the
    // session list, and the question carries its steering as a hidden reminder.
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut archived = false;
    let mut submitted = false;
    while !(archived && submitted) {
        assert!(
            Instant::now() < deadline,
            "side question was not archived and submitted"
        );
        let (index, request) = fixture
            .requests
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        match request {
            ApiRequest::ArchiveSession { session_id } => {
                assert_eq!(index, child_index);
                assert_eq!(session_id, child_native);
                archived = true;
            }
            ApiRequest::SendMessage {
                session_id,
                content,
                system_reminder,
                images,
                ..
            } => {
                assert_eq!(index, child_index);
                assert_eq!(session_id, child_native);
                assert_eq!(content, "why is the retry gone?");
                assert_eq!(images, vec![("image/png".into(), "cG5n".into())]);
                assert_eq!(system_reminder.as_deref(), Some(SIDE_QUESTION_REMINDER));
                submitted = true;
            }
            _ => continue,
        }
    }
    // The source conversation never receives the side question.
    commands
        .send(Command::SetModel {
            session_id: parent_id,
            model: "parent-still-attached".into(),
        })
        .unwrap();
    loop {
        let (index, request) = fixture
            .requests
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        if let ApiRequest::SendMessage { content, .. } = &request {
            assert_ne!(
                content, "why is the retry gone?",
                "the parent stays untouched"
            );
        }
        if let ApiRequest::SetModel { session_id, model } = request {
            assert_eq!(index, parent_index);
            assert_eq!(session_id, "parent");
            assert_eq!(model, "parent-still-attached");
            break;
        }
    }
    // Dismissing drops the child connection without deleting the archived fork.
    commands
        .send(Command::DismissSideQuestion {
            session_id: child_id,
        })
        .unwrap();
    assert_eq!(
        fixture.closed.recv_timeout(Duration::from_secs(3)).unwrap(),
        child_index
    );
    commands.send(Command::Shutdown).unwrap();
    bridge.join().unwrap();
    drop((parent_socket, child_socket));
}

#[test]
fn every_remote_worker_spawn_path_and_adopted_reconnect_uses_run_pool() {
    let fixture = Fixture::new();
    let (commands, updates, bridge) = bridge_loop(fixture.pool);
    let id = |suffix: &str| remote::namespace("same-host", suffix);
    let commands_to_spawn = [
        Command::Watch {
            session_id: id("watch"),
        },
        Command::Send {
            client_id: None,
            session_id: id("send"),
            content: "hello".into(),
            images: vec![],
            attachments: vec![],
        },
        Command::SetModel {
            session_id: id("model"),
            model: "model".into(),
        },
        Command::RefreshRuntime {
            session_id: id("runtime"),
        },
        Command::RuntimeCommand {
            session_id: id("runtime-command"),
            command: jcode_sdk::api::RuntimeCommand::Info,
            args: vec![],
        },
        Command::SessionOperation {
            session_id: id("operation"),
            operation: SessionOperation::Clear,
        },
        Command::Fork {
            session_id: id("fork"),
        },
    ];
    let mut sockets = Vec::new();
    let mut live_connections = HashSet::new();
    let mut busy_connection = None;
    for (position, command) in commands_to_spawn.into_iter().enumerate() {
        commands.send(command).unwrap();
        let (host, index, socket) = fixture
            .connections
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        assert_eq!(host, "same-host");
        live_connections.insert(index);
        if position == 1 {
            busy_connection = Some(index);
        }
        sockets.push(socket);
    }
    until(&updates, |update| {
        matches!(update, Update::Event { session_id, event: ApiEvent::RuntimeCommandResult { session_id: inner, message, .. } }
        if session_id == &id("runtime-command") && inner == session_id && message == "Remote result")
    });
    commands
        .send(Command::CreateRemoteSession {
            host: "same-host".into(),
            working_dir: None,
            request_id: Some("adopted-draft".into()),
        })
        .unwrap();
    let (_, original_index, original) = fixture
        .connections
        .recv_timeout(Duration::from_secs(3))
        .unwrap();
    let Update::SessionCreated {
        session,
        request_id,
    } = until(&updates, |update| {
        matches!(update, Update::SessionCreated { .. })
    })
    else {
        unreachable!()
    };
    assert_eq!(request_id.as_deref(), Some("adopted-draft"));
    assert_eq!(session.session_id, id(&format!("created-{original_index}")));
    until(
        &updates,
        |update| matches!(update, Update::SessionConnected { session_id } if session_id == &session.session_id),
    );
    assert!(
        fixture.connections.try_recv().is_err(),
        "adoption must not reconnect"
    );
    original.shutdown(std::net::Shutdown::Both).unwrap();
    let (host, replacement_index, replacement) = fixture
        .connections
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    assert_eq!(host, "same-host");
    assert_ne!(original_index, replacement_index);
    live_connections.insert(replacement_index);
    until(
        &updates,
        |update| matches!(update, Update::SessionConnected { session_id } if session_id == &session.session_id),
    );
    commands.send(Command::Shutdown).unwrap();
    bridge.join().unwrap();
    let mut attached_replacement = false;
    let mut created_count = 0;
    // Busy workers intentionally preserve crash recovery instead of detaching.
    // Shutdown must still close all seven API clients, including the busy one.
    let mut detached = HashSet::new();
    let deadline = Instant::now() + Duration::from_secs(4);
    while detached.len() < 6 && Instant::now() < deadline {
        if let Ok((index, request)) = fixture.requests.recv_timeout(Duration::from_millis(50)) {
            match request {
                ApiRequest::CreateSession { .. } => created_count += 1,
                ApiRequest::AttachSession { session_id } if index == replacement_index => {
                    assert_eq!(session_id, format!("created-{original_index}"));
                    attached_replacement = true;
                }
                ApiRequest::DetachSession { .. } => {
                    detached.insert(index);
                }
                _ => {}
            }
        }
    }
    assert!(attached_replacement);
    assert_eq!(
        created_count, 1,
        "adopted reconnect must attach, never create"
    );
    assert_eq!(detached.len(), 6, "only idle workers explicitly detach");
    assert!(!detached.contains(&busy_connection.unwrap()));
    let mut closed = HashSet::new();
    while !live_connections.is_subset(&closed) && Instant::now() < deadline {
        if let Ok(index) = fixture.closed.recv_timeout(Duration::from_millis(50)) {
            closed.insert(index);
        }
    }
    assert!(
        live_connections.is_subset(&closed),
        "shutdown closes every worker API connection: live={live_connections:?}, closed={closed:?}"
    );
    drop((sockets, replacement));
}
