//! Submission regressions use the real session worker and SDK over socket pairs.

use super::*;
use jcode_sdk::api::ErrorCode;

fn busy_error() -> ApiEvent {
    ApiEvent::Error {
        code: ErrorCode::Internal,
        message: "Already processing a message".into(),
    }
}

#[test]
fn busy_recovery_retains_images_and_never_replays_twice() {
    let images = vec![("image/png".into(), "original image bytes".into())];
    let attachments = vec![jcode_sdk::api::Attachment::PastedText {
        text: "original snippet".into(),
        anchor: None,
    }];
    let mut unaccepted = VecDeque::from([SessionCommand::Send {
        client_id: None,
        resume_cache_pause: false,
        content: "look at this".into(),
        images: images.clone(),
        attachments: attachments.clone(),
    }]);
    let mut pending = VecDeque::from([SessionCommand::Cancel]);
    assert!(recover_async_busy(
        &busy_error(),
        &mut unaccepted,
        &mut pending
    ));
    assert!(!recover_async_busy(
        &busy_error(),
        &mut unaccepted,
        &mut pending
    ));
    assert!(
        matches!(pending.pop_front(), Some(SessionCommand::Send { content, images: actual, attachments: actual_attachments, resume_cache_pause: false, .. })
        if content == "look at this" && actual == images && actual_attachments == attachments)
    );
    assert!(matches!(pending.pop_front(), Some(SessionCommand::Cancel)));
}

#[test]
fn ordinary_errors_do_not_trigger_busy_recovery() {
    let mut unaccepted = VecDeque::from([SessionCommand::Send {
        client_id: None,
        resume_cache_pause: false,
        content: "prompt".into(),
        images: vec![],
        attachments: vec![],
    }]);
    let mut pending = VecDeque::new();
    let event = ApiEvent::Error {
        code: ErrorCode::Internal,
        message: "provider rejected image".into(),
    };
    assert!(!recover_async_busy(&event, &mut unaccepted, &mut pending));
    assert_eq!(unaccepted.len(), 1);
    assert!(pending.is_empty());
}

#[cfg(unix)]
mod socket_tests {
    use super::*;
    include!("recovery.rs");
    use jcode_sdk::api::{ApiRequest, ClientFrame, ServerFrame, read_frame, write_frame};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;
    use std::time::Instant;

    struct Transport(UnixStream);
    impl jcode_sdk::Transport for Transport {
        fn split(
            self: Box<Self>,
        ) -> jcode_sdk::Result<(Box<dyn BufRead + Send>, Box<dyn Write + Send>)> {
            let writer = self.0.try_clone().unwrap();
            Ok((Box::new(BufReader::new(self.0)), Box::new(writer)))
        }
    }

    struct Worker {
        commands: Sender<SessionCommand>,
        updates: UpdateReceiver,
        requests: Receiver<ApiRequest>,
        writer: Arc<Mutex<UnixStream>>,
        thread: Option<JoinHandle<()>>,
        attachment_id: u64,
        skill_request_times: Arc<Mutex<Vec<Instant>>>,
    }

    impl Worker {
        fn new(on_send: impl FnMut(&ApiRequest) -> Vec<ApiEvent> + Send + 'static) -> Self {
            Self::build(true, 1, on_send)
        }

        fn with_attachments(
            supports_attachments: bool,
            on_send: impl FnMut(&ApiRequest) -> Vec<ApiEvent> + Send + 'static,
        ) -> Self {
            Self::build(supports_attachments, 1, on_send)
        }

        /// The daemon refuses the first `skill_refusals` skills requests as busy.
        fn build(
            supports_attachments: bool,
            skill_refusals: usize,
            on_send: impl FnMut(&ApiRequest) -> Vec<ApiEvent> + Send + 'static,
        ) -> Self {
            let routes =
                serde_json::from_value(paired_work_catalog()["draft_routes"].clone()).unwrap();
            Self::with_catalog(supports_attachments, skill_refusals, routes, on_send)
        }

        fn with_catalog(
            supports_attachments: bool,
            skill_refusals: usize,
            draft_routes: Vec<jcode_sdk::ModelRouteInfo>,
            mut on_send: impl FnMut(&ApiRequest) -> Vec<ApiEvent> + Send + 'static,
        ) -> Self {
            let (client_socket, server_socket) = UnixStream::pair().unwrap();
            let mut reader = BufReader::new(server_socket.try_clone().unwrap());
            let writer = Arc::new(Mutex::new(server_socket));
            let server_writer = writer.clone();
            let (request_tx, requests) = channel();
            let skill_request_times = Arc::new(Mutex::new(Vec::new()));
            let times = skill_request_times.clone();
            std::thread::spawn(move || {
                let mut skill_requests = 0;
                while let Ok(frame) = read_frame::<_, ClientFrame>(&mut reader) {
                    let event = match &frame.request {
                        ApiRequest::RuntimeCommand {
                            command: jcode_sdk::api::RuntimeCommand::Cache,
                            ..
                        } => {
                            request_tx.send(frame.request.clone()).unwrap();
                            ApiEvent::Error {
                                code: jcode_sdk::api::ErrorCode::Internal,
                                message: "cache resume is not supported".into(),
                            }
                        }
                        ApiRequest::RuntimeCommand {
                            session_id,
                            command,
                            ..
                        } => {
                            skill_requests += 1;
                            times.lock().unwrap().push(Instant::now());
                            if skill_requests <= skill_refusals {
                                ApiEvent::Error {
                                    code: jcode_sdk::api::ErrorCode::Internal,
                                    message: "Session is busy. Retry this runtime command after the current turn.".into(),
                                }
                            } else {
                                ApiEvent::RuntimeCommandResult {
                                    session_id: session_id.clone(),
                                    command: *command,
                                    data: serde_json::json!({"skills": [], "pinned_skills": ["daemon"]}),
                                    message: String::new(),
                                }
                            }
                        }
                        ApiRequest::Hello { .. } => ApiEvent::HelloOk {
                            runtime_identity: None,
                            version: jcode_sdk::api::API_VERSION_MAJOR,
                            server: "submission-regression".into(),
                            capabilities: [
                                "queued_prompt_editing",
                                "queued_prompt_batch_interrupt_v1",
                                "skill_message_v1",
                                "draft_model_catalog",
                            ]
                            .into_iter()
                            .chain(
                                supports_attachments
                                    .then_some(jcode_sdk::api::FILE_ATTACHMENTS_CAPABILITY),
                            )
                            .map(str::to_owned)
                            .collect(),
                        },
                        ApiRequest::GetHistory { .. } => ApiEvent::History {
                            session_id: "s1".into(),
                            messages: vec![],
                            images: vec![],
                        },
                        // The shape a paired machine answers with when its catalog was
                        // too big for the live push: identity, no routes.
                        ApiRequest::GetRuntimeInfo { .. } => ApiEvent::RuntimeInfo {
                            speed_mode: Default::default(),
                            speed_options: Vec::new(),
                            session_id: "s1".into(),
                            provider: Some("Anthropic".into()),
                            model: Some("claude-opus-5-5".into()),
                            routes: vec![],
                            reasoning_effort: None,
                            auth_method: None,
                            account_label: None,
                            account_masked_email: None,
                        },
                        ApiRequest::ListDraftModels => {
                            let fixture = paired_work_catalog();
                            ApiEvent::DraftModels {
                                current: Some(fixture["draft_current"].as_str().unwrap().into()),
                                routes: draft_routes.clone(),
                            }
                        }
                        ApiRequest::SendMessage { .. } | ApiRequest::SendSkillMessage { .. } => {
                            let events = on_send(&frame.request);
                            request_tx.send(frame.request).unwrap();
                            for event in events {
                                write_frame(
                                    &mut *server_writer.lock().unwrap(),
                                    &ServerFrame::event(event),
                                )
                                .unwrap();
                            }
                            continue;
                        }
                        ApiRequest::AskResponse { request_id, .. } => {
                            request_tx.send(frame.request.clone()).unwrap();
                            if request_id == "ask-cold-wake-expired" {
                                ApiEvent::Error {
                                    code: jcode_sdk::api::ErrorCode::Internal,
                                    message: "The input request is no longer pending on this connection; your answer was not accepted".into(),
                                }
                            } else {
                                ApiEvent::Ok
                            }
                        }
                        ApiRequest::SoftInterrupt { .. } => {
                            request_tx.send(frame.request.clone()).unwrap();
                            ApiEvent::Ok
                        }
                        ApiRequest::QueuePrompt { .. }
                        | ApiRequest::InterruptQueuedPrompts { .. }
                        | ApiRequest::GetQueuedPrompts { .. } => {
                            request_tx.send(frame.request.clone()).unwrap();
                            on_send(&frame.request)
                                .into_iter()
                                .next()
                                .unwrap_or(ApiEvent::Ok)
                        }
                        ApiRequest::EditQueuedPrompt { .. } => {
                            request_tx.send(frame.request.clone()).unwrap();
                            ApiEvent::Ok
                        }
                        _ => ApiEvent::Ok,
                    };
                    if write_frame(
                        &mut *server_writer.lock().unwrap(),
                        &ServerFrame::reply(frame.id, event),
                    )
                    .is_err()
                    {
                        break;
                    }
                }
            });
            let client = JcodeClient::connect_with(
                Box::new(Transport(client_socket)),
                ConnectOptions {
                    ensure_runtime: false,
                    request_timeout: Some(Duration::from_secs(2)),
                    ..Default::default()
                },
            )
            .unwrap();
            let (commands, command_rx) = channel();
            let (update_tx, updates) = update_channel();
            let thread = std::thread::spawn(move || {
                session_worker("s1".into(), command_rx, update_tx, Some(client))
            });
            let mut worker = Self {
                commands,
                updates,
                requests,
                writer,
                thread: Some(thread),
                attachment_id: 0,
                skill_request_times,
            };
            let attachment_id = Cell::new(0);
            worker.wait_for(|update| {
                if let Update::AskAttachment {
                    attachment_id: id, ..
                } = update
                {
                    attachment_id.set(*id);
                }
                matches!(
                    update,
                    Update::Event {
                        event: ApiEvent::RuntimeInfo { .. },
                        ..
                    }
                )
            });
            worker.attachment_id = attachment_id.get();
            worker
        }

        fn send(&self, content: &str, images: Vec<(String, String)>) {
            self.commands
                .send(SessionCommand::Send {
                    client_id: None,
                    resume_cache_pause: false,
                    content: content.into(),
                    images,
                    attachments: vec![],
                })
                .unwrap();
        }

        fn request(&self) -> ApiRequest {
            self.requests
                .recv_timeout(Duration::from_secs(3))
                .expect("worker must submit promptly")
        }

        fn event(&self, event: ApiEvent) {
            write_frame(
                &mut *self.writer.lock().unwrap(),
                &ServerFrame::event(event),
            )
            .unwrap();
        }

        fn wait_for(&self, matches: impl Fn(&Update) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                assert!(
                    Instant::now() < deadline,
                    "worker did not emit expected update"
                );
                if let Ok(update) = self.updates.try_recv() {
                    if matches(&update) {
                        return;
                    }
                    assert!(
                        !matches!(
                            update,
                            Update::SendFailed { .. }
                                | Update::Event {
                                    event: ApiEvent::Error { .. },
                                    ..
                                }
                        ),
                        "unexpected error: {update:?}"
                    );
                } else {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
    }

    /// What a paired WORK machine answered to the default catalog request,
    /// redacted (see the fixture's own note).
    fn paired_work_catalog() -> serde_json::Value {
        serde_json::from_str(include_str!("../../fixtures/paired_work/catalog.json")).unwrap()
    }

    /// A runtime that answers with identity but no routes (its catalog was too
    /// big for the live push) still has models: the worker asks for its default
    /// catalog instead of letting the panel call the machine empty.
    #[test]
    fn a_runtime_answer_without_routes_is_completed_from_its_default_catalog() {
        let worker = Worker::new(|_| vec![]);
        let expected = paired_work_catalog()["draft_routes"]
            .as_array()
            .unwrap()
            .len();
        worker
            .commands
            .send(SessionCommand::RefreshRuntime)
            .unwrap();
        worker.wait_for(|update| {
            matches!(update, Update::Event {
                event: ApiEvent::RuntimeInfo { routes, model, .. }, ..
            } if routes.len() == expected && model.as_deref() == Some("claude-opus-5-5"))
        });
    }

    #[test]
    fn saved_identity_survives_an_empty_catalog_and_send_rejection() {
        const REJECTION: &str = "Saved model claude-opus-5-5 is unavailable. Select a model with /model before sending a request.";
        let worker = Worker::with_catalog(true, 1, Vec::new(), |_| {
            vec![ApiEvent::Error {
                code: ErrorCode::Internal,
                message: REJECTION.into(),
            }]
        });
        worker.wait_for(|update| matches!(update, Update::ModelCatalogFailed { .. }));
        worker
            .commands
            .send(SessionCommand::RefreshRuntime)
            .unwrap();
        worker.wait_for(|update| {
            matches!(update, Update::Event { event: ApiEvent::RuntimeInfo { model, routes, .. }, .. }
                if model.as_deref() == Some("claude-opus-5-5") && routes.is_empty())
        });
        worker.send("prompt", vec![]);
        assert!(matches!(worker.request(), ApiRequest::SendMessage { .. }));
        worker.wait_for(|update| {
            matches!(update, Update::Event { session_id, event: ApiEvent::Error { message, .. } }
                if session_id == "s1" && message == REJECTION)
        });
    }

    #[test]
    fn unsupported_cache_resume_reports_a_session_scoped_control_failure() {
        use jcode_sdk::api::RuntimeCommand;

        let worker = Worker::new(|_| panic!("cache resume must not send a model message"));
        worker
            .commands
            .send(SessionCommand::RuntimeCommand(
                RuntimeCommand::Cache,
                vec!["resume".into()],
            ))
            .unwrap();
        assert!(
            matches!(worker.request(), ApiRequest::RuntimeCommand { session_id, command: RuntimeCommand::Cache, args } if session_id == "s1" && args == ["resume"])
        );
        worker.wait_for(|update| matches!(update, Update::Event {
            session_id,
            event: ApiEvent::RuntimeCommandResult { session_id: owner, command: RuntimeCommand::Cache, data, message },
        } if session_id == "s1" && owner == session_id
           && data["cache_resume_failed"] == true && data["resumed"].is_null()
           && message.contains("cache resume is not supported")));
        assert!(worker.requests.try_recv().is_err());
    }

    #[test]
    fn a_refused_skills_request_is_retried_until_the_daemon_answers() {
        let worker = Worker::new(|_| vec![]);
        worker.wait_for(|update| {
            matches!(update, Update::Event {
                event: ApiEvent::RuntimeCommandResult { command: jcode_sdk::api::RuntimeCommand::Skills, data, .. }, ..
            } if data["pinned_skills"] == serde_json::json!(["daemon"]))
        });
    }

    #[test]
    fn a_session_that_stays_busy_is_asked_for_skills_ever_more_rarely() {
        let worker = Worker::build(true, usize::MAX, |_| vec![]);
        let deadline = Instant::now() + Duration::from_secs(10);
        while worker.skill_request_times.lock().unwrap().len() < 7 {
            assert!(
                Instant::now() < deadline,
                "worker stopped asking for skills"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let times = worker.skill_request_times.lock().unwrap();
        let last_gap = times[6] - times[5];
        assert!(
            last_gap >= Duration::from_millis(500),
            "the seventh request came {last_gap:?} after the sixth"
        );
    }

    #[test]
    fn queued_prompt_rejection_identifies_input_and_reason_over_socket() {
        let worker = Worker::new(|request| {
            if matches!(request, ApiRequest::QueuePrompt { .. }) {
                vec![ApiEvent::Error {
                    code: ErrorCode::Internal,
                    message: "queue storage unavailable".into(),
                }]
            } else {
                vec![]
            }
        });
        worker
            .commands
            .send(SessionCommand::QueuePrompt(jcode_sdk::api::QueuedPrompt {
                active_skill: None,
                client_id: "failed-id".into(),
                content: "keep me".into(),
                images: vec![],
                attachments: vec![],
                mode: jcode_sdk::api::QueuedPromptMode::Steer,
                editing: false,
            }))
            .unwrap();
        assert!(
            matches!(worker.request(), ApiRequest::QueuePrompt { client_id, .. } if client_id == "failed-id")
        );
        worker.wait_for(|update| {
            matches!(update, Update::QueuePromptFailed { client_id, reason, .. }
            if client_id == "failed-id" && reason.contains("queue storage unavailable"))
        });
    }

    #[test]
    fn stale_queue_batch_interrupts_only_the_remaining_selected_prompt() {
        let worker = Worker::new(|request| match request {
            ApiRequest::InterruptQueuedPrompts { ids, .. } if ids == &["image", "text"] => {
                vec![ApiEvent::Error {
                    code: ErrorCode::Internal,
                    message: "one or more queued prompts are no longer available".into(),
                }]
            }
            ApiRequest::GetQueuedPrompts { session_id } => vec![ApiEvent::QueuedPrompts {
                session_id: session_id.clone(),
                prompts: ["text", "unselected"]
                    .into_iter()
                    .map(|id| jcode_sdk::api::QueuedPrompt {
                        client_id: id.into(),
                        content: id.into(),
                        active_skill: None,
                        images: vec![],
                        attachments: vec![],
                        mode: jcode_sdk::api::QueuedPromptMode::Steer,
                        editing: false,
                    })
                    .collect(),
            }],
            _ => vec![ApiEvent::Ok],
        });
        worker
            .commands
            .send(SessionCommand::InterruptQueuedPrompts {
                ids: vec!["image".into(), "text".into()],
                refresh_first: false,
            })
            .unwrap();
        assert!(
            matches!(worker.request(), ApiRequest::InterruptQueuedPrompts { ids, .. }
            if ids == ["image", "text"])
        );
        assert!(matches!(
            worker.request(),
            ApiRequest::GetQueuedPrompts { .. }
        ));
        assert!(
            matches!(worker.request(), ApiRequest::InterruptQueuedPrompts { ids, .. }
            if ids == ["text"])
        );
        assert!(worker.requests.try_recv().is_err());

        worker
            .commands
            .send(SessionCommand::InterruptQueuedPrompts {
                ids: vec!["image".into()],
                refresh_first: true,
            })
            .unwrap();
        assert!(matches!(
            worker.request(),
            ApiRequest::GetQueuedPrompts { .. }
        ));
        worker.wait_for(|update| matches!(update, Update::QueueInterruptMissing { ids, .. } if ids == &["image"]));

        worker
            .commands
            .send(SessionCommand::InterruptQueuedPrompts {
                ids: vec!["text".into()],
                refresh_first: true,
            })
            .unwrap();
        assert!(matches!(
            worker.request(),
            ApiRequest::GetQueuedPrompts { .. }
        ));
        assert!(
            matches!(worker.request(), ApiRequest::InterruptQueuedPrompts { ids, .. }
            if ids == ["text"])
        );
        assert!(worker.requests.try_recv().is_err());
    }

    impl Drop for Worker {
        fn drop(&mut self) {
            let _ = self.commands.send(SessionCommand::Stop);
            self.thread.take().unwrap().join().unwrap();
            let _ = self
                .writer
                .lock()
                .unwrap()
                .shutdown(std::net::Shutdown::Both);
        }
    }

    fn images() -> Vec<(String, String)> {
        vec![("image/png".into(), "same-image-payload".into())]
    }

    #[test]
    fn old_bridge_receives_a_fifo_prompt_as_a_follow_up() {
        let worker = Worker::new(|_| vec![]);
        worker
            .commands
            .send(SessionCommand::QueuePrompt(jcode_sdk::api::QueuedPrompt {
                active_skill: None,
                client_id: "fifo-id".into(),
                content: "keep me".into(),
                images: vec![("image/png".into(), "aW1hZ2U=".into())],
                attachments: vec![],
                mode: jcode_sdk::api::QueuedPromptMode::Queue,
                editing: false,
            }))
            .unwrap();
        assert!(
            matches!(worker.request(), ApiRequest::QueuePrompt { mode, content, .. } if mode == jcode_sdk::api::QueuedPromptMode::AfterYield && content == "keep me")
        );
    }

    #[test]
    fn old_bridge_does_not_receive_a_prompt_it_would_strip() {
        let worker = Worker::with_attachments(false, |_| vec![]);
        worker
            .commands
            .send(SessionCommand::Send {
                client_id: None,
                resume_cache_pause: false,
                content: "do not send without the attachment".into(),
                images: vec![],
                attachments: vec![jcode_sdk::api::Attachment::PastedText {
                    text: "payload".into(),
                    anchor: None,
                }],
            })
            .unwrap();
        worker.wait_for(|update| matches!(update, Update::SendFailed { reason, .. } if reason.contains("cannot receive file attachments")));
        worker.send("plain prompt", vec![]);
        assert!(
            matches!(worker.request(), ApiRequest::SendMessage { content, resume_cache_pause: false, .. } if content == "plain prompt")
        );
    }

    #[test]
    fn send_after_cache_pause_keeps_resume_and_payload_in_one_frame() {
        let worker = Worker::new(|_| vec![]);
        let attachments = vec![jcode_sdk::api::Attachment::PastedText {
            text: "details".into(),
            anchor: None,
        }];
        worker
            .commands
            .send(SessionCommand::Send {
                client_id: None,
                content: "new instruction".into(),
                images: images(),
                attachments: attachments.clone(),
                resume_cache_pause: true,
            })
            .unwrap();
        assert!(matches!(worker.request(), ApiRequest::SendMessage {
            content, images: actual_images, attachments: actual, resume_cache_pause: true, ..
        } if content == "new instruction" && actual_images == images() && actual == attachments));
        worker.wait_for(|update| matches!(update, Update::MessageSubmitted { .. }));
        assert!(worker.requests.try_recv().is_err());
    }

    #[test]
    fn send_preserves_file_and_pasted_text_attachments_over_socket() {
        let worker = Worker::new(|_| vec![]);
        let attachments = vec![
            jcode_sdk::api::Attachment::File {
                name: "x.rs".into(),
                mime: "text/plain".into(),
                size: 3,
                data: Some("YWJj".into()),
                path: None,
            },
            jcode_sdk::api::Attachment::PastedText {
                text: "snippet".into(),
                anchor: None,
            },
        ];
        worker
            .commands
            .send(SessionCommand::Send {
                client_id: None,
                resume_cache_pause: false,
                content: "review".into(),
                images: vec![],
                attachments: attachments.clone(),
            })
            .unwrap();
        assert!(
            matches!(worker.request(), ApiRequest::SendMessage { attachments: actual, .. }
            if actual == attachments)
        );
    }

    #[test]
    fn queued_and_edited_prompts_preserve_attachments_over_socket() {
        let worker = Worker::new(|_| vec![]);
        let attachments = vec![jcode_sdk::api::Attachment::PastedText {
            text: "queued snippet".into(),
            anchor: None,
        }];
        worker
            .commands
            .send(SessionCommand::QueuePrompt(jcode_sdk::api::QueuedPrompt {
                active_skill: None,
                client_id: "q1".into(),
                content: "queued".into(),
                images: vec![],
                attachments: attachments.clone(),
                mode: jcode_sdk::api::QueuedPromptMode::Steer,
                editing: false,
            }))
            .unwrap();
        assert!(
            matches!(worker.request(), ApiRequest::QueuePrompt { attachments: actual, .. }
            if actual == attachments)
        );
        worker
            .commands
            .send(SessionCommand::EditQueuedPrompt(
                "q1".into(),
                "edited".into(),
                vec![],
                attachments.clone(),
            ))
            .unwrap();
        assert!(
            matches!(worker.request(), ApiRequest::EditQueuedPrompt { attachments: actual, .. }
            if actual == attachments)
        );
    }

    #[test]
    fn history_replay_preserves_attachment_metadata_over_socket() {
        let worker = Worker::new(|_| vec![]);
        let attachments = serde_json::json!([
            {"type":"file", "name":"x.rs", "mime":"text/plain", "size":3},
            {"type":"pasted_text", "text":"snippet"}
        ]);
        let event: ApiEvent = serde_json::from_value(serde_json::json!({
            "ev":"history", "session_id":"s1", "messages":[{
                "role":"user", "content":"review", "attachments":attachments
            }]
        }))
        .unwrap();
        worker.event(event);
        worker.wait_for(|update| match update {
            Update::Event {
                event: ApiEvent::History { messages, .. },
                ..
            } => messages.iter().any(|message| {
                message.content == "review"
                    && serde_json::to_value(&message.attachments).unwrap() == attachments
            }),
            _ => false,
        });
    }

    #[test]
    fn busy_send_queues_attachments_as_steering() {
        let worker = Worker::new(|_| vec![]);
        worker.send("first", vec![]);
        assert!(matches!(worker.request(), ApiRequest::SendMessage { .. }));
        let attachments = vec![jcode_sdk::api::Attachment::PastedText {
            text: "follow-up".into(),
            anchor: None,
        }];
        worker
            .commands
            .send(SessionCommand::Send {
                client_id: None,
                resume_cache_pause: false,
                content: "steer".into(),
                images: vec![],
                attachments: attachments.clone(),
            })
            .unwrap();
        assert!(matches!(worker.request(), ApiRequest::QueuePrompt {
            content, attachments: actual, mode: jcode_sdk::api::QueuedPromptMode::Steer, ..
        } if content == "steer" && actual == attachments));
    }

    #[test]
    fn skill_send_preserves_attachments_over_socket() {
        let worker = Worker::new(|_| vec![]);
        let attachments = vec![jcode_sdk::api::Attachment::PastedText {
            text: "skill snippet".into(),
            anchor: None,
        }];
        worker
            .commands
            .send(SessionCommand::SendSkill {
                resume_cache_pause: false,
                content: "review".into(),
                images: vec![],
                attachments: attachments.clone(),
                skill: "review".into(),
            })
            .unwrap();
        assert!(
            matches!(worker.request(), ApiRequest::SendSkillMessage { attachments: actual, .. }
            if actual == attachments)
        );
    }

    fn assert_steering(
        request: ApiRequest,
        expected: &str,
        expected_images: Vec<(String, String)>,
    ) {
        assert!(
            matches!(request, ApiRequest::SoftInterrupt { session_id, content, images, urgent, .. }
            if session_id == "s1" && content == expected && images == expected_images && urgent)
        );
    }

    #[test]
    fn ask_response_reaches_socket_with_all_fields_and_waits_for_ack() {
        let worker = Worker::new(|_| vec![]);
        let response = jcode_sdk::AskResponse {
            fields: None,
            revision: None,
            answers: Some(vec![jcode_sdk::AskAnswer {
                selected: vec!["B".into()],
                other: Some("own answer".into()),
                comments: [("B".into(), "why".into())].into_iter().collect(),
                ..Default::default()
            }]),
        };
        worker
            .commands
            .send(SessionCommand::AskResponse {
                request_id: "ask-1".into(),
                attachment_id: worker.attachment_id,
                attempt_id: 1,
                response,
            })
            .unwrap();
        assert!(
            matches!(worker.request(), ApiRequest::AskResponse { session_id, request_id, response }
            if session_id == "s1" && request_id == "ask-1" && response.answers.as_ref().is_some_and(|answers| answers[0].comments.get("B").map(String::as_str) == Some("why") && answers[0].other.as_deref() == Some("own answer")))
        );
        worker.wait_for(|update| matches!(update, Update::AskResponseSettled { request_id, attempt_id: 1, result: Ok(()), .. } if request_id == "ask-1"));
    }

    #[test]
    fn expired_ask_does_not_resend_on_another_attachment() {
        let worker = Worker::new(|_| vec![]);
        let send = |request_id: &str, attachment_id, attempt_id| {
            worker
                .commands
                .send(SessionCommand::AskResponse {
                    request_id: request_id.into(),
                    attachment_id,
                    attempt_id,
                    response: jcode_sdk::AskResponse::default(),
                })
                .unwrap();
        };
        send("ask-cold-wake-expired", worker.attachment_id, 1);
        assert!(
            matches!(worker.request(), ApiRequest::AskResponse { request_id, .. }
            if request_id == "ask-cold-wake-expired")
        );
        worker.wait_for(|update| {
            matches!(
                update,
                Update::AskResponseSettled {
                    attempt_id: 1,
                    result: Err(AskResponseError::Stale),
                    ..
                }
            )
        });
        send("ask-cold-wake-expired", worker.attachment_id - 1, 2);
        worker.wait_for(|update| {
            matches!(
                update,
                Update::AskResponseSettled {
                    attempt_id: 2,
                    result: Err(AskResponseError::ConnectionChanged),
                    ..
                }
            )
        });
        assert!(
            worker.requests.try_recv().is_err(),
            "no stale answer may reach the socket"
        );

        send("ask-cold-wake-live", worker.attachment_id, 3);
        assert!(
            matches!(worker.request(), ApiRequest::AskResponse { request_id, response, .. }
            if request_id == "ask-cold-wake-live" && response.answers.is_none())
        );
        worker.wait_for(|update| {
            matches!(
                update,
                Update::AskResponseSettled {
                    attempt_id: 3,
                    result: Ok(()),
                    ..
                }
            )
        });
    }

    #[test]
    fn repeated_image_followups_use_steering_without_duplicate_normal_sends() {
        let worker = Worker::new(|_| {
            vec![ApiEvent::MessageAccepted {
                session_id: "s1".into(),
            }]
        });
        worker.send("first image", images());
        worker.send("same image again", images());
        worker.send("text followup", vec![]);
        assert!(
            matches!(worker.request(), ApiRequest::SendMessage { content, images: actual, .. }
            if content == "first image" && actual == images())
        );
        assert_steering(worker.request(), "same image again", images());
        assert_steering(worker.request(), "text followup", vec![]);
        worker.wait_for(|update| {
            matches!(
                update,
                Update::Event {
                    event: ApiEvent::MessageAccepted { .. },
                    ..
                }
            )
        });
        assert!(worker.requests.try_recv().is_err());
    }

    #[test]
    fn async_busy_rejection_retries_image_and_text_through_steering() {
        for payload in [images(), vec![]] {
            let worker = Worker::new(|_| vec![busy_error()]);
            worker.send("race followup", payload.clone());
            assert!(matches!(worker.request(), ApiRequest::SendMessage { .. }));
            assert_steering(worker.request(), "race followup", payload);
            worker.event(ApiEvent::TextDelta {
                message_id: None,
                session_id: "s1".into(),
                text: "continued".into(),
            });
            worker.wait_for(|update| {
                matches!(
                    update,
                    Update::Event {
                        event: ApiEvent::TextDelta { .. },
                        ..
                    }
                )
            });
            assert!(worker.requests.try_recv().is_err());
        }
    }

    #[test]
    fn acknowledged_steering_is_not_replayed_after_a_later_busy_rejection() {
        let mut sends = 0;
        let worker = Worker::new(move |_| {
            sends += 1;
            if sends == 1 {
                vec![ApiEvent::MessageAccepted {
                    session_id: "s1".into(),
                }]
            } else {
                vec![busy_error()]
            }
        });
        worker.send("initial", vec![]);
        assert!(matches!(worker.request(), ApiRequest::SendMessage { .. }));
        worker.wait_for(|update| {
            matches!(
                update,
                Update::Event {
                    event: ApiEvent::MessageAccepted { .. },
                    ..
                }
            )
        });
        worker.send("already delivered", images());
        assert_steering(worker.request(), "already delivered", images());
        worker.event(crate::synthetic_turn_done("s1"));
        worker.wait_for(|update| {
            matches!(
                update,
                Update::Event {
                    event: ApiEvent::TurnDone { .. },
                    ..
                }
            )
        });
        worker.send("new followup", images());
        assert!(
            matches!(worker.request(), ApiRequest::SendMessage { content, .. } if content == "new followup")
        );
        assert_steering(worker.request(), "new followup", images());
        worker.event(ApiEvent::TextDelta {
            message_id: None,
            session_id: "s1".into(),
            text: "continued".into(),
        });
        worker.wait_for(|update| {
            matches!(
                update,
                Update::Event {
                    event: ApiEvent::TextDelta { .. },
                    ..
                }
            )
        });
        assert!(worker.requests.try_recv().is_err());
    }
}
