//! One panel's connection thread: its command vocabulary, the handle the
//! coordinator keeps and the pieces the worker is built from.

pub(super) mod disconnect;
pub(super) mod events;
pub(super) mod history;
pub(super) mod oneshot;
pub(super) mod private_route;
pub(super) mod recovery;
mod route_pins;
pub(super) mod runtime_info;
pub(super) mod search;
pub(super) mod side_questions;
pub(super) mod spawn_profile;
pub(super) mod tab_wait;
pub(super) mod worker;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

use std::sync::mpsc::{Receiver, Sender, channel};

use jcode_sdk::JcodeClient;

use crate::harness::protocol::{Command, SessionOperation};
use crate::harness::remote::transport;
use crate::harness::session::worker::session_worker_with_transports;
use crate::harness::updates::UpdateSender;

#[derive(Clone, Default)]
pub(super) struct SessionTransports {
    pub(super) remote: transport::RemoteTransports,
    pub(super) live: Option<(String, PathBuf)>,
}

impl From<transport::RemoteTransports> for SessionTransports {
    fn from(remote: transport::RemoteTransports) -> Self {
        Self { remote, live: None }
    }
}

impl SessionTransports {
    pub(super) fn for_launch(requested: Option<String>, socket: Option<PathBuf>) -> Self {
        let live = requested
            .filter(|id| !super::remote::is_remote(id))
            .and_then(|id| {
                let socket =
                    socket.or_else(|| jcode_base::client_focus::socket_for_session(&id))?;
                Some((id, socket))
            });
        Self {
            live,
            ..Default::default()
        }
    }

    pub(super) fn socket_for(&self, id: &str) -> Option<&Path> {
        self.live
            .as_ref()
            .filter(|(target, _)| target == id)
            .map(|(_, path)| path.as_path())
    }

    pub(super) fn connect_local(
        &self,
        id: &str,
        client_name: &str,
    ) -> jcode_sdk::Result<JcodeClient> {
        let Some(socket) = self.socket_for(id) else {
            return super::local_runtime::connect(client_name);
        };
        if !socket.has_root() {
            return Err(jcode_sdk::Error::new(
                jcode_sdk::ErrorKind::InvalidOption,
                "Expected an absolute session socket path",
            ));
        }
        JcodeClient::connect_to_daemon(socket, super::local_runtime::local_options(client_name))
    }
}

pub(super) enum SessionCommand {
    RefreshRuntime,
    ReadContext {
        summary_only: bool,
        reply: async_channel::Sender<crate::harness::protocol::ContextInspection>,
    },
    GetCompactedHistory(usize),
    GetHistoryPage {
        before: Option<String>,
        clean_chat: bool,
    },
    GetHistoryImage(String),
    GetPromptPreviews {
        generation: u64,
        from: usize,
        limit: usize,
    },
    ResolveFileReferences {
        references: Vec<String>,
        reply: async_channel::Sender<Result<Vec<jcode_sdk::api::FileReferenceResolution>, String>>,
    },
    OpenFileReference {
        path: String,
        reply: async_channel::Sender<Result<jcode_sdk::api::FileReferencePreview, String>>,
    },
    ListSessionImages,
    TodoState,
    AckTodoFollowUp(jcode_sdk::todo::TodoEffects),
    AuthChanged(String),
    Send {
        client_id: Option<String>,
        content: String,
        images: Vec<(String, String)>,
        attachments: Vec<jcode_sdk::api::Attachment>,
        resume_cache_pause: bool,
    },
    SendSkill {
        content: String,
        images: Vec<(String, String)>,
        attachments: Vec<jcode_sdk::api::Attachment>,
        skill: String,
        resume_cache_pause: bool,
    },
    QueuePrompt(jcode_sdk::api::QueuedPrompt),
    RemoveQueuedPrompt(jcode_sdk::api::QueuedPrompt, bool),
    SetQueuedPromptEditing(String, bool),
    EditQueuedPrompt(
        String,
        String,
        Vec<(String, String)>,
        Vec<jcode_sdk::api::Attachment>,
    ),
    ReorderQueuedPrompts(Vec<String>),
    SetQueuedPromptMode(String, jcode_sdk::api::QueuedPromptMode),
    InterruptQueuedPrompt(String),
    InterruptQueuedPrompts {
        ids: Vec<String>,
        refresh_first: bool,
    },
    CancelQueuedPrompt(String),
    CancelRollout(String),
    /// Send a side question with its steering hidden from the transcript.
    SendSideQuestion {
        question: String,
        images: Vec<(String, String)>,
        legacy_archive: bool,
    },
    ContinueSideQuestion {
        question: String,
    },
    ReplaySideQuestionHistory,
    Cancel,
    RetryEgress,
    ForceStopTurn,
    BackgroundTool,
    WatchBackgroundTaskOutput(Option<String>),
    CancelBackgroundTask(String),
    AskResponse {
        request_id: String,
        attachment_id: u64,
        attempt_id: u64,
        response: jcode_sdk::AskResponse,
    },
    RoutingGateAnswer {
        gate_id: String,
        choice: jcode_sdk::RoutingGateChoice,
    },
    RoutingIntent(jcode_sdk::RoutingIntentAction),
    SetRoutingMultiplier {
        account: String,
        multiplier: Option<f64>,
    },
    RefreshRoutingView,
    UpdateRoutePin {
        attachment_id: u64,
        action: jcode_sdk::RoutingIntentAction,
    },
    Fork,
    ForkWithPrompt {
        prompt: String,
        internal: Sender<Command>,
    },
    SideQuestion {
        question: String,
        images: Vec<(String, String)>,
        internal: Sender<Command>,
    },
    RestoreSession,
    Transfer,
    SetModel(String),
    CancelPendingModel,
    RuntimeCommand(jcode_sdk::api::RuntimeCommand, Vec<String>),
    Operation(SessionOperation),
    Stop,
}

fn file_reference_request<T>(
    client: &JcodeClient,
    request: impl FnOnce() -> jcode_sdk::Result<T>,
) -> Result<T, String> {
    if !client.supports(jcode_sdk::api::FILE_REFERENCES_CAPABILITY) {
        return Err("The session host needs an update to verify file references.".into());
    }
    request().map_err(|error| match error.kind {
        jcode_sdk::ErrorKind::Harness(_) => error.message,
        _ => "Could not reach the session host. Reconnect and try again.".into(),
    })
}

pub(super) fn ensure_session_worker(
    workers: &mut HashMap<String, Sender<SessionCommand>>,
    session_id: String,
    updates: &UpdateSender,
    transports: &SessionTransports,
    clean_chat: bool,
) -> Sender<SessionCommand> {
    if let Some(worker) = workers.get(&session_id) {
        return worker.clone();
    }
    let tx = spawn_session_worker_with_view(session_id.clone(), updates, transports, clean_chat);
    workers.insert(session_id, tx.clone());
    tx
}

pub(super) fn spawn_session_worker(
    session_id: String,
    updates: &UpdateSender,
    transports: &SessionTransports,
) -> Sender<SessionCommand> {
    spawn_session_worker_with_view(session_id, updates, transports, false)
}

fn spawn_session_worker_with_view(
    session_id: String,
    updates: &UpdateSender,
    transports: &SessionTransports,
    clean_chat: bool,
) -> Sender<SessionCommand> {
    let (tx, rx) = channel::<SessionCommand>();
    let updates = updates.clone();
    let transports = transports.clone();
    std::thread::Builder::new()
        .name(format!("jcode-session-{session_id}"))
        .spawn(move || {
            session_worker_with_transports(session_id, rx, updates, None, transports, clean_chat)
        })
        .expect("spawn session worker");
    tx
}

pub(super) fn spawn_attached_session_worker(
    session_id: String,
    client: JcodeClient,
    updates: &UpdateSender,
    transports: &SessionTransports,
) -> Sender<SessionCommand> {
    let (tx, rx) = channel::<SessionCommand>();
    let updates = updates.clone();
    let transports = transports.clone();
    std::thread::Builder::new()
        .name(format!("jcode-session-{session_id}"))
        .spawn(move || {
            session_worker_with_transports(session_id, rx, updates, Some(client), transports, false)
        })
        .expect("spawn attached session worker");
    tx
}

pub(super) fn send_to_session_worker<F>(
    workers: &mut HashMap<String, Sender<SessionCommand>>,
    session_id: String,
    command: SessionCommand,
    mut spawn: F,
) where
    F: FnMut(String) -> Sender<SessionCommand>,
{
    let worker = workers
        .entry(session_id.clone())
        .or_insert_with(|| spawn(session_id.clone()))
        .clone();
    if let Err(error) = worker.send(command) {
        // A worker can disconnect between the map lookup and send. Replace it
        // and retain the user's message instead of silently dropping it.
        let worker = spawn(session_id.clone());
        workers.insert(session_id, worker.clone());
        let _ = worker.send(error.0);
    }
}

#[allow(clippy::large_enum_variant)]
pub(super) enum WorkerCommand {
    Command(SessionCommand),
    Idle,
    Disconnected,
}

pub(super) fn next_worker_command(
    commands: &Receiver<SessionCommand>,
    pending: &mut VecDeque<SessionCommand>,
) -> WorkerCommand {
    if let Some(command) = pending.pop_front() {
        return WorkerCommand::Command(command);
    }
    match commands.try_recv() {
        Ok(command) => WorkerCommand::Command(command),
        Err(std::sync::mpsc::TryRecvError::Empty) => WorkerCommand::Idle,
        Err(std::sync::mpsc::TryRecvError::Disconnected) => WorkerCommand::Disconnected,
    }
}

// Existing socket-pair tests need no live transport pool.
