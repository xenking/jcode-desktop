//! The vocabulary between the UI and the harness threads: what flows up as
//! `Update`s and what the UI asks for as `Command`s.

use std::collections::HashMap;
use std::path::PathBuf;

use jcode_sdk::{ApiEvent, JcodeClient, SessionInfo};

pub use jcode_sdk::HistoryPage as BoundedHistoryPage;

/// Internal key for a gallery metadata reply carried over the image update path.
pub const SESSION_IMAGE_LIST_KEY: &str = "__session_image_list__";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SideQuestionTopic {
    pub session_id: String,
    pub question: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SideQuestionTurn {
    pub question: String,
    pub answer: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SideQuestionThread {
    pub session: SessionInfo,
    pub turns: Vec<SideQuestionTurn>,
}

/// An attached runtime's exact pins and model/account choices. The attachment
/// ID prevents a click from being replayed against a replacement connection.
#[derive(Debug, Clone)]
pub struct RoutePinView {
    pub attachment_id: u64,
    pub effective: Option<jcode_sdk::RoutingRoutePin>,
    pub server: Option<jcode_sdk::RoutingRoutePin>,
    pub routes: Result<Vec<jcode_sdk::ModelRouteInfo>, String>,
}

/// Where the link to one machine's Desktop state stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkStatus {
    Connecting,
    Connected,
    /// The connection dropped or could not be made; reconnecting by itself.
    Lost,
    /// That machine's Jcode lacks Desktop state. Desktop never restarts it:
    /// the owner updates Jcode there, and Desktop keeps working without sync.
    NeedsUpdate,
}

/// What a machine's daemon tells this Desktop about the shared state.
#[derive(Clone, Debug, PartialEq)]
pub enum MachineStateEvent {
    /// Everything held, after connecting, reconnecting or falling behind.
    Snapshot(jcode_sdk::desktop_state::DesktopStateSnapshot),
    /// Another Desktop changed the state.
    Changed {
        rev: u64,
        device: String,
        entries: Vec<jcode_sdk::api::DesktopStateEntry>,
    },
}

#[derive(Clone, Debug)]
pub struct DraftModelCatalog {
    pub current: Option<String>,
    pub routes: Vec<jcode_sdk::ModelRouteInfo>,
}

/// Updates flowing from the harness threads into the UI.
#[derive(Debug)]
pub enum Update {
    /// A machine's state link changed. `host` is `None` for this machine.
    MachineLink {
        host: Option<String>,
        status: LinkStatus,
    },
    /// The sessions a paired machine reports, addressed as that machine's own
    /// (`paired://<id>/<session>`), or why they could not be listed.
    MachineSessions {
        host: String,
        result: Result<Vec<SessionInfo>, String>,
    },
    /// A paired session's durable checklist, addressed in the machine namespace.
    RemoteCatalogTodo {
        session_id: String,
        rows: Vec<(String, String)>,
        unfinished: Option<UnfinishedSession>,
    },
    MachineWorkerFacts {
        host: String,
        workers: HashMap<String, jcode_sdk::WorkerMeta>,
    },
    MachineAccounts {
        host: String,
        accounts: Option<Vec<crate::accounts::Account>>,
    },
    MachineState {
        host: Option<String>,
        event: MachineStateEvent,
    },
    /// The outcome of a `PutMachineState`, named by the caller's `token`.
    MachineStatePut {
        host: Option<String>,
        token: u64,
        result: Result<jcode_sdk::desktop_state::DesktopStatePut, String>,
    },
    SessionUsage {
        session_id: String,
        totals: Option<jcode_sdk::UsageTotals>,
    },
    DraftModels {
        current: Option<String>,
        routes: Vec<jcode_sdk::ModelRouteInfo>,
    },
    RemoteDraftModels {
        request_id: String,
        result: Result<DraftModelCatalog, String>,
    },
    /// The skills a remote draft's machine offers in `working_dir`, as
    /// `/skills` listing entries.
    RemoteDraftSkills {
        request_id: String,
        working_dir: Option<String>,
        result: Result<Vec<serde_json::Value>, String>,
    },
    /// Connection lifecycle status line, shown until connected.
    Status(String),
    /// A local startup draft is waiting for its next connection attempt.
    StartupRetry(String),
    /// Remote status persists independently of local runtime startup.
    RemoteStatus {
        host: String,
        message: String,
        request_id: Option<String>,
        failed: bool,
        /// Set when a paired machine failed to connect. The owner-facing
        /// sentence comes from it, not from `message`.
        failure: Option<crate::connect_failure::ConnectFailure>,
    },
    RemoteSessions {
        request_id: u64,
        result: Result<Vec<SessionInfo>, String>,
    },
    RemoteProjectDirectories {
        request_id: u64,
        result: Result<Vec<String>, String>,
    },
    /// The runtime is up and reachable.
    Connected,
    /// Preserve an older TUI's resolved endpoint across this window's reloads.
    SessionSocket(PathBuf),
    /// The initial session list, fetched in the background.
    Sessions {
        sessions: Vec<SessionInfo>,
    },
    CatalogTodos(CatalogTodos),
    /// Facts read from each swarm worker's own record: model, effort, spend
    /// and live phase. Sent before the catalog that lists those workers, so a
    /// sidebar row never renders without its model.
    WorkerFacts {
        workers: HashMap<String, jcode_sdk::WorkerMeta>,
    },
    /// A session was created (in reply to `Command::CreateSession`).
    SessionCreated {
        session: SessionInfo,
        /// Correlates the startup draft without consuming another creation.
        request_id: Option<String>,
    },
    /// A session was forked from an existing panel. `prompt` is the question
    /// the fork was opened with: the harness has already delivered it to the
    /// child, so the panel echoes it instead of the runtime replaying it.
    SessionForked {
        session: SessionInfo,
        prompt: Option<String>,
    },
    /// A `/btw` side question started in a hidden fork of `parent_session_id`.
    /// The answer streams as ordinary events for the child session; it must
    /// never open a tab of its own.
    SideQuestionStarted {
        parent_session_id: String,
        session: SessionInfo,
        question: String,
    },
    SideQuestionHistory {
        parent_session_id: String,
        request_id: u64,
        result: Result<Vec<SideQuestionTopic>, String>,
    },
    SideQuestionOpened {
        parent_session_id: String,
        request_id: u64,
        result: Result<SideQuestionThread, String>,
    },
    /// History fetched for a session after attach.
    History {
        session_id: String,
        messages: Vec<jcode_sdk::HistoryMessage>,
        images: Vec<jcode_sdk::RenderedImage>,
    },
    HistoryPage {
        session_id: String,
        result: Result<jcode_sdk::ApiEvent, String>,
    },
    BoundedHistory {
        session_id: String,
        clean_chat: Option<bool>,
        page: BoundedHistoryPage,
    },
    RewoundHistory {
        session_id: String,
        page: BoundedHistoryPage,
        bounded: bool,
    },
    BoundedHistoryPage {
        session_id: String,
        clean_chat: bool,
        result: Result<BoundedHistoryPage, String>,
    },
    HistoryImage {
        session_id: String,
        key: String,
        result: Result<String, String>,
    },
    /// Text-only owner prompt previews from ordinal `from` (see
    /// [`Command::GetPromptPreviews`]).
    PromptPreviews {
        session_id: String,
        generation: u64,
        from: usize,
        result: Result<PromptPreviewPage, String>,
    },
    /// A streaming event for one session. The worker supplies the session id
    /// because some important events (notably errors) do not include one.
    Event {
        session_id: String,
        event: ApiEvent,
    },
    /// A local attachment control, not transcript activity.
    MobileSessionClose(super::MobileSessionClose),
    /// Sending a message failed before the harness accepted it.
    SendFailed {
        session_id: String,
        client_id: Option<String>,
        reason: String,
    },
    /// A steer is acknowledged synchronously. Ordinary prompts still await MessageAccepted.
    MessageSubmitted {
        session_id: String,
        steering_id: Option<String>,
    },
    AskAttachment {
        session_id: String,
        attachment_id: u64,
        pending_ask_ids: Option<Vec<String>>,
    },
    /// The server accepted or rejected a specific attempt to answer an ask.
    AskResponseSettled {
        session_id: String,
        request_id: String,
        attempt_id: u64,
        result: Result<(), AskResponseError>,
    },
    /// Delivery of a routing gate answer succeeded or failed. Success does not
    /// confirm that the daemon applied it; wait for a gate update or closure.
    RoutingGateAnswerSettled {
        session_id: String,
        gate_id: String,
        result: Result<(), String>,
    },
    /// The text reply to a routing intent, or why it failed.
    RoutingIntentReply {
        session_id: String,
        result: Result<String, String>,
    },
    /// The updated routing view after setting or clearing an account's
    /// multiplier override, or why it failed.
    RoutingMultiplierResult {
        session_id: String,
        result: Result<jcode_sdk::api::RoutingView, String>,
    },
    SessionRoutingView {
        session_id: String,
        result: Result<jcode_sdk::api::RoutingView, String>,
    },
    RoutePins {
        session_id: String,
        result: Result<RoutePinView, String>,
    },
    RoutePinAttachment {
        session_id: String,
        attachment_id: Option<u64>,
    },
    RoutePinSettled {
        session_id: String,
        attachment_id: u64,
        result: Result<(), String>,
    },
    CommandFailed {
        session_id: String,
        reason: String,
    },
    /// The daemon refused to accept a skill suggestion, usually because a
    /// turn is running. The suggestion row comes back for a retry.
    SkillAcceptRefused {
        session_id: String,
        suggestion_id: String,
        reason: String,
    },
    /// Automatic retry of a failed turn gave up after `attempts` retries. The
    /// turn stays failed until someone retries or sends a message.
    RecoveryPaused {
        session_id: String,
        attempts: u32,
        /// The provider failure the last retry ended with.
        last_failure: String,
    },
    QueueMutationCapability {
        session_id: String,
        supported: bool,
    },
    QueueEditingCapability {
        session_id: String,
        supported: bool,
    },
    QueuedPromptEdited {
        session_id: String,
        prompt_id: String,
        result: Result<jcode_sdk::api::QueuedPromptEditOutcome, String>,
    },
    QueueRemovalSettled {
        session_id: String,
        prompt: jcode_sdk::api::QueuedPrompt,
        edit: bool,
        result: Result<jcode_sdk::api::QueuedPromptRemovalOutcome, String>,
    },
    QueuePromptFailed {
        session_id: String,
        client_id: String,
        reason: String,
    },
    QueueInterruptMissing {
        session_id: String,
        ids: Vec<String>,
    },
    /// A reasoning effort request finished. `error` is the provider's refusal.
    EffortSettled {
        session_id: String,
        effort: String,
        error: Option<String>,
    },
    SpeedSettled {
        session_id: String,
        serial: u64,
        result: Result<jcode_sdk::api::SpeedMode, String>,
    },
    /// Reply to `Command::TodoState`. `None` when the runtime cannot serve
    /// todo state (an older bridge) or the read failed.
    TodoState {
        session_id: String,
        state: Option<jcode_sdk::todo::TodoSnapshot>,
    },
    TabWaitingState {
        session_id: String,
        waiting: bool,
    },
    /// Identity reported by the connected daemon, or None when unavailable.
    OpenrigHostIdentity {
        session_id: String,
        self_host_id: Option<String>,
    },
    /// A per-session connection died.
    SessionLost {
        session_id: String,
        reason: String,
    },
    /// The local runtime cannot reattach the session; the panel may replace it.
    SessionMissing {
        session_id: String,
        reason: String,
        unaccepted_files: Vec<(String, Vec<jcode_sdk::api::Attachment>)>,
    },
    /// The machine answered and does not have this session, in its list or on
    /// disk. Retrying cannot help: the panel and its list entry go away.
    SessionGone {
        session_id: String,
    },
    /// The runtime could not list its models (the request failed, not "no
    /// accounts"). The picker shows the error instead of an empty list.
    ModelCatalogFailed {
        session_id: String,
        reason: String,
    },
    /// Stored messages while waiting for a live owner, not an attachment.
    SessionAttachPreview {
        session_id: String,
        messages: Vec<jcode_sdk::HistoryMessage>,
    },
    /// The daemon is still publishing the live session's runtime.
    SessionAttaching {
        session_id: String,
    },
    /// The gateway answered, but has no free slot for this session yet.
    SessionWaitingForCapacity {
        session_id: String,
    },
    /// A per-session connection was established again.
    SessionConnected {
        session_id: String,
    },
    /// A session was bookmarked or unbookmarked. A label also names it.
    SessionSaved {
        session_id: String,
        saved: bool,
        label: Option<String>,
    },
    /// The daemon rejected a bookmark change for a live session.
    SessionSaveFailed {
        session_id: String,
        saved: bool,
        error: String,
    },
    /// The control connection died; the bridge will retry.
    Disconnected {
        reason: String,
    },
    /// Reply to `Command::SearchSessions`. `generation` identifies the query so
    /// the UI can ignore answers it has already typed past.
    SessionSearch {
        query: String,
        generation: u64,
        result: Result<jcode_sdk::SessionSearchResults, String>,
        elapsed_ms: f64,
    },
}

/// Commands flowing from the UI into the bridge.
pub enum Command {
    /// Final UI handle dropped. Stop workers, including their SSH transports.
    Shutdown,
    /// Start (once) the Desktop state link to a machine: `None` is this one,
    /// `Some` a paired machine's host. Machines are attached when needed.
    AttachMachine {
        host: Option<String>,
    },
    /// Write changes to a machine's Desktop state on top of `expected_rev`.
    /// The answer is `Update::MachineStatePut` carrying `token`.
    PutMachineState {
        host: Option<String>,
        token: u64,
        expected_rev: u64,
        changes: Vec<jcode_sdk::api::DesktopStateChange>,
    },
    RefreshSessions,
    SetCatalogForeground(bool),
    /// Search every stored session's titles and transcripts. Answers with
    /// `Update::SessionSearch` carrying the same `generation`.
    SearchSessions {
        query: String,
        generation: u64,
        /// The exact devices to query, in display order. None means local.
        sources: Vec<Option<String>>,
    },
    RefreshRuntime {
        session_id: String,
    },
    LoadRemoteDraftModels {
        request_id: String,
    },
    /// Ask the draft's machine which skills a session in `working_dir` would
    /// offer, before that session exists.
    LoadRemoteDraftSkills {
        request_id: String,
        working_dir: Option<String>,
    },
    /// Credentials for `provider` changed. Tell the daemon on this session's
    /// own connection: the post-login model switch is session-local, so a
    /// notification from any other connection never moves this session.
    AuthChanged {
        session_id: String,
        provider: String,
    },
    CreateSession {
        working_dir: Option<String>,
        request_id: Option<String>,
    },
    /// Create a native session on an SSH host. Paths are sent in SDK JSON,
    /// never interpolated into an SSH command or interpreted locally.
    CreateRemoteSession {
        host: String,
        working_dir: Option<String>,
        request_id: Option<String>,
    },
    ListRemoteSessions {
        host: String,
        request_id: u64,
    },
    ListRemoteProjectDirectories {
        host: String,
        directory: String,
        request_id: u64,
    },
    /// Open a dedicated connection for this session (attach + stream).
    WatchClean {
        session_id: String,
    },
    Watch {
        session_id: String,
    },
    GetCompactedHistory {
        session_id: String,
        visible_messages: usize,
    },
    GetHistoryPage {
        session_id: String,
        clean_chat: bool,
        before: Option<String>,
    },
    GetHistoryImage {
        session_id: String,
        key: String,
    },
    /// Owner prompt text for rail markers of history not paged in yet. The
    /// session's own worker answers, so local and remote hosts never mix.
    GetPromptPreviews {
        session_id: String,
        /// Echoed in the reply so the panel can drop answers it reset.
        generation: u64,
        from: usize,
        limit: usize,
    },
    ListSessionImages {
        session_id: String,
    },
    /// Drop a session's dedicated connection.
    Unwatch {
        session_id: String,
    },
    Send {
        session_id: String,
        client_id: Option<String>,
        content: String,
        images: Vec<(String, String)>,
        attachments: Vec<jcode_sdk::api::Attachment>,
    },
    SendSkill {
        session_id: String,
        content: String,
        images: Vec<(String, String)>,
        attachments: Vec<jcode_sdk::api::Attachment>,
        skill: String,
    },
    SendAfterCachePause {
        session_id: String,
        content: String,
        images: Vec<(String, String)>,
        attachments: Vec<jcode_sdk::api::Attachment>,
        skill: Option<String>,
    },
    QueuePrompt {
        session_id: String,
        prompt: jcode_sdk::api::QueuedPrompt,
    },
    RemoveQueuedPrompt {
        session_id: String,
        prompt: jcode_sdk::api::QueuedPrompt,
        edit: bool,
    },
    /// Hold a queued prompt open for editing, or release the hold.
    SetQueuedPromptEditing {
        session_id: String,
        prompt_id: String,
        editing: bool,
    },
    /// Replace a still-queued prompt in place.
    EditQueuedPrompt {
        session_id: String,
        prompt_id: String,
        content: String,
        images: Vec<(String, String)>,
        attachments: Vec<jcode_sdk::api::Attachment>,
    },
    ReorderQueuedPrompts {
        session_id: String,
        order: Vec<String>,
    },
    SetQueuedPromptMode {
        session_id: String,
        client_id: String,
        mode: jcode_sdk::api::QueuedPromptMode,
    },
    InterruptQueuedPrompt {
        session_id: String,
        client_id: String,
    },
    InterruptQueuedPrompts {
        session_id: String,
        ids: Vec<String>,
        refresh_first: bool,
    },
    CancelQueuedPrompt {
        session_id: String,
        client_id: String,
    },
    CancelRollout {
        session_id: String,
        rollout_id: String,
    },
    Cancel {
        session_id: String,
    },
    RetryEgress {
        session_id: String,
    },
    ForceStopTurn {
        session_id: String,
    },
    /// Move the running tool call to the background (the TUI's Alt+B).
    BackgroundTool {
        session_id: String,
    },
    WatchBackgroundTaskOutput {
        session_id: String,
        task_id: Option<String>,
    },
    CancelBackgroundTask {
        session_id: String,
        task_id: String,
    },
    /// Answer an `ask` tool request. `AskResponse::default()` declines.
    AskResponse {
        session_id: String,
        request_id: String,
        attachment_id: u64,
        attempt_id: u64,
        response: jcode_sdk::AskResponse,
    },
    /// Answer a routing spending-limit gate.
    RoutingGateAnswer {
        session_id: String,
        gate_id: String,
        choice: jcode_sdk::RoutingGateChoice,
    },
    /// Set or read a routing intent for the session.
    RoutingIntent {
        session_id: String,
        action: jcode_sdk::RoutingIntentAction,
    },
    /// Set or clear one account's capacity multiplier override on the
    /// session's runtime: the paired host for a paired session, else the local
    /// daemon. `None` returns the account to its plan's multiplier.
    SetRoutingMultiplier {
        session_id: String,
        account: String,
        multiplier: Option<f64>,
    },
    RefreshSessionRoutingView {
        session_id: String,
    },
    UpdateRoutePin {
        session_id: String,
        attachment_id: u64,
        action: jcode_sdk::RoutingIntentAction,
    },
    Fork {
        session_id: String,
    },
    ForkWithPrompt {
        session_id: String,
        prompt: String,
    },
    /// `/btw`: answer `question` in a hidden fork so the source session's
    /// transcript and prompt cache stay untouched.
    SideQuestion {
        session_id: String,
        question: String,
        images: Vec<(String, String)>,
    },
    ListSideQuestions {
        parent_session_id: String,
        request_id: u64,
    },
    OpenSideQuestion {
        parent_session_id: String,
        session_id: String,
        request_id: u64,
    },
    ContinueSideQuestion {
        session_id: String,
        question: String,
    },
    /// Drop the connection to a dismissed side-question fork. The archived
    /// session stays on disk.
    DismissSideQuestion {
        session_id: String,
    },
    PromoteSideQuestion {
        session_id: String,
    },
    /// Compatibility path for a side question created as a legacy archive.
    RestoreSideQuestion {
        session_id: String,
    },
    Transfer {
        session_id: String,
    },
    /// Read the session's todo state for the auto-poke/quality-gate policy.
    /// Answered with `Update::TodoState`.
    TodoState {
        session_id: String,
    },
    /// Read a plan for the sidebar without owning or attaching to its session.
    ReadTodoSnapshot {
        session_id: String,
        reply: async_channel::Sender<Option<jcode_sdk::todo::TodoSnapshot>>,
    },
    ListDirectory {
        session_id: String,
        expected_root: String,
        path: String,
        reply: async_channel::Sender<Result<Vec<jcode_sdk::api::DirectoryEntry>, String>>,
    },
    ReadFile {
        session_id: String,
        expected_root: String,
        path: String,
        reply: async_channel::Sender<Result<String, String>>,
    },
    ResolveFileReferences {
        session_id: String,
        references: Vec<String>,
        reply: async_channel::Sender<Result<Vec<jcode_sdk::api::FileReferenceResolution>, String>>,
    },
    OpenFileReference {
        session_id: String,
        path: String,
        reply: async_channel::Sender<Result<jcode_sdk::api::FileReferencePreview, String>>,
    },
    ReadContextBreakdown {
        target: ContextBreakdownTarget,
        reply: async_channel::Sender<ContextInspection>,
    },
    ShakeTools {
        session_id: String,
        action: jcode_sdk::api::ShakeToolsAction,
        reply: async_channel::Sender<Result<jcode_sdk::api::ShakeToolsResult, String>>,
    },
    /// Set this session's auto-compaction limit. `None` restores the
    /// configured limit. The reply carries the limit now in effect.
    SetCompactionThreshold {
        session_id: String,
        threshold_tokens: Option<u64>,
        reply: async_channel::Sender<Result<Option<u64>, String>>,
    },
    /// Apply the persistent effects of a follow-up decision.
    AckTodoFollowUp {
        session_id: String,
        effects: jcode_sdk::todo::TodoEffects,
    },
    SetModel {
        session_id: String,
        model: String,
    },
    /// Withdraw a model switch the daemon queued behind the running turn.
    CancelPendingModel {
        session_id: String,
    },
    RuntimeCommand {
        session_id: String,
        command: jcode_sdk::api::RuntimeCommand,
        args: Vec<String>,
    },
    SessionOperation {
        session_id: String,
        operation: SessionOperation,
    },
    /// Pin (bookmark) or unpin a session from the sidebar, open or not. Open
    /// sessions reuse their worker; history rows use a short-lived connection
    /// so pinning never leaves a closed session attached.
    SetSessionSaved {
        session_id: String,
        saved: bool,
    },
    /// Retain a fork child connection and queue its first prompt after adoption.
    ForkedInternal {
        session: SessionInfo,
        client: JcodeClient,
        prompt: String,
    },
    /// Retain a side-question child connection and queue its question.
    SideQuestionInternal {
        parent_session_id: String,
        session: SessionInfo,
        client: JcodeClient,
        question: String,
        images: Vec<(String, String)>,
    },
    /// Internal handoff from the asynchronous creator back to the bridge loop.
    CreatedInternal {
        session: SessionInfo,
        client: JcodeClient,
        request_id: Option<String>,
    },
}

#[derive(Debug, Default)]
pub struct ContextInspection {
    pub breakdown: Option<jcode_sdk::api::ContextBreakdown>,
    pub shake_supported: bool,
}

#[derive(Debug)]
pub enum ContextBreakdownTarget {
    Session(String),
    SessionMeter(String),
    Draft {
        model: Option<String>,
        cwd: Option<String>,
    },
}

#[derive(Clone, Debug)]
pub enum SessionOperation {
    Clear,
    Compact,
    SetEffort(String),
    SetModelWithEffort {
        model: String,
        effort: String,
    },
    SetSpeed {
        serial: u64,
        mode: jcode_sdk::api::SpeedMode,
    },
    SetModelWithSpeed {
        model: String,
        effort: Option<String>,
        serial: u64,
        mode: jcode_sdk::api::SpeedMode,
    },
    Rename(Option<String>),
    /// Bookmark (`true`) or unbookmark. A label also becomes the title.
    SetSaved(bool, Option<String>),
    SetSpawnGrant {
        target_session_id: String,
        grant: jcode_session_types::SpawnGrantEdit,
        reply: async_channel::Sender<Result<(), String>>,
    },
    Rewind(usize),
    RewindTranscript(jcode_sdk::api::RewindAnchor),
    RewindUndo,
    /// The user acted on an agent applet instance.
    AppletAction {
        instance: String,
        action: jcode_applet_types::Action,
        state: serde_json::Value,
        source_key: Option<String>,
    },
    /// The user closed an agent applet instance.
    CloseApplet(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnfinishedTodo {
    pub content: String,
    pub status: String,
    pub group: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnfinishedSession {
    pub session_id: String,
    pub title: String,
    pub working_dir: Option<String>,
    pub todos: Vec<UnfinishedTodo>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CatalogTodos {
    /// Compact display rows from the same read that produced sidebar progress.
    pub rows: HashMap<String, Vec<(String, String)>>,
    pub progress: HashMap<String, (usize, usize)>,
    pub unfinished: Vec<UnfinishedSession>,
}

#[derive(Clone, Debug)]
pub enum AskResponseError {
    Stale,
    ConnectionChanged,
    Failed(String),
}

/// One bounded window of owner prompt previews plus the session's total.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptPreviewPage {
    pub total: usize,
    pub previews: Vec<jcode_sdk::PromptPreview>,
}
