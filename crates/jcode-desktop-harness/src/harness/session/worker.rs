//! The session worker: attach, stream events, serve commands and reconnect.

use std::collections::{HashMap, VecDeque};

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::Duration;

use jcode_sdk::{ApiEvent, Error, ErrorKind, JcodeClient, SessionInfo};

use std::cell::Cell;

use crate::harness::local_runtime::{GracefulDetach, connect};
use crate::harness::protocol::{
    AskResponseError, BoundedHistoryPage, Command, SESSION_IMAGE_LIST_KEY, SessionOperation, Update,
};
use crate::harness::remote;
use crate::harness::session::events::{
    ReconnectWait, collect_disconnected_commands, collection_reminder, event_session_id,
    is_daemon_connection_closed, load_skill_catalog, namespace_event, queue_wrong_session_retry,
    recover_async_attachment_mismatch, recover_async_busy, retry_countdown_phase, send_retry_phase,
    turn_retry_policy, unsupported_attachments, update_turn_activity, wait_for_reconnect,
    wait_for_resume_retry, watch_background_tasks,
};
use crate::harness::session::runtime_info::{publish_runtime_info, saved_session_identity};
use crate::harness::session::{
    SessionCommand, SessionTransports, WorkerCommand, disconnect, history, next_worker_command,
    private_route, recovery, route_pins, tab_wait,
};
use crate::harness::updates::UpdateSender;

#[cfg(not(test))]
const SKILLS_RETRY_INTERVAL: Duration = Duration::from_secs(2);
#[cfg(test)]
const SKILLS_RETRY_INTERVAL: Duration = Duration::from_millis(20);
/// A session that stays busy is asked again ever more rarely; the turn-close
/// path retries as soon as the turn ends.
const SKILLS_RETRY_MAX: Duration = SKILLS_RETRY_INTERVAL.saturating_mul(30);

type UsageQueries = (SyncSender<()>, Receiver<Option<jcode_sdk::UsageTotals>>);

fn session_usage_queries(client: &JcodeClient, real_id: &str) -> Option<UsageQueries> {
    if !client.supports(jcode_sdk::USAGE_STATS_CAPABILITY) {
        return None;
    }
    let (refresh, pending) = mpsc::sync_channel(1);
    let (results, snapshots) = mpsc::channel();
    let client = client.clone();
    let real_id = real_id.to_owned();
    std::thread::Builder::new()
        .name("session-usage-stats".into())
        .spawn(move || {
            while pending.recv().is_ok() {
                let Ok(stats) = client.usage_stats(jcode_sdk::UsageStatsQuery {
                    session_ids: vec![real_id.clone()],
                    group_by_session: true,
                    ..Default::default()
                }) else {
                    continue;
                };
                let totals = stats
                    .by_session
                    .into_iter()
                    .find(|row| row.session_id == real_id)
                    .map(|row| row.totals);
                if results.send(totals).is_err() {
                    break;
                }
            }
        })
        .ok()?;
    let _ = refresh.try_send(());
    Some((refresh, snapshots))
}

#[cfg(test)]
pub(in crate::harness) fn session_worker(
    session_id: String,
    commands: Receiver<SessionCommand>,
    updates: UpdateSender,
    initial_client: Option<JcodeClient>,
) {
    let updates = updates.for_panel(&session_id);
    session_worker_with_transports(
        session_id,
        commands,
        updates,
        initial_client,
        SessionTransports::default(),
        false,
    );
}

/// One session's dedicated API connection, including an adopted client's reconnect.
pub(super) fn session_worker_with_transports(
    session_id: String,
    commands: Receiver<SessionCommand>,
    updates: UpdateSender,
    initial_client: Option<JcodeClient>,
    transports: SessionTransports,
    clean_chat: bool,
) {
    #[cfg(unix)]
    let mut private_route = private_route::PrivateRoute::default();
    // Keep the shared master alive across this worker's API reconnect, but
    // never after the worker stops. Adoption preserves the creator's owner.
    #[cfg(unix)]
    let mut transport_lease = initial_client
        .as_ref()
        .and_then(JcodeClient::shared_ssh_transport);
    let pinned = transports.socket_for(&session_id).is_some();
    session_worker_loop(
        session_id,
        commands,
        updates,
        initial_client,
        pinned,
        clean_chat,
        |address| match &address.host {
            Some(host) => {
                let result = transports.remote.connect(host);
                #[cfg(unix)]
                {
                    transport_lease = result
                        .as_ref()
                        .ok()
                        .and_then(JcodeClient::shared_ssh_transport);
                }
                result
            }
            None => {
                if pinned {
                    return transports.connect_local(&address.session_id, "panel");
                }
                #[cfg(unix)]
                if let Some(client) = private_route.connect(&address.session_id)? {
                    return Ok(client);
                }
                connect("panel")
            }
        },
    );
}

/// Longest wait between reconnect attempts for a session that keeps failing.
pub(in crate::harness) const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(30);

/// Exponential backoff for a failing session reconnect.
///
/// A panel whose session the daemon no longer knows (`unknown_session`) used to
/// retry every 300 ms forever. Four such panels made ~40k attach attempts in an
/// hour, each one a fresh bridge connection with its own translation state and
/// daemon subscribe. Transport failures still retry promptly at first, so a
/// restarting runtime reconnects fast, but everything backs off to 30 s.
pub(in crate::harness) fn next_reconnect_delay(
    current: Duration,
    error: &jcode_sdk::Error,
) -> Duration {
    let unknown_session = is_unknown_session(error);
    let next = if unknown_session {
        current.saturating_mul(4)
    } else {
        current.saturating_mul(2)
    };
    next.min(MAX_RECONNECT_DELAY)
}

/// Log the first few failures, then only occasionally, so a permanently
/// missing session cannot fill the diagnostics log.
pub(in crate::harness) fn should_log_reconnect(failed_attempts: u32) -> bool {
    failed_attempts < 3 || failed_attempts.is_power_of_two()
}

/// The daemon refuses a session command while a turn holds the agent.
pub(super) fn runtime_command_is_busy(error: &jcode_sdk::Error) -> bool {
    if error.kind == ErrorKind::Harness(jcode_sdk::api::ErrorCode::SessionBusy) {
        return true;
    }
    matches!(
        error.kind,
        jcode_sdk::ErrorKind::Harness(jcode_sdk::api::ErrorCode::Internal)
    ) && error.message.contains("Session is busy")
}

fn is_unknown_session(error: &jcode_sdk::Error) -> bool {
    matches!(
        error.kind,
        jcode_sdk::ErrorKind::Harness(jcode_sdk::api::ErrorCode::UnknownSession)
    )
}

/// An attach failed as `unknown_session`. The bridge words every failed attach
/// by id that way, so the code alone is not proof. The same machine's full
/// list, archived rows included, is: only an answered list that lacks the
/// session means it is gone. An unanswered one keeps the retry loop. The caller
/// passes a fresh connection: a failed attach closes the one it was made on.
fn remote_session_is_gone(client: &JcodeClient, error: &jcode_sdk::Error, real_id: &str) -> bool {
    if !matches!(
        error.kind,
        jcode_sdk::ErrorKind::Harness(jcode_sdk::api::ErrorCode::UnknownSession)
    ) {
        return false;
    }
    let listed = client.request(jcode_sdk::api::ApiRequest::ListSessions {
        include_archived: true,
        limit: None,
    });
    matches!(
        listed.map(|frame| frame.event),
        Ok(ApiEvent::Sessions { sessions, .. })
            if sessions.iter().all(|session| session.session_id != real_id)
    )
}

pub(super) struct RemoteIdentityLease<'a> {
    session_id: &'a str,
    updates: &'a UpdateSender,
}

impl Drop for RemoteIdentityLease<'_> {
    fn drop(&mut self) {
        let _ = self.updates.send(Update::OpenrigHostIdentity {
            session_id: self.session_id.to_owned(),
            self_host_id: None,
        });
    }
}

/// A `/btw` fork inherits the whole agent prompt, tools included. Steer it to
/// answer from the conversation instead of starting work of its own, the way a
/// side question reads. Sent as a hidden system reminder, never as transcript
/// text.
pub(in crate::harness) const SIDE_QUESTION_REMINDER: &str = "This turn is a side question about the conversation above. Answer briefly and directly from that context. Do not call tools, do not edit files, and do not start a task.";

pub(super) static NEXT_ASK_ATTACHMENT_ID: AtomicU64 = AtomicU64::new(1);

fn interrupt_queued_prompts(
    client: &JcodeClient,
    runtime_session: &str,
    session_id: &str,
    mut ids: Vec<String>,
    refresh_first: bool,
    updates: &UpdateSender,
) {
    let refresh = |ids: &mut Vec<String>| -> jcode_sdk::Result<()> {
        let prompts = client.get_queued_prompts(runtime_session)?;
        let mut missing = Vec::new();
        ids.retain(
            |id| match prompts.iter().find(|prompt| &prompt.client_id == id) {
                Some(prompt) => !prompt.editing,
                None => {
                    missing.push(id.clone());
                    false
                }
            },
        );
        if !missing.is_empty() {
            let _ = updates.send(Update::QueueInterruptMissing {
                session_id: session_id.into(),
                ids: missing,
            });
        }
        let _ = updates.send(Update::Event {
            session_id: session_id.into(),
            event: ApiEvent::QueuedPrompts {
                session_id: session_id.into(),
                prompts,
            },
        });
        Ok(())
    };
    let interrupt = |ids: &[String]| -> jcode_sdk::Result<()> {
        if ids.is_empty() {
            Ok(())
        } else if client.supports("queued_prompt_batch_interrupt_v1") {
            client.interrupt_queued_prompts(runtime_session, ids.to_vec())
        } else if let [id] = ids {
            client.interrupt_queued_prompt(runtime_session, id)
        } else {
            Err(Error::new(
                ErrorKind::UnsupportedCapability,
                "This runtime cannot interrupt a queue batch. Update the runtime and retry.",
            ))
        }
    };
    let result = (|| {
        if refresh_first {
            refresh(&mut ids)?;
        }
        match interrupt(&ids) {
            Err(error)
                if error.kind == ErrorKind::Harness(jcode_sdk::api::ErrorCode::Internal)
                    && matches!(
                        error.message.as_str(),
                        "one or more queued prompts are no longer available"
                            | "queued prompt not found"
                    ) =>
            {
                refresh(&mut ids)?;
                interrupt(&ids)
            }
            result => result,
        }
    })();
    if let Err(error) = result {
        let reason = error.to_string();
        for client_id in ids {
            let _ = updates.send(Update::QueuePromptFailed {
                session_id: session_id.into(),
                client_id,
                reason: reason.clone(),
            });
        }
    }
}

#[cfg(test)]
pub(in crate::harness) fn session_worker_with_connector(
    session_id: String,
    commands: Receiver<SessionCommand>,
    updates: UpdateSender,
    initial_client: Option<JcodeClient>,
    connector: impl FnMut(&remote::SessionAddress) -> jcode_sdk::Result<JcodeClient>,
) {
    let updates = updates.for_panel(&session_id);
    session_worker_loop(
        session_id,
        commands,
        updates,
        initial_client,
        false,
        false,
        connector,
    );
}

pub(in crate::harness) fn session_worker_loop(
    session_id: String,
    commands: Receiver<SessionCommand>,
    updates: UpdateSender,
    mut initial_client: Option<JcodeClient>,
    pinned: bool,
    mut clean_chat: bool,
    mut connector: impl FnMut(&remote::SessionAddress) -> jcode_sdk::Result<JcodeClient>,
) {
    let lost = |reason: String| {
        eprintln!("jcode desktop: session {session_id} lost: {reason}");
        let _ = updates.send(Update::SessionLost {
            session_id: session_id.clone(),
            reason,
        });
    };

    let address = match remote::SessionAddress::parse(&session_id) {
        Ok(address) => address,
        Err(error) => {
            let _ = updates.send(Update::Status(error.clone()));
            lost(error);
            return;
        }
    };
    let real_id = address.session_id.as_str();
    if address.host.is_none()
        && let Ok(home) = jcode_base::storage::jcode_dir()
        && let Some(identity) = saved_session_identity(&home, real_id, &session_id)
    {
        let _ = updates.send(identity);
    }
    let base_reconnect_delay = if address.host.is_some() {
        Duration::from_secs(2)
    } else {
        Duration::from_millis(300)
    };
    let mut reconnect_delay = base_reconnect_delay;
    let mut failed_attempts: u32 = 0;
    let mut resume_owner_conflicts = 0;

    let mut pending = VecDeque::new();
    let mut pending_model: Option<String> = None;
    let mut queued_effort: Option<(String, String)> = None;
    let mut held_pins = VecDeque::new();
    let mut held_pins_retry_at = std::time::Instant::now();
    let mut reported_disconnected_events = false;
    let mut turn_retry = jcode_sdk::TurnRetry::new(turn_retry_policy());
    let mut background_output = None;
    let mut watch_routing_view = false;

    // Reconnect in this same worker. The window and workspace stay resident,
    // and history refreshes the panel after the replacement runtime is ready.
    'reconnect: loop {
        let identity_lease = RemoteIdentityLease {
            session_id: &session_id,
            updates: &updates,
        };
        let _ = updates.send(Update::OpenrigHostIdentity {
            session_id: session_id.clone(),
            self_host_id: None,
        });
        if collect_disconnected_commands(&commands, &mut pending) {
            return;
        }
        let already_attached = initial_client.is_some();
        let client = match initial_client
            .take()
            .map(Ok)
            .unwrap_or_else(|| connector(&address))
        {
            Ok(client) => client,
            Err(error) => {
                if disconnect::report_protocol_failure(&error, &session_id, &updates) {
                    return;
                }
                if disconnect::is_permanent_connection_failure(&error) {
                    lost(error.to_string());
                    return;
                }
                if error.kind == jcode_sdk::ErrorKind::Paired(jcode_sdk::PairedFailure::AtCapacity)
                {
                    let _ = updates.send(Update::SessionWaitingForCapacity {
                        session_id: session_id.clone(),
                    });
                } else if should_log_reconnect(failed_attempts) {
                    lost(format!("{error}; reconnecting"));
                }
                if collect_disconnected_commands(&commands, &mut pending) {
                    return;
                }
                failed_attempts = failed_attempts.saturating_add(1);
                match wait_for_reconnect(&commands, &mut pending, reconnect_delay) {
                    ReconnectWait::Stop => return,
                    ReconnectWait::Woken => reconnect_delay = base_reconnect_delay,
                    ReconnectWait::Elapsed => {
                        reconnect_delay = next_reconnect_delay(reconnect_delay, &error);
                    }
                }
                continue;
            }
        };
        let events = client.events(None);
        let mut pending_ask_ids = None;
        if resume_owner_conflicts == 2
            && address
                .host
                .as_deref()
                .and_then(crate::remote_targets::paired_id)
                .is_some()
            && let Ok(messages) = client.peek_session(real_id, Some(128))
            && !messages.is_empty()
        {
            let _ = updates.send(Update::SessionAttachPreview {
                session_id: session_id.clone(),
                messages,
            });
        }
        if !already_attached
            && let Err(error) = client
                .attach_session_with_pending_asks(real_id)
                .map(|(_, ids)| pending_ask_ids = ids)
        {
            if disconnect::report_protocol_failure(&error, &session_id, &updates) {
                return;
            }
            if disconnect::resume_owner_is_busy(&error, real_id) {
                let delay = disconnect::resume_owner_delay(resume_owner_conflicts);
                if resume_owner_conflicts == 0 {
                    let _ = updates.send(Update::SessionAttaching {
                        session_id: session_id.clone(),
                    });
                }
                resume_owner_conflicts += 1;
                drop(client);
                if wait_for_resume_retry(&commands, &mut pending, delay) {
                    return;
                }
                continue;
            }
            if disconnect::is_permanent_connection_failure(&error) {
                lost(error.to_string());
                return;
            }
            if !pinned && address.host.is_none() && is_unknown_session(&error) {
                let unaccepted_files = pending
                    .drain(..)
                    .filter_map(|command| match command {
                        SessionCommand::Send {
                            content,
                            attachments,
                            ..
                        } if !attachments.is_empty() => Some((content, attachments)),
                        _ => None,
                    })
                    .collect();
                let _ = updates.send(Update::SessionMissing {
                    unaccepted_files,
                    session_id: session_id.clone(),
                    reason: error.to_string(),
                });
                return;
            } else if address.host.is_some()
                && is_unknown_session(&error)
                && connector(&address)
                    .is_ok_and(|probe| remote_session_is_gone(&probe, &error, real_id))
            {
                // No retry can bring it back: say so once and let the panel go.
                eprintln!("jcode desktop: session {session_id} no longer exists on its machine");
                let _ = updates.send(Update::SessionGone {
                    session_id: session_id.clone(),
                });
                return;
            }
            if should_log_reconnect(failed_attempts) {
                lost(format!("{error}; reconnecting"));
            }
            if collect_disconnected_commands(&commands, &mut pending) {
                return;
            }
            failed_attempts = failed_attempts.saturating_add(1);
            match wait_for_reconnect(&commands, &mut pending, reconnect_delay) {
                ReconnectWait::Stop => return,
                ReconnectWait::Woken => reconnect_delay = base_reconnect_delay,
                ReconnectWait::Elapsed => {
                    reconnect_delay = next_reconnect_delay(reconnect_delay, &error);
                }
            }
            continue;
        }
        let ask_attachment_id = NEXT_ASK_ATTACHMENT_ID.fetch_add(1, Ordering::Relaxed);
        let route_pins =
            route_pins::Attachment::new(&client, real_id, &session_id, &updates, ask_attachment_id);
        let _ = updates.send(Update::RoutePinAttachment {
            session_id: session_id.clone(),
            attachment_id: client
                .supports(jcode_sdk::ROUTE_PIN_CAPABILITY)
                .then_some(ask_attachment_id),
        });
        reconnect_delay = base_reconnect_delay;
        resume_owner_conflicts = 0;
        failed_attempts = 0;
        let processing = Cell::new(false);
        let _detach = GracefulDetach::new(&client, real_id, &processing);
        let mut idle_attachment = None;
        let mut pending_steers = false;
        // Activity from the dead transport must not suppress recovery on its
        // replacement. The new attachment supplies its own live state.
        let mut turn_active = false;
        let mut tool_prefixes = HashMap::<String, String>::new();
        let mut recovery = recovery::Recovery::default();
        // Acceptance and rejection belong to this transport. A lost ack on
        // the previous connection must not block server-directed recovery.
        // Explicit attachment-mismatch retries already live in `pending`.
        let mut unaccepted_sends = VecDeque::new();
        let mut retry_countdown = None;
        eprintln!("jcode desktop: session {session_id} connected");
        // Publish the capability before history can unblock composer sends.
        // The authoritative snapshot follows history recovery below.
        let _ = updates.send(Update::QueueMutationCapability {
            session_id: session_id.clone(),
            supported: client.supports("queued_prompt_mutations_v1"),
        });
        let _ = updates.send(Update::QueueEditingCapability {
            session_id: session_id.clone(),
            supported: client.supports("queued_prompt_editing"),
        });
        if client.supports("queued_prompts") {
            let _ = updates.send(Update::Event {
                session_id: session_id.clone(),
                event: ApiEvent::QueuedPrompts {
                    session_id: session_id.clone(),
                    prompts: Vec::new(),
                },
            });
        }
        let _ = updates.send(Update::SessionConnected {
            session_id: session_id.clone(),
        });
        let _ = updates.send(Update::OpenrigHostIdentity {
            session_id: session_id.clone(),
            self_host_id: client.openrig_self_host_id().map(str::to_owned),
        });

        // A resumed conversation must not wait behind optional task and skill queries.
        let mut history = history::HistoryRecovery::new(clean_chat);
        history.load(&client, &events, real_id, &session_id, pinned, &updates);
        if watch_routing_view {
            route_pins.refresh();
        }
        let usage_queries = session_usage_queries(&client, real_id);
        if usage_queries.is_none() {
            let _ = updates.send(Update::SessionUsage {
                session_id: session_id.clone(),
                totals: None,
            });
        }

        if client.supports(jcode_sdk::api::BACKGROUND_TASKS_CAPABILITY) {
            watch_background_tasks(
                &client,
                &address,
                &session_id,
                background_output.clone(),
                &updates,
            );
        } else {
            let _ = updates.send(Update::Event {
                session_id: session_id.clone(),
                event: ApiEvent::BackgroundTasks {
                    session_id: session_id.clone(),
                    snapshot: jcode_sdk::api::BackgroundTasksSnapshot {
                        tasks: Vec::new(),
                        output: None,
                    },
                },
            });
        }

        // The daemon cannot answer mid-turn, so a local session also seeds the
        // catalog from disk here; later retries leave a fresher state alone.
        let local_home = address
            .host
            .is_none()
            .then(|| jcode_base::storage::jcode_dir().ok())
            .flatten();
        let mut skills_loaded = !client.supports("skill_message_v1")
            || load_skill_catalog(
                &client,
                real_id,
                &session_id,
                local_home.as_deref(),
                &updates,
            );
        // Right after an attach or restart the daemon can still be busy with
        // the session, so an unanswered request is retried until it lands.
        let mut skills_retry_delay = SKILLS_RETRY_INTERVAL;
        let mut skills_retry_at = std::time::Instant::now() + skills_retry_delay;
        let _ = updates.send(Update::AskAttachment {
            session_id: session_id.clone(),
            attachment_id: ask_attachment_id,
            pending_ask_ids,
        });
        if client.supports("queued_prompts")
            && let Ok(prompts) = client.get_queued_prompts(real_id)
        {
            let _ = updates.send(Update::Event {
                session_id: session_id.clone(),
                event: ApiEvent::QueuedPrompts {
                    session_id: session_id.clone(),
                    prompts,
                },
            });
        }

        // Identity for the panel's status footer: which model and provider are
        // serving this session, and through which credential route. Delivered
        // as a normal event so the panel has one place that absorbs identity,
        // whether it arrives by request (here) or unsolicited (model switches).
        publish_runtime_info(&client, real_id, &session_id, &updates);

        let budget_command = jcode_sdk::api::RuntimeCommand::WorkerBudget;
        let mut has_budget = false;
        let mut last_budget_read = std::time::Instant::now();
        if client.supports("worker_budget_v1") {
            pending.push_back(SessionCommand::RuntimeCommand(budget_command, Vec::new()));
        }

        let mut tab_wait = tab_wait::State::default();
        tab_wait.refresh(&client, real_id, &session_id, &updates);
        loop {
            while !history.has_buffered() {
                let command = match next_worker_command(&commands, &mut pending) {
                    WorkerCommand::Command(command) => command,
                    WorkerCommand::Idle => break,
                    WorkerCommand::Disconnected => return,
                };
                match command {
                    SessionCommand::WatchBackgroundTaskOutput(task_id) => {
                        if background_output != task_id {
                            background_output = task_id;
                            if client.supports(jcode_sdk::api::BACKGROUND_TASKS_CAPABILITY) {
                                watch_background_tasks(
                                    &client,
                                    &address,
                                    &session_id,
                                    background_output.clone(),
                                    &updates,
                                );
                            }
                        }
                    }
                    SessionCommand::CancelBackgroundTask(task_id) => {
                        let error =
                            match client.request(jcode_sdk::api::ApiRequest::CancelBackgroundTask {
                                session_id: real_id.into(),
                                task_id,
                            }) {
                                Ok(frame) => match frame.event {
                                    ApiEvent::Ok => None,
                                    ApiEvent::Error { message, .. } => Some(message),
                                    _ => Some("Unexpected cancellation response".into()),
                                },
                                Err(error) => Some(error.to_string()),
                            };
                        if let Some(reason) = error {
                            let _ = updates.send(Update::CommandFailed {
                                session_id: session_id.clone(),
                                reason,
                            });
                        }
                    }
                    SessionCommand::GetCompactedHistory(visible_messages) => {
                        let result = client
                            .get_compacted_history(real_id, visible_messages)
                            .map_err(|error| error.to_string());
                        let _ = updates.send(Update::HistoryPage {
                            session_id: session_id.clone(),
                            result,
                        });
                    }
                    SessionCommand::GetHistoryPage {
                        before,
                        clean_chat: requested,
                    } => {
                        let result = history.page(&client, real_id, before, requested);
                        if result.is_ok() {
                            clean_chat = requested;
                        }
                        let _ = updates.send(Update::BoundedHistoryPage {
                            session_id: session_id.clone(),
                            clean_chat: requested,
                            result,
                        });
                    }
                    SessionCommand::GetHistoryImage(key) => {
                        let result = client
                            .get_history_image(real_id, &key)
                            .map_err(|error| error.to_string());
                        let _ = updates.send(Update::HistoryImage {
                            session_id: session_id.clone(),
                            key,
                            result,
                        });
                    }
                    SessionCommand::GetPromptPreviews {
                        generation,
                        from,
                        limit,
                    } => {
                        let result =
                            client
                                .get_prompt_previews(real_id, from, limit)
                                .map(|(total, previews)| {
                                    crate::harness::protocol::PromptPreviewPage { total, previews }
                                })
                                .map_err(|error| error.to_string());
                        let _ = updates.send(Update::PromptPreviews {
                            session_id: session_id.clone(),
                            generation,
                            from,
                            result,
                        });
                    }
                    SessionCommand::ResolveFileReferences { references, reply } => {
                        let result = super::file_reference_request(&client, || {
                            client.resolve_file_references(real_id, references)
                        });
                        let _ = reply.try_send(result);
                    }
                    SessionCommand::OpenFileReference { path, reply } => {
                        let result = super::file_reference_request(&client, || {
                            client.open_file_reference(real_id, path)
                        });
                        let _ = reply.try_send(result);
                    }
                    SessionCommand::ListSessionImages => {
                        let result = client
                            .request(jcode_sdk::ApiRequest::ListSessionImages {
                                session_id: real_id.to_string(),
                            })
                            .map_err(|error| error.to_string())
                            .and_then(|frame| match frame.event {
                                ApiEvent::SessionImages { session_id, images }
                                    if session_id == real_id =>
                                {
                                    serde_json::to_string(&images)
                                        .map_err(|error| error.to_string())
                                }
                                ApiEvent::Error { message, .. } => Err(message),
                                _ => Err("Unexpected session images reply".into()),
                            });
                        let _ = updates.send(Update::HistoryImage {
                            session_id: session_id.clone(),
                            key: SESSION_IMAGE_LIST_KEY.into(),
                            result,
                        });
                    }
                    SessionCommand::RefreshRuntime => {
                        publish_runtime_info(&client, real_id, &session_id, &updates);
                    }
                    SessionCommand::ReadContext {
                        summary_only,
                        reply,
                    } => {
                        let client = client.clone();
                        let real_id = real_id.to_owned();
                        let _ = std::thread::Builder::new()
                            .name("jcode-bridge-context".into())
                            .spawn(move || {
                                let context = super::oneshot::inspect_session_context(
                                    &client,
                                    &real_id,
                                    summary_only,
                                );
                                let _ = reply.try_send(context);
                            });
                    }
                    SessionCommand::TodoState => {
                        let state = client
                            .supports("todo_state")
                            .then(|| client.todo_state(real_id).ok())
                            .flatten();
                        let _ = updates.send(Update::TodoState {
                            session_id: session_id.clone(),
                            state,
                        });
                    }
                    SessionCommand::AckTodoFollowUp(effects) => {
                        if client.supports("todo_state") {
                            let _ = client.ack_todo_follow_up(real_id, effects);
                        }
                    }
                    SessionCommand::AuthChanged(provider) => {
                        // Refresh credentials and model routes for this session.
                        if let Err(error) = client.notify_auth_changed(&provider) {
                            let _ = updates.send(Update::CommandFailed {
                                session_id: session_id.clone(),
                                reason: format!(
                                    "Signed in, but this session could not refresh its model routes: {error}"
                                ),
                            });
                        }
                    }
                    SessionCommand::QueuePrompt(mut prompt) => {
                        // A runtime without FIFO still delivers the prompt, as a follow-up.
                        if prompt.mode == jcode_sdk::api::QueuedPromptMode::Queue
                            && !client.supports("queued_prompt_fifo_v1")
                        {
                            prompt.mode = jcode_sdk::api::QueuedPromptMode::AfterYield;
                        }
                        if let Some(reason) = unsupported_attachments(&client, &prompt.attachments)
                        {
                            let _ = updates.send(Update::QueuePromptFailed {
                                session_id: session_id.clone(),
                                client_id: prompt.client_id,
                                reason,
                            });
                            continue;
                        }
                        recovery.supersede();
                        if turn_retry.user_sent() == jcode_sdk::RetryDecision::Cancelled {
                            send_retry_phase(&updates, &session_id, String::new());
                        }
                        let reminder = collection_reminder(&session_id);
                        let client_id = prompt.client_id.clone();
                        let skill = prompt
                            .content
                            .strip_prefix("/skill:")
                            .and_then(|rest| rest.split_whitespace().next())
                            .map(str::to_owned);
                        let result = if let Some(name) = skill {
                            client.queue_skill_invocation(
                                real_id,
                                prompt,
                                &name,
                                reminder.as_deref(),
                            )
                        } else {
                            client.queue_prompt_with_reminder(real_id, prompt, reminder.as_deref())
                        };
                        if let Err(error) = result {
                            let _ = updates.send(Update::QueuePromptFailed {
                                session_id: session_id.clone(),
                                client_id,
                                reason: error.to_string(),
                            });
                        }
                    }
                    SessionCommand::RemoveQueuedPrompt(prompt, edit) => {
                        let result = if client.supports("queued_prompt_mutations_v1") {
                            client
                                .remove_queued_prompt(real_id, "jcode-desktop", &prompt.client_id)
                                .map_err(|error| error.to_string())
                        } else {
                            Err("Queue editing is not supported by this runtime".into())
                        };
                        let _ = updates.send(Update::QueueRemovalSettled {
                            session_id: session_id.clone(),
                            prompt,
                            edit,
                            result,
                        });
                    }
                    SessionCommand::SetQueuedPromptEditing(prompt_id, editing) => {
                        let result = if client.supports("queued_prompt_editing") {
                            client
                                .set_queued_prompt_editing(
                                    real_id,
                                    "jcode-desktop",
                                    &prompt_id,
                                    editing,
                                )
                                .map_err(|error| error.to_string())
                        } else {
                            Err("Queue editing is not supported by this runtime".into())
                        };
                        if let Err(reason) = result {
                            let _ = updates.send(Update::CommandFailed {
                                session_id: session_id.clone(),
                                reason,
                            });
                        }
                    }
                    SessionCommand::EditQueuedPrompt(prompt_id, content, images, attachments) => {
                        let result =
                            if let Some(reason) = unsupported_attachments(&client, &attachments) {
                                Err(reason)
                            } else if client.supports("queued_prompt_editing") {
                                client
                                    .edit_queued_prompt_with_attachments(
                                        real_id,
                                        "jcode-desktop",
                                        &prompt_id,
                                        content,
                                        images,
                                        attachments,
                                    )
                                    .map_err(|error| error.to_string())
                            } else {
                                Err("Queue editing is not supported by this runtime".into())
                            };
                        let _ = updates.send(Update::QueuedPromptEdited {
                            session_id: session_id.clone(),
                            prompt_id,
                            result,
                        });
                    }
                    SessionCommand::ReorderQueuedPrompts(order) => {
                        let result = if client.supports("queued_prompt_mutations_v1") {
                            client
                                .reorder_queued_prompts(real_id, "jcode-desktop", order)
                                .map_err(|error| error.to_string())
                        } else {
                            Err("Queue reordering is not supported by this runtime".into())
                        };
                        if let Err(reason) = result {
                            let _ = updates.send(Update::CommandFailed {
                                session_id: session_id.clone(),
                                reason,
                            });
                        }
                    }
                    SessionCommand::SetQueuedPromptMode(client_id, mode) => {
                        if let Err(error) = client.set_queued_prompt_mode(real_id, &client_id, mode)
                        {
                            let _ = updates.send(Update::CommandFailed {
                                session_id: session_id.clone(),
                                reason: error.to_string(),
                            });
                        }
                    }
                    SessionCommand::InterruptQueuedPrompt(client_id) => {
                        if let Err(error) = client.interrupt_queued_prompt(real_id, &client_id) {
                            let _ = updates.send(Update::CommandFailed {
                                session_id: session_id.clone(),
                                reason: error.to_string(),
                            });
                        }
                    }
                    SessionCommand::InterruptQueuedPrompts { ids, refresh_first } => {
                        interrupt_queued_prompts(
                            &client,
                            real_id,
                            &session_id,
                            ids,
                            refresh_first,
                            &updates,
                        );
                    }
                    SessionCommand::CancelRollout(rollout_id) => {
                        if let Err(error) = client.cancel_rollout(real_id, &rollout_id) {
                            let _ = updates.send(Update::CommandFailed {
                                session_id: session_id.clone(),
                                reason: error.to_string(),
                            });
                        }
                    }
                    SessionCommand::CancelQueuedPrompt(client_id) => {
                        if let Err(error) = client.cancel_soft_interrupt(real_id, &client_id) {
                            let _ = updates.send(Update::CommandFailed {
                                session_id: session_id.clone(),
                                reason: error.to_string(),
                            });
                        } else if let Ok(prompts) = client.get_queued_prompts(real_id) {
                            let _ = updates.send(Update::Event {
                                session_id: session_id.clone(),
                                event: ApiEvent::QueuedPrompts {
                                    session_id: session_id.clone(),
                                    prompts,
                                },
                            });
                        }
                    }
                    SessionCommand::SendSkill {
                        content,
                        images,
                        attachments,
                        skill,
                        resume_cache_pause,
                    } => {
                        idle_attachment = None;
                        if let Some(reason) = unsupported_attachments(&client, &attachments) {
                            let _ = updates.send(Update::SendFailed {
                                client_id: None,
                                session_id: session_id.clone(),
                                reason,
                            });
                            continue;
                        }
                        if !client.supports("skill_message_v1") {
                            let _ = updates.send(Update::SendFailed {
                                client_id: None,
                                session_id: session_id.clone(),
                                reason: "This runtime cannot activate skills from Desktop. Update the runtime and reconnect.".into(),
                            });
                            continue;
                        }
                        if turn_active || !unaccepted_sends.is_empty() {
                            let _ = updates.send(Update::SendFailed {
                                client_id: None,
                                session_id: session_id.clone(),
                                reason: "A skill cannot be activated while a turn is running. Try again after it finishes.".into(),
                            });
                            continue;
                        }
                        let reminder = collection_reminder(&session_id);
                        match client.notify(jcode_sdk::api::ApiRequest::SendSkillMessage {
                            session_id: real_id.to_owned(),
                            content: content.clone(),
                            active_skill: skill.clone(),
                            images: images.clone(),
                            attachments: attachments.clone(),
                            system_reminder: reminder,
                            resume_cache_pause,
                        }) {
                            Ok(()) => {
                                unaccepted_sends.push_back(SessionCommand::SendSkill {
                                    content,
                                    images,
                                    attachments,
                                    skill,
                                    resume_cache_pause: false,
                                });
                                let _ = updates.send(Update::MessageSubmitted {
                                    steering_id: None,
                                    session_id: session_id.clone(),
                                });
                                turn_active = true;
                                processing.set(true);
                            }
                            Err(error) => {
                                let _ = updates.send(Update::SendFailed {
                                    client_id: None,
                                    session_id: session_id.clone(),
                                    reason: error.to_string(),
                                });
                            }
                        }
                    }
                    SessionCommand::Send {
                        client_id,
                        content,
                        images,
                        attachments,
                        resume_cache_pause,
                    } => {
                        idle_attachment = None;
                        if let Some(reason) = unsupported_attachments(&client, &attachments) {
                            let _ = updates.send(Update::SendFailed {
                                session_id: session_id.clone(),
                                client_id: client_id.clone(),
                                reason,
                            });
                            continue;
                        }
                        recovery.supersede();
                        if turn_retry.user_sent() == jcode_sdk::RetryDecision::Cancelled {
                            send_retry_phase(&updates, &session_id, String::new());
                        }
                        let retry_content = content.clone();
                        let retry_images = images.clone();
                        let retry_attachments = attachments.clone();
                        // Only one ordinary send can await acceptance. An old
                        // idle event must not let another send overwrite it.
                        let steering = turn_active || !unaccepted_sends.is_empty();
                        if resume_cache_pause && steering {
                            let _ = updates.send(Update::SendFailed {
                                session_id: session_id.clone(),
                                client_id: client_id.clone(),
                                reason: "A turn is already running. Try again after it finishes."
                                    .into(),
                            });
                            continue;
                        }
                        let result = if steering && !attachments.is_empty() {
                            static NEXT_STEER_ID: std::sync::atomic::AtomicU64 =
                                std::sync::atomic::AtomicU64::new(0);
                            let sequence =
                                NEXT_STEER_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let time = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_nanos();
                            client.queue_prompt(
                                real_id,
                                jcode_sdk::api::QueuedPrompt {
                                    client_id: client_id.clone().unwrap_or_else(|| {
                                        format!(
                                            "desktop-steer-{}-{time}-{sequence}",
                                            std::process::id()
                                        )
                                    }),
                                    content: content.clone(),
                                    images,
                                    attachments,
                                    mode: jcode_sdk::api::QueuedPromptMode::Steer,
                                    active_skill: None,
                                    editing: false,
                                },
                            )
                        } else if steering {
                            client.soft_interrupt_with_id(
                                real_id,
                                &content,
                                images,
                                true,
                                client_id.as_deref(),
                            )
                        } else {
                            let reminder = collection_reminder(&session_id);
                            client.notify(jcode_sdk::api::ApiRequest::SendMessage {
                                session_id: real_id.to_owned(),
                                content: content.clone(),
                                images,
                                attachments,
                                system_reminder: reminder
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_owned),
                                no_reply: false,
                                resume_cache_pause,
                            })
                        };
                        if let Err(error) = result {
                            // A daemon reload can briefly hand this SDK socket
                            // the state of another legacy subscription. Never
                            // surface that transport mix-up as a failed user
                            // message: replace the connection and retry the
                            // original submission on the correctly attached
                            // session worker.
                            if is_unknown_session(&error) {
                                pending.push_front(SessionCommand::Send {
                                    client_id: client_id.clone(),
                                    content: retry_content,
                                    images: retry_images,
                                    attachments: retry_attachments,
                                    resume_cache_pause: false,
                                });
                                continue 'reconnect;
                            }
                            if queue_wrong_session_retry(
                                &error.to_string(),
                                &mut pending,
                                client_id.clone(),
                                retry_content,
                                retry_images,
                                retry_attachments,
                            ) {
                                lost("session connection changed; reconnecting".into());
                                continue 'reconnect;
                            }
                            let _ = updates.send(Update::SendFailed {
                                session_id: session_id.clone(),
                                client_id: client_id.clone(),
                                reason: error.to_string(),
                            });
                        } else {
                            // Steering is acknowledged by the synchronous SDK
                            // reply, not a MessageAccepted stream event. Keeping
                            // it here would replay an already-delivered message
                            // when a later ordinary send gets rejected.
                            if !steering {
                                unaccepted_sends.push_back(SessionCommand::Send {
                                    client_id: client_id.clone(),
                                    content: retry_content,
                                    images: retry_images,
                                    attachments: retry_attachments,
                                    resume_cache_pause: false,
                                });
                            }
                            let _ = updates.send(Update::MessageSubmitted {
                                session_id: session_id.clone(),
                                steering_id: if steering { client_id } else { None },
                            });
                            // Mark active immediately instead of waiting for a
                            // streamed status event, so two rapidly submitted
                            // prompts cannot both take the SendMessage path.
                            turn_active = true;
                            processing.set(true);
                        }
                    }
                    SessionCommand::SendSideQuestion {
                        question,
                        images,
                        legacy_archive,
                    } => {
                        recovery.supersede();
                        // New runtimes create marked, hidden forks atomically.
                        // Only older runtimes need the compatibility archive.
                        if legacy_archive && let Err(error) = client.archive_session(real_id) {
                            let _ = updates.send(Update::CommandFailed {
                                session_id: session_id.clone(),
                                reason: format!("Could not hide the side question: {error}"),
                            });
                            continue;
                        }
                        let result = client.send_message_with_reminder(
                            real_id,
                            &question,
                            images,
                            Some(SIDE_QUESTION_REMINDER),
                            None,
                        );
                        match result {
                            Ok(()) => {
                                turn_active = true;
                                processing.set(true);
                            }
                            Err(error) => {
                                let _ = updates.send(Update::CommandFailed {
                                    session_id: session_id.clone(),
                                    reason: format!("Could not ask the side question: {error}"),
                                });
                            }
                        }
                    }
                    SessionCommand::ContinueSideQuestion { question } => {
                        recovery.supersede();
                        let result = if turn_active {
                            Err(jcode_sdk::Error::new(
                                jcode_sdk::ErrorKind::InvalidOption,
                                "This side question is already answering.",
                            ))
                        } else {
                            client.send_message_with_reminder(
                                real_id,
                                &question,
                                Vec::new(),
                                Some(SIDE_QUESTION_REMINDER),
                                None,
                            )
                        };
                        match result {
                            Ok(()) => {
                                turn_active = true;
                                processing.set(true);
                            }
                            Err(error) => {
                                let _ = updates.send(Update::CommandFailed {
                                    session_id: session_id.clone(),
                                    reason: format!("Could not send the follow-up: {error}"),
                                });
                            }
                        }
                    }
                    SessionCommand::ReplaySideQuestionHistory => {
                        let _ = updates.send(Update::SessionConnected {
                            session_id: session_id.clone(),
                        });
                        history.load(&client, &events, real_id, &session_id, pinned, &updates);
                    }
                    SessionCommand::Cancel => {
                        recovery.supersede();
                        if turn_retry.user_cancelled() == jcode_sdk::RetryDecision::Cancelled {
                            send_retry_phase(&updates, &session_id, String::new());
                        }
                        let client = client.clone();
                        let real_id = real_id.to_string();
                        std::thread::spawn(move || {
                            let _ = client.cancel(&real_id);
                        });
                    }
                    SessionCommand::RetryEgress => {
                        let client = client.clone();
                        let real_id = real_id.to_owned();
                        std::thread::spawn(move || {
                            let _ = client.retry_egress(&real_id);
                        });
                    }
                    SessionCommand::ForceStopTurn => {
                        recovery.supersede();
                        let client = client.clone();
                        let real_id = real_id.to_string();
                        let updates = updates.clone();
                        let session_id = session_id.clone();
                        std::thread::spawn(move || {
                            let result = if client.supports("force_stop_turn_v1") {
                                client.force_stop_turn(&real_id)
                            } else {
                                Err(jcode_sdk::Error::new(
                                    jcode_sdk::ErrorKind::UnsupportedCapability,
                                    "This runtime does not support force stop. Update the runtime and reconnect.",
                                ))
                            };
                            if let Err(error) = result
                                && error.kind != jcode_sdk::ErrorKind::Timeout
                            {
                                let _ = updates.send(Update::CommandFailed {
                                    session_id,
                                    reason: format!("Could not force stop: {error}"),
                                });
                            }
                        });
                    }
                    SessionCommand::AskResponse {
                        request_id,
                        attachment_id,
                        attempt_id,
                        response,
                    } => {
                        let result = if attachment_id != ask_attachment_id {
                            Err(AskResponseError::ConnectionChanged)
                        } else {
                            client
                                .respond_to_ask(real_id, &request_id, response)
                                .map_err(|error| {
                                    if error.kind == jcode_sdk::ErrorKind::AskNotPending {
                                        AskResponseError::Stale
                                    } else {
                                        AskResponseError::Failed(format!(
                                            "Could not send your answer: {error}"
                                        ))
                                    }
                                })
                        };
                        let _ = updates.send(Update::AskResponseSettled {
                            session_id: session_id.clone(),
                            request_id,
                            attempt_id,
                            result,
                        });
                    }
                    SessionCommand::RoutingGateAnswer { gate_id, choice } => {
                        let result = client
                            .answer_routing_gate(real_id, &gate_id, choice)
                            .map_err(|error| error.message);
                        let _ = updates.send(Update::RoutingGateAnswerSettled {
                            session_id: session_id.clone(),
                            gate_id,
                            result,
                        });
                    }
                    SessionCommand::RoutingIntent(action) => {
                        let result = client
                            .routing_intent(real_id, action)
                            .map_err(|error| error.message);
                        let _ = updates.send(Update::RoutingIntentReply {
                            session_id: session_id.clone(),
                            result,
                        });
                        if watch_routing_view {
                            route_pins.refresh();
                        }
                    }
                    SessionCommand::SetRoutingMultiplier {
                        account,
                        multiplier,
                    } => {
                        let result = client
                            .set_routing_multiplier(&account, multiplier)
                            .map_err(|error| error.message);
                        let _ = updates.send(Update::RoutingMultiplierResult {
                            session_id: session_id.clone(),
                            result,
                        });
                    }
                    SessionCommand::RefreshRoutingView => {
                        watch_routing_view = true;
                        route_pins.refresh();
                    }
                    SessionCommand::UpdateRoutePin {
                        attachment_id,
                        action,
                    } => {
                        route_pins.mutate(attachment_id, action);
                    }
                    SessionCommand::BackgroundTool => {
                        if let Err(error) = client.background_tool(real_id) {
                            let _ = updates.send(Update::CommandFailed {
                                session_id: session_id.clone(),
                                reason: format!(
                                    "Could not move the running tool to the background: {error}"
                                ),
                            });
                        }
                    }
                    SessionCommand::ForkWithPrompt { prompt, internal } => {
                        let fork = (|| -> jcode_sdk::Result<(SessionInfo, JcodeClient)> {
                            let session = client.fork_session(real_id)?;
                            let child_address = remote::SessionAddress {
                                host: address.host.clone(),
                                session_id: session.session_id.clone(),
                            };
                            let child = connector(&child_address)?;
                            child.attach_session(&session.session_id)?;
                            Ok((address.session_info(session), child))
                        })();
                        match fork {
                            Ok((session, child)) => {
                                let _ = internal.send(Command::ForkedInternal {
                                    session,
                                    client: child,
                                    prompt,
                                });
                            }
                            Err(error) => {
                                let _ = updates.send(Update::CommandFailed {
                                    session_id: session_id.clone(),
                                    reason: format!("Failed to fork session with prompt: {error}"),
                                });
                            }
                        }
                    }
                    SessionCommand::SideQuestion {
                        question,
                        images,
                        internal,
                    } => {
                        let fork = (|| -> jcode_sdk::Result<(SessionInfo, JcodeClient)> {
                            let legacy_archive =
                                !client.supports(jcode_sdk::SIDE_QUESTIONS_CAPABILITY);
                            let child_id = if legacy_archive {
                                client.fork_session(real_id)?.session_id
                            } else {
                                client.fork_side_question(real_id)?.session_id
                            };
                            let child_address = remote::SessionAddress {
                                host: address.host.clone(),
                                session_id: child_id,
                            };
                            let child = connector(&child_address)?;
                            let mut session = child.attach_session(&child_address.session_id)?;
                            session.archived = legacy_archive;
                            Ok((address.session_info(session), child))
                        })();
                        match fork {
                            Ok((session, child)) => {
                                let _ = internal.send(Command::SideQuestionInternal {
                                    parent_session_id: session_id.clone(),
                                    session,
                                    client: child,
                                    question,
                                    images,
                                });
                            }
                            Err(error) => {
                                let _ = updates.send(Update::CommandFailed {
                                    session_id: session_id.clone(),
                                    reason: format!("Failed to ask a side question: {error}"),
                                });
                            }
                        }
                    }
                    SessionCommand::RestoreSession => {
                        if let Err(error) = client.restore_session(real_id) {
                            let _ = updates.send(Update::CommandFailed {
                                session_id: session_id.clone(),
                                reason: format!("Could not restore the session: {error}"),
                            });
                        }
                    }
                    SessionCommand::Transfer => match client.transfer_session(real_id) {
                        Ok(session) => {
                            let _ = updates.send(Update::SessionForked {
                                session: address.session_info(session),
                                prompt: None,
                            });
                        }
                        Err(error) => {
                            let _ = updates.send(Update::CommandFailed {
                                session_id: session_id.clone(),
                                reason: format!("Failed to transfer session: {error}"),
                            });
                        }
                    },
                    SessionCommand::Fork => match client.fork_session(real_id) {
                        Ok(session) => {
                            let session = address.session_info(session);
                            let _ = updates.send(Update::SessionForked {
                                session,
                                prompt: None,
                            });
                        }
                        Err(error) => {
                            let _ = updates.send(Update::CommandFailed {
                                session_id: session_id.clone(),
                                reason: format!("Failed to fork session: {error}"),
                            });
                        }
                    },
                    SessionCommand::SetModel(model) => {
                        queued_effort = None;
                        if !client.supports("queued_model_switch_v1")
                            && (turn_active || !unaccepted_sends.is_empty())
                        {
                            pending_model = Some(model);
                            continue;
                        }
                        pending_model = None;
                        if let Err(error) = client.set_model(real_id, &model) {
                            let _ = updates.send(Update::CommandFailed {
                                session_id: session_id.clone(),
                                reason: format!("Failed to switch model: {error}"),
                            });
                        }
                    }
                    SessionCommand::CancelPendingModel => {
                        queued_effort = None;
                        pending_model = None;
                        if let Err(error) = client.cancel_pending_model(real_id) {
                            let _ = updates.send(Update::CommandFailed {
                                session_id: session_id.clone(),
                                reason: format!("Failed to cancel the model switch: {error}"),
                            });
                        }
                    }
                    SessionCommand::RuntimeCommand(command, args) => {
                        let is_pin = command == jcode_sdk::api::RuntimeCommand::Mode;
                        let cache_resume =
                            command == jcode_sdk::api::RuntimeCommand::Cache && args == ["resume"];
                        if is_pin && (turn_active || !held_pins.is_empty()) {
                            held_pins.push_back(SessionCommand::RuntimeCommand(command, args));
                            held_pins_retry_at = std::time::Instant::now() + SKILLS_RETRY_INTERVAL;
                            continue;
                        }
                        let held =
                            is_pin.then(|| SessionCommand::RuntimeCommand(command, args.clone()));
                        let accepting = crate::skill_advice::accepted_id(command, &args);
                        let extension = command == budget_command && !args.is_empty();
                        match client.runtime_command(real_id, command, args) {
                            Ok(mut output) => {
                                if command == budget_command {
                                    has_budget = output.data["budget"].is_object();
                                    last_budget_read = std::time::Instant::now();
                                    if extension {
                                        output.data["extension"] = true.into();
                                    }
                                }
                                output.session_id = session_id.clone();
                                let _ = updates.send(Update::Event {
                                    session_id: session_id.clone(),
                                    event: ApiEvent::RuntimeCommandResult {
                                        session_id: output.session_id,
                                        command: output.command,
                                        data: output.data,
                                        message: output.message,
                                    },
                                });
                            }
                            // Another client's turn can hold the session too.
                            Err(error) if held.is_some() && runtime_command_is_busy(&error) => {
                                held_pins.extend(held);
                                held_pins_retry_at =
                                    std::time::Instant::now() + SKILLS_RETRY_INTERVAL;
                            }
                            Err(error) if command == budget_command => {
                                let _ = updates.send(Update::Event {
                                    session_id: session_id.clone(),
                                    event: ApiEvent::RuntimeCommandResult {
                                        session_id: session_id.clone(),
                                        command,
                                        data: serde_json::json!({"failed": true, "extension":extension}),
                                        message: error.message,
                                    },
                                });
                            }
                            Err(error) if cache_resume => {
                                let _ = updates.send(Update::Event {
                                    session_id: session_id.clone(),
                                    event: ApiEvent::RuntimeCommandResult {
                                        session_id: session_id.clone(),
                                        command,
                                        data: serde_json::json!({"cache_resume_failed": true}),
                                        message: format!("Could not resume this session: {error}"),
                                    },
                                });
                            }
                            Err(error) => {
                                let _ = updates.send(match accepting {
                                    Some(suggestion_id) => Update::SkillAcceptRefused {
                                        session_id: session_id.clone(),
                                        suggestion_id,
                                        reason: error.message,
                                    },
                                    None => Update::CommandFailed {
                                        session_id: session_id.clone(),
                                        reason: format!("Runtime command failed: {error}"),
                                    },
                                });
                            }
                        }
                    }
                    SessionCommand::Operation(operation) => {
                        if matches!(
                            operation,
                            SessionOperation::Clear
                                | SessionOperation::Rewind(_)
                                | SessionOperation::RewindUndo
                        ) {
                            recovery.supersede();
                            if turn_retry.user_cancelled() == jcode_sdk::RetryDecision::Cancelled {
                                send_retry_phase(&updates, &session_id, String::new());
                            }
                        }
                        // Effort settles the panel's optimistic label either
                        // way, so its outcome is reported rather than only a
                        // failure. The identity broadcast that follows carries
                        // the level the provider actually applied.
                        if let SessionOperation::SetEffort(effort) = &operation {
                            let error = client
                                .set_reasoning_effort(real_id, effort)
                                .err()
                                .map(|error| error.to_string());
                            let _ = updates.send(Update::EffortSettled {
                                session_id: session_id.clone(),
                                effort: effort.clone(),
                                error,
                            });
                            continue;
                        }
                        if let SessionOperation::SetSpeed { serial, mode } = operation {
                            let result = client
                                .set_speed_mode(mode)
                                .map_err(|error| error.to_string());
                            let _ = updates.send(Update::SpeedSettled {
                                session_id: session_id.clone(),
                                serial,
                                result,
                            });
                            continue;
                        }
                        if let SessionOperation::SetModelWithEffort { model, effort } = operation {
                            pending_model = None;
                            queued_effort = None;
                            match client.set_model_switch(real_id, &model) {
                                Ok(jcode_sdk::api::ModelSwitchState::Applied) => {
                                    if let Err(error) =
                                        client.set_reasoning_effort(real_id, &effort)
                                    {
                                        let _ = updates.send(Update::CommandFailed {
                                            session_id: session_id.clone(),
                                            reason: format!(
                                                "Failed to set reasoning effort: {error}"
                                            ),
                                        });
                                    }
                                }
                                Ok(jcode_sdk::api::ModelSwitchState::Queued) => {
                                    queued_effort = Some((model, effort))
                                }
                                Ok(_) => {}
                                Err(error) => {
                                    let _ = updates.send(Update::CommandFailed {
                                        session_id: session_id.clone(),
                                        reason: format!("Failed to switch model: {error}"),
                                    });
                                }
                            }
                            continue;
                        }
                        if let SessionOperation::SetModelWithSpeed {
                            ref model,
                            ref effort,
                            serial,
                            mode,
                        } = operation
                        {
                            pending_model = None;
                            queued_effort = None;
                            let result = client
                                .set_model_switch(real_id, model)
                                .map_err(|error| format!("Failed to switch model: {error}"))
                                .and_then(|switched| {
                                    // A switch queued behind a running turn has
                                    // not happened yet. Effort and speed meant
                                    // for the new model would land on the one
                                    // still running, so they are not sent.
                                    if switched == jcode_sdk::api::ModelSwitchState::Queued {
                                        return Err(
                                            "The model switch is queued until this turn ends. \
                                             Choose its effort and speed again afterwards."
                                                .to_string(),
                                        );
                                    }
                                    if let Some(effort) = effort
                                        && let Err(error) =
                                            client.set_reasoning_effort(real_id, effort)
                                    {
                                        let _ = updates.send(Update::CommandFailed {
                                            session_id: session_id.clone(),
                                            reason: format!(
                                                "Failed to set reasoning effort: {error}"
                                            ),
                                        });
                                    }
                                    client
                                        .set_speed_mode(mode)
                                        .map_err(|error| error.to_string())
                                });
                            let _ = updates.send(Update::SpeedSettled {
                                session_id: session_id.clone(),
                                serial,
                                result,
                            });
                            continue;
                        }
                        if let SessionOperation::SetSpawnGrant {
                            target_session_id,
                            grant,
                            reply,
                        } = &operation
                        {
                            let result = remote::SessionAddress::parse(target_session_id).and_then(
                                |target| {
                                    if target.host != address.host {
                                        return Err(
                                            "The target is not on the attached runtime.".into()
                                        );
                                    }
                                    client
                                        .set_spawn_grant(real_id, &target.session_id, grant.clone())
                                        .map_err(|error| error.to_string())
                                },
                            );
                            let _ = reply.try_send(result);
                            continue;
                        }
                        if let SessionOperation::SetSaved(saved, label) = &operation {
                            match client.set_session_saved(real_id, *saved, label.clone()) {
                                Ok(()) => {
                                    let _ = updates.send(Update::SessionSaved {
                                        session_id: session_id.clone(),
                                        saved: *saved,
                                        label: label.clone(),
                                    });
                                }
                                Err(error) => {
                                    let _ = updates.send(Update::SessionSaveFailed {
                                        session_id: session_id.clone(),
                                        saved: *saved,
                                        error: error.to_string(),
                                    });
                                }
                            }
                            continue;
                        }
                        let rewinds = matches!(
                            &operation,
                            SessionOperation::Rewind(_)
                                | SessionOperation::RewindTranscript(_)
                                | SessionOperation::RewindUndo
                        );
                        let mut result = match operation {
                            SessionOperation::Clear => client.clear(real_id),
                            SessionOperation::Compact => {
                                let event = match client.compact(real_id) {
                                    Ok(message) => ApiEvent::Compacted {
                                        session_id: session_id.clone(),
                                        message,
                                    },
                                    Err(error) => ApiEvent::BackgroundProgress {
                                        session_id: session_id.clone(),
                                        task_id: "context-compaction".into(),
                                        label: "Context compaction".into(),
                                        percent: None,
                                        summary: format!("Compaction failed: {error}"),
                                        detail: None,
                                        done: true,
                                    },
                                };
                                let _ = updates.send(Update::Event {
                                    session_id: session_id.clone(),
                                    event,
                                });
                                Ok(())
                            }
                            SessionOperation::SetEffort(_)
                            | SessionOperation::SetSpeed { .. }
                            | SessionOperation::SetModelWithEffort { .. }
                            | SessionOperation::SetModelWithSpeed { .. }
                            | SessionOperation::SetSaved(..)
                            | SessionOperation::SetSpawnGrant { .. } => Ok(()),
                            SessionOperation::AppletAction {
                                instance,
                                action,
                                state,
                                source_key,
                            } => {
                                client.applet_action(real_id, &instance, action, state, source_key)
                            }
                            SessionOperation::CloseApplet(instance) => {
                                client.close_applet(real_id, &instance)
                            }
                            SessionOperation::Rename(title) => {
                                client.rename_session(real_id, title)
                            }
                            SessionOperation::Rewind(index) => client.rewind(real_id, index),
                            SessionOperation::RewindTranscript(target) => {
                                client.rewind_transcript(real_id, target)
                            }
                            SessionOperation::RewindUndo => client.rewind_undo(real_id),
                        };
                        if rewinds && result.is_ok() {
                            let bounded = client.supports("bounded_history_v1");
                            let page = if bounded {
                                client.get_history_page_compact_errors(real_id, None)
                            } else {
                                client
                                    .get_history_with_images(real_id)
                                    .map(|(messages, images)| BoundedHistoryPage {
                                        messages,
                                        images,
                                        before: None,
                                        prompt_offset: None,
                                    })
                            };
                            result = page.map(|page| {
                                let _ = updates.send(Update::RewoundHistory {
                                    session_id: session_id.clone(),
                                    page,
                                    bounded,
                                });
                            });
                        }
                        if let Err(error) = result {
                            let _ = updates.send(Update::CommandFailed {
                                session_id: session_id.clone(),
                                reason: format!("Command failed: {error}"),
                            });
                        }
                    }
                    SessionCommand::Stop => return,
                }
            }

            if let Some(phase) = retry_countdown_phase(&turn_retry, std::time::Instant::now()) {
                if retry_countdown.as_ref() != Some(&phase) {
                    send_retry_phase(&updates, &session_id, phase.clone());
                    retry_countdown = Some(phase);
                }
            } else {
                retry_countdown = None;
            }

            if !turn_active
                && unaccepted_sends.is_empty()
                && let Some(model) = pending_model.take()
                && let Err(error) = client.set_model(real_id, &model)
            {
                let _ = updates.send(Update::CommandFailed {
                    session_id: session_id.clone(),
                    reason: format!("Failed to switch model: {error}"),
                });
            }

            if !history.has_buffered()
                && !turn_active
                && unaccepted_sends.is_empty()
                && turn_retry.take_due(std::time::Instant::now())
            {
                recovery.supersede();
                match client
                    .send_system_reminder(real_id, jcode_sdk::turn_retry::CONTINUATION_REMINDER)
                {
                    Ok(()) => {
                        eprintln!(
                            "jcode desktop: session {session_id} auto-retry {}/{}",
                            turn_retry.attempts(),
                            turn_retry.policy().max_attempts
                        );
                        turn_active = true;
                        processing.set(true);
                        send_retry_phase(
                            &updates,
                            &session_id,
                            format!(
                                "retrying ({}/{})",
                                turn_retry.attempts(),
                                turn_retry.policy().max_attempts
                            ),
                        );
                    }
                    Err(error) => {
                        eprintln!(
                            "jcode desktop: session {session_id} auto-retry send failed: {error}"
                        );
                        turn_retry.send_failed(std::time::Instant::now());
                    }
                }
            }

            if history.due(std::time::Instant::now()) && !client.is_closed() {
                history.load(&client, &events, real_id, &session_id, pinned, &updates);
            }
            if !turn_active
                && !held_pins.is_empty()
                && std::time::Instant::now() >= held_pins_retry_at
            {
                pending.extend(held_pins.drain(..));
            }
            if !skills_loaded && !client.is_closed() && std::time::Instant::now() >= skills_retry_at
            {
                skills_loaded = load_skill_catalog(&client, real_id, &session_id, None, &updates);
                skills_retry_delay = (skills_retry_delay * 2).min(SKILLS_RETRY_MAX);
                skills_retry_at = std::time::Instant::now() + skills_retry_delay;
            }

            if !turn_active && tab_wait.refresh_due() {
                tab_wait.refresh(&client, real_id, &session_id, &updates);
            }
            if let Some((_, snapshots)) = &usage_queries
                && let Some(totals) = snapshots.try_iter().last()
            {
                let _ = updates.send(Update::SessionUsage {
                    session_id: session_id.clone(),
                    totals,
                });
            }
            let event_wait_started = std::time::Instant::now();
            if let Some((mut event, covered)) =
                history.next_event(&events, Duration::from_millis(100))
            {
                reported_disconnected_events = false;
                if recover_async_attachment_mismatch(&event, &mut unaccepted_sends, &mut pending) {
                    lost("session connection changed; reconnecting".into());
                    continue 'reconnect;
                }
                if matches!(
                    event,
                    ApiEvent::Error {
                        code: jcode_sdk::api::ErrorCode::UnknownSession,
                        ..
                    }
                ) {
                    while let Some(submission) = unaccepted_sends.pop_back() {
                        pending.push_front(submission);
                    }
                    continue 'reconnect;
                }
                // The API bridge emits this event immediately before closing its
                // stream when the legacy daemon connection disappears. It is a
                // transport lifecycle notification, not a failed model turn.
                // Reconnect now rather than rendering a scary transcript error
                // and waiting for the socket reader to notice EOF separately.
                if is_daemon_connection_closed(&event) {
                    lost("runtime connection closed; reconnecting".into());
                    break;
                }
                // The API socket broadcasts streaming events for every live
                // session. A busy TUI session must not make a newly-created
                // desktop panel look busy: doing so routes its first prompt
                // through soft_interrupt, where it waits forever because that
                // new session has no active turn to interrupt.
                // Some bridge frames (including AskRequest) omit the identity
                // when the connection owns the request but has not named it.
                if event_session_id(&event).is_some_and(|id| id != real_id) {
                    continue;
                }
                if let ApiEvent::MobileSessionCloseRequested {
                    session_id: target,
                    expires_at_ms,
                } = &event
                {
                    if target == real_id
                        && address.host.is_none()
                        && !turn_active
                        && !pending_steers
                        && unaccepted_sends.is_empty()
                        && pending.is_empty()
                        && pending_model.is_none()
                        && turn_retry.pending().is_none()
                        && !client.is_closed()
                    {
                        updates.mobile_close(
                            real_id,
                            *expires_at_ms,
                            idle_attachment.get_or_insert_default(),
                        );
                    }
                    continue;
                }
                match &event {
                    ApiEvent::SessionStatus {
                        pending_soft_interrupts: Some(count),
                        ..
                    } => {
                        pending_steers = *count > 0;
                    }
                    ApiEvent::TurnDone {
                        pending_soft_interrupts,
                        ..
                    } => {
                        pending_steers = pending_soft_interrupts.unwrap_or_default() > 0;
                    }
                    _ => {}
                }
                match &mut event {
                    ApiEvent::ToolOutputDelta { call_id, delta, .. } => {
                        tool_prefixes
                            .entry(call_id.clone())
                            .or_default()
                            .push_str(delta);
                        continue;
                    }
                    ApiEvent::ToolDone {
                        call_id, output, ..
                    } => {
                        if let Some(mut prefix) = tool_prefixes.remove(call_id) {
                            prefix.push_str(output);
                            *output = prefix;
                        }
                    }
                    ApiEvent::ModelSwitch { state, model, .. } => {
                        use jcode_sdk::api::ModelSwitchState;
                        if *state != ModelSwitchState::Queued
                            && let Some((target, effort)) = queued_effort.take()
                            && *state == ModelSwitchState::Applied
                            && model.as_deref().is_some_and(|applied| {
                                applied == target
                                    || target
                                        .split_once(':')
                                        .is_some_and(|(_, bare)| applied == bare)
                            })
                            && let Err(error) = client.set_reasoning_effort(real_id, &effort)
                        {
                            let _ = updates.send(Update::CommandFailed {
                                session_id: session_id.clone(),
                                reason: format!("Failed to set reasoning effort: {error}"),
                            });
                        }
                    }
                    ApiEvent::ToolStart { call_id, .. } => {
                        tool_prefixes.remove(call_id);
                    }
                    ApiEvent::TurnDone { .. } | ApiEvent::TurnStopped { .. } => {
                        tool_prefixes.clear();
                    }
                    _ => {}
                }
                if matches!(event, ApiEvent::History { .. }) {
                    history.loaded();
                }
                if let ApiEvent::SessionRecovery {
                    continuation_message,
                    ..
                } = &event
                {
                    if recovery.notice(continuation_message) {
                        let _ = updates.send(Update::Event {
                            session_id: session_id.clone(),
                            event: namespace_event(event, &address),
                        });
                    }
                    continue;
                }
                if matches!(
                    event,
                    ApiEvent::TextDelta { .. }
                        | ApiEvent::ReasoningDelta { .. }
                        | ApiEvent::ToolStart { .. }
                        | ApiEvent::AskRequest { .. }
                        | ApiEvent::TurnDone { .. }
                        | ApiEvent::TurnStopped { .. }
                ) || matches!(&event, ApiEvent::SessionStatus { status, .. }
                        if matches!(status.as_str(), "cancelled" | "canceled" | "interrupted" | "crashed" | "error" | "failed"))
                {
                    recovery.supersede();
                }
                if recover_async_busy(&event, &mut unaccepted_sends, &mut pending) {
                    turn_active = true;
                    processing.set(true);
                    continue;
                }
                if matches!(event, ApiEvent::MessageAccepted { .. }) {
                    unaccepted_sends.pop_front();
                } else if matches!(event, ApiEvent::Error { .. }) {
                    // An unrelated terminal failure must not leave an old
                    // payload eligible for recovery on a later busy error.
                    unaccepted_sends.clear();
                }
                let was_active = turn_active;
                update_turn_activity(&event, &mut turn_active);
                if turn_active || pending_steers {
                    idle_attachment = None;
                }
                processing.set(turn_active);
                let retry_decision = if matches!(&event, ApiEvent::PeerUserMessage { .. })
                    || matches!(&event, ApiEvent::SoftInterruptInjected {
                        display_role, content: Some(_), ..
                    } if jcode_sdk::api::transcript::confirms_input(display_role.as_deref()))
                {
                    turn_retry.user_sent()
                } else {
                    turn_retry.observe(&event, std::time::Instant::now())
                };
                let retry_failure = match &event {
                    ApiEvent::Error { message, .. }
                        if matches!(
                            retry_decision,
                            jcode_sdk::RetryDecision::GaveUp {
                                exhausted: true,
                                ..
                            }
                        ) =>
                    {
                        Some(message.clone())
                    }
                    _ => None,
                };
                let closes_turn =
                    matches!(event, ApiEvent::Error { .. } | ApiEvent::TurnDone { .. });
                if closes_turn && !skills_loaded {
                    skills_loaded =
                        load_skill_catalog(&client, real_id, &session_id, None, &updates);
                }
                let refresh_usage = matches!(
                    event,
                    ApiEvent::RequestUsage { .. }
                        | ApiEvent::TurnDone { .. }
                        | ApiEvent::TurnStopped { .. }
                ) || (was_active && !turn_active);
                if has_budget
                    && ((was_active && !turn_active)
                        || (matches!(
                            event,
                            ApiEvent::ToolDone { .. } | ApiEvent::RequestUsage { .. }
                        ) && last_budget_read.elapsed() >= Duration::from_secs(15)))
                {
                    last_budget_read = std::time::Instant::now();
                    pending.push_back(SessionCommand::RuntimeCommand(budget_command, Vec::new()));
                }
                if let ApiEvent::BackgroundTasks { snapshot, .. } = &event {
                    tab_wait.observe_tasks(snapshot, std::time::Instant::now());
                }
                if !covered {
                    let _ = updates.send(Update::Event {
                        session_id: session_id.clone(),
                        event: namespace_event(event, &address),
                    });
                }
                if refresh_usage && let Some((refresh, _)) = &usage_queries {
                    let _ = refresh.try_send(());
                }
                if was_active && !turn_active {
                    held_pins_retry_at = std::time::Instant::now();
                    tab_wait.refresh(&client, real_id, &session_id, &updates);
                }
                match retry_decision {
                    jcode_sdk::RetryDecision::GaveUp {
                        attempts,
                        exhausted: true,
                    } if attempts > 0 => {
                        send_retry_phase(&updates, &session_id, String::new());
                        let _ = updates.send(Update::RecoveryPaused {
                            session_id: session_id.clone(),
                            attempts,
                            last_failure: retry_failure
                                .clone()
                                .unwrap_or_else(|| "unknown provider failure".into()),
                        });
                    }
                    jcode_sdk::RetryDecision::Cancelled => {
                        send_retry_phase(&updates, &session_id, String::new());
                    }
                    _ if closes_turn && turn_retry.pending().is_some() => {
                        let phase = retry_countdown_phase(&turn_retry, std::time::Instant::now())
                            .expect("pending retry has a countdown");
                        retry_countdown = Some(phase.clone());
                        send_retry_phase(&updates, &session_id, phase);
                    }
                    _ => {}
                }
            } else if client.is_closed() {
                if let Some(error) = client.disconnect_reason()
                    && disconnect::report_protocol_failure(&error, &session_id, &updates)
                {
                    return;
                }
                lost("runtime connection closed; reconnecting".into());
                break;
            } else if event_wait_started.elapsed() < Duration::from_millis(10) {
                // `EventStream::next_timeout` also returns `None` when its
                // receiver disconnects. In that case it returns immediately,
                // and an otherwise healthy client can turn this loop into a
                // full-core spin. Keep command latency low while placing a
                // firm ceiling on CPU use until the transport reconnects.
                if !reported_disconnected_events {
                    eprintln!(
                        "jcode desktop: event stream for {session_id} returned immediately; backing off"
                    );
                    reported_disconnected_events = true;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        drop(identity_lease);
        if address.host.is_some() {
            // A reachable SSH server whose API immediately closes should not
            // produce an unbounded rapid reconnect storm either.
            if wait_for_reconnect(&commands, &mut pending, reconnect_delay) == ReconnectWait::Stop {
                return;
            }
        }
    }
}
