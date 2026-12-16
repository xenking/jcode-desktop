//! One Desktop state link per machine: this one and each paired one.
//!
//! A link is a dedicated connection to the machine's daemon that holds the
//! Desktop state the daemon keeps for every Desktop attached to it. It reports
//! one status per machine, taken from a real connect and capability check, and
//! forwards what the daemon holds and what other Desktops change. Links start
//! when asked (`Command::AttachMachine`), never at startup for every machine,
//! and a machine that cannot sync does not stop its sessions from working.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jcode_sdk::api::DesktopStateChange;
use jcode_sdk::desktop_state::{DesktopStateSync, DesktopStateWriter, SyncEvent, SyncOptions};
use jcode_sdk::{ErrorKind, JcodeClient};

use crate::harness::protocol::{
    LinkStatus, MachineStateEvent, UnfinishedSession, UnfinishedTodo, Update,
};
use crate::harness::updates::UpdateSender;

/// The one space every Desktop of a machine shares in that machine's daemon.
const SPACE: &str = "desktop";

/// How often a paired machine is asked which sessions it has.
const DISCOVER_EVERY: Duration = Duration::from_secs(20);

/// A session whose record has not changed has its checklist read this rarely:
/// a checklist edited from outside its session leaves the record alone.
const IDLE_TODO_REFRESH_AFTER: Duration = DISCOVER_EVERY.saturating_mul(30);

/// The newest sessions a paired machine lists, as the local catalog does.
const DISCOVER_LIMIT: u32 = 100;

/// How long a daemon without Desktop state waits before being asked again, in
/// case its owner has updated Jcode there meanwhile.
const RECHECK_UNSUPPORTED: Duration = Duration::from_secs(30);

type Connector = Arc<dyn Fn() -> jcode_sdk::Result<JcodeClient> + Send + Sync>;

struct Link {
    writer: Arc<Mutex<Option<DesktopStateWriter>>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Link {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

/// The machines this Desktop has attached, by host (`None` is this machine).
pub(super) struct MachineLinks {
    links: HashMap<Option<String>, Link>,
    updates: UpdateSender,
    device: String,
    options: SyncOptions,
    recheck: Duration,
    discover_every: Duration,
    idle_todo_refresh_after: Duration,
}

impl MachineLinks {
    pub(super) fn new(updates: UpdateSender) -> Self {
        Self::with_options(updates, SyncOptions::default(), RECHECK_UNSUPPORTED)
    }

    pub(super) fn with_options(
        updates: UpdateSender,
        options: SyncOptions,
        recheck: Duration,
    ) -> Self {
        Self {
            links: HashMap::new(),
            updates,
            device: format!(
                "desktop-{}",
                &uuid::Uuid::new_v4().simple().to_string()[..8]
            ),
            options,
            recheck,
            discover_every: DISCOVER_EVERY,
            idle_todo_refresh_after: IDLE_TODO_REFRESH_AFTER,
        }
    }

    #[cfg(test)]
    pub(super) fn discovering_every(mut self, every: Duration) -> Self {
        self.discover_every = every;
        self
    }

    #[cfg(test)]
    pub(super) fn refreshing_idle_todos_after(mut self, age: Duration) -> Self {
        self.idle_todo_refresh_after = age;
        self
    }

    /// Start the link to `host` unless it is running. `connect` makes one new
    /// connection to that machine's daemon.
    pub(super) fn attach(&mut self, host: Option<String>, connect: Connector) {
        self.attach_inner(host, connect, true);
    }

    pub(super) fn attach_accounts(&mut self, host: String, connect: Connector) {
        self.attach_inner(Some(host), connect, false);
    }

    fn attach_inner(&mut self, host: Option<String>, connect: Connector, sync_state: bool) {
        if self.links.contains_key(&host) {
            return;
        }
        let link = Link {
            writer: Arc::new(Mutex::new(None)),
            stop: Arc::new(AtomicBool::new(false)),
        };
        let connection_generation = Arc::new(AtomicU64::new(0));
        let run = Run {
            host: host.clone(),
            connect,
            updates: self.updates.clone(),
            device: self.device.clone(),
            options: self.options,
            recheck: self.recheck,
            writer: Arc::clone(&link.writer),
            stop: Arc::clone(&link.stop),
            connection_generation: Arc::clone(&connection_generation),
            seen_snapshot: AtomicBool::new(false),
        };
        if let Some(paired) = host.clone() {
            let accounts_host = paired.clone();
            let accounts_connect = Arc::clone(&run.connect);
            let accounts_updates = self.updates.clone();
            let accounts_stop = Arc::clone(&link.stop);
            std::thread::Builder::new()
                .name("jcode-machine-accounts".into())
                .spawn(move || {
                    let mut client = None;
                    while !accounts_stop.load(Ordering::Acquire) {
                        let accounts = poll_accounts(&mut client, &accounts_connect);
                        if accounts_updates
                            .send(Update::MachineAccounts {
                                host: accounts_host.clone(),
                                accounts,
                            })
                            .is_err()
                        {
                            return;
                        }
                        let until = Instant::now() + Duration::from_secs(60);
                        while Instant::now() < until && !accounts_stop.load(Ordering::Acquire) {
                            std::thread::sleep(Duration::from_millis(100));
                        }
                    }
                })
                .expect("spawn machine account thread");
            if !sync_state {
                self.links.insert(host, link);
                return;
            }
            // The machine's own sessions, so its section lists what it has and
            // not only what is open here. Failures are reported, not hidden.
            let discover = Discover {
                host: paired,
                connect: Arc::clone(&run.connect),
                updates: self.updates.clone(),
                every: self.discover_every,
                idle_todo_refresh_after: self.idle_todo_refresh_after,
                stop: Arc::clone(&link.stop),
                connection_generation,
            };
            std::thread::Builder::new()
                .name("jcode-machine-sessions".into())
                .spawn(move || discover.run())
                .expect("spawn machine session discovery thread");
        }
        std::thread::Builder::new()
            .name("jcode-machine-link".into())
            .spawn(move || run.supervise())
            .expect("spawn machine link thread");
        self.links.insert(host, link);
    }

    /// Write `changes` and report the outcome as `Update::MachineStatePut`.
    pub(super) fn put(
        &self,
        host: Option<String>,
        token: u64,
        expected_rev: u64,
        changes: Vec<DesktopStateChange>,
    ) {
        let writer = self
            .links
            .get(&host)
            .and_then(|link| link.writer.lock().ok()?.clone());
        let updates = self.updates.clone();
        std::thread::spawn(move || {
            let result = match writer {
                Some(writer) => writer
                    .put(expected_rev, changes)
                    .map_err(|error| error.to_string()),
                None => Err("not connected".to_owned()),
            };
            let _ = updates.send(Update::MachineStatePut {
                host,
                token,
                result,
            });
        });
    }
}

pub(super) fn poll_accounts(
    client: &mut Option<JcodeClient>,
    connect: &Connector,
) -> Option<Vec<crate::accounts::Account>> {
    if client.is_none() {
        *client = connect().ok();
    }
    let reply = client
        .as_ref()?
        .request(jcode_sdk::api::ApiRequest::GetAccountUsage);
    match reply {
        Ok(reply) => match reply.event {
            jcode_sdk::ApiEvent::AccountUsage {
                anthropic,
                openai,
                providers,
            } => Some(crate::accounts::from_remote_usage(
                anthropic, openai, providers,
            )),
            _ => {
                *client = None;
                None
            }
        },
        Err(_) => {
            *client = None;
            None
        }
    }
}

struct Run {
    host: Option<String>,
    connect: Connector,
    updates: UpdateSender,
    device: String,
    options: SyncOptions,
    recheck: Duration,
    writer: Arc<Mutex<Option<DesktopStateWriter>>>,
    stop: Arc<AtomicBool>,
    connection_generation: Arc<AtomicU64>,
    seen_snapshot: AtomicBool,
}

impl Run {
    fn status(&self, status: LinkStatus) -> bool {
        self.updates
            .send(Update::MachineLink {
                host: self.host.clone(),
                status,
            })
            .is_ok()
    }

    fn supervise(self) {
        if !self.status(LinkStatus::Connecting) {
            return;
        }
        while !self.stop.load(Ordering::Acquire) {
            let connect = Arc::clone(&self.connect);
            let sync =
                DesktopStateSync::start(move || connect(), SPACE, &self.device, self.options);
            if let Ok(mut current) = self.writer.lock() {
                *current = Some(sync.writer());
            }
            let unsupported = self.forward(&sync);
            if let Ok(mut current) = self.writer.lock() {
                *current = None;
            }
            if !unsupported {
                return;
            }
            // Not syncing, but worth asking again later without a restart.
            let until = Instant::now() + self.recheck;
            while Instant::now() < until && !self.stop.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    /// Relay the sync's events until it reports an unsupported daemon (returns
    /// true) or this link is stopped or the UI is gone (false).
    fn forward(&self, sync: &DesktopStateSync) -> bool {
        loop {
            if self.stop.load(Ordering::Acquire) {
                return false;
            }
            let Some(event) = sync.recv_timeout(Duration::from_millis(100)) else {
                continue;
            };
            let delivered = match event {
                SyncEvent::Snapshot(snapshot) => {
                    if self.seen_snapshot.swap(true, Ordering::AcqRel) {
                        self.connection_generation.fetch_add(1, Ordering::AcqRel);
                    }
                    self.status(LinkStatus::Connected)
                        && self
                            .updates
                            .send(Update::MachineState {
                                host: self.host.clone(),
                                event: MachineStateEvent::Snapshot(snapshot),
                            })
                            .is_ok()
                }
                SyncEvent::Changed {
                    rev,
                    device,
                    entries,
                } => self
                    .updates
                    .send(Update::MachineState {
                        host: self.host.clone(),
                        event: MachineStateEvent::Changed {
                            rev,
                            device,
                            entries,
                        },
                    })
                    .is_ok(),
                // A machine that has not synced yet and cannot be reached reads as
                // lost too: there is no separate "never" state.
                SyncEvent::Lost(_) => self.status(LinkStatus::Lost),
                SyncEvent::Unsupported(error) => {
                    debug_assert_eq!(error.kind, ErrorKind::UnsupportedCapability);
                    return self.status(LinkStatus::NeedsUpdate);
                }
            };
            if !delivered {
                return false;
            }
        }
    }
}

/// Lists a paired machine's sessions now and then, each time on a new
/// connection, and reports every outcome.
struct Discover {
    host: String,
    connect: Connector,
    updates: UpdateSender,
    every: Duration,
    idle_todo_refresh_after: Duration,
    stop: Arc<AtomicBool>,
    connection_generation: Arc<AtomicU64>,
}

impl Discover {
    fn run(self) {
        let address = crate::harness::remote::SessionAddress {
            host: Some(self.host.clone()),
            session_id: String::new(),
        };
        let mut todo_versions = HashMap::<String, (jcode_sdk::SessionInfo, Instant)>::new();
        let mut generation = self.connection_generation.load(Ordering::Acquire);
        while !self.stop.load(Ordering::Acquire) {
            let current_generation = self.connection_generation.load(Ordering::Acquire);
            if current_generation != generation {
                todo_versions.clear();
                generation = current_generation;
            }
            let connection = (self.connect)();
            let result = connection
                .as_ref()
                .map_err(ToString::to_string)
                .and_then(|client| {
                    let frame = client
                        .request(jcode_sdk::api::ApiRequest::ListSessions {
                            include_archived: false,
                            limit: Some(DISCOVER_LIMIT),
                        })
                        .map_err(|error| error.to_string())?;
                    match frame.event {
                        jcode_sdk::ApiEvent::Sessions {
                            sessions,
                            mut workers,
                        } => {
                            crate::swarm_usage::attach_usage(Some(client), &mut workers);
                            Ok((sessions, workers))
                        }
                        jcode_sdk::ApiEvent::Error { message, .. } => Err(message),
                        _ => Err("Unexpected session listing response".into()),
                    }
                });
            let sessions_for_todos = result.as_ref().ok().map(|(sessions, _)| sessions.clone());
            if sessions_for_todos.is_none() {
                todo_versions.clear();
            }
            if let Ok((_, workers)) = &result {
                let workers = workers
                    .iter()
                    .map(|(id, meta)| (address.ui_id(id), meta.clone()))
                    .collect();
                if self
                    .updates
                    .send(Update::MachineWorkerFacts {
                        host: self.host.clone(),
                        workers,
                    })
                    .is_err()
                {
                    return;
                }
            }
            let result = result.map(|(sessions, _)| {
                sessions
                    .into_iter()
                    .map(|session| address.session_info(session))
                    .collect()
            });
            let delivered = self.updates.send(Update::MachineSessions {
                host: self.host.clone(),
                result,
            });
            if delivered.is_err() {
                return;
            }
            if let (Ok(client), Some(sessions)) = (connection, sessions_for_todos)
                && client.supports("todo_state")
            {
                todo_versions
                    .retain(|id, _| sessions.iter().any(|session| &session.session_id == id));
                for session in sessions {
                    if self.stop.load(Ordering::Acquire) {
                        return;
                    }
                    let working = matches!(
                        session.status.as_str(),
                        "active" | "attached" | "running" | "working"
                    ) || session
                        .swarm_status
                        .as_deref()
                        .is_some_and(|status| matches!(status, "active" | "running" | "working"));
                    // A connected user client is presence, not progress: an agent
                    // at work changes the session record, which is read anyway.
                    let active = session.user_connected || working;
                    if !working
                        && todo_versions.get(&session.session_id).is_some_and(
                            |(version, read_at)| {
                                version == &session
                                    && read_at.elapsed() < self.idle_todo_refresh_after
                            },
                        )
                    {
                        continue;
                    }
                    if let Ok(snapshot) = client.todo_state(&session.session_id) {
                        let session_id = address.ui_id(&session.session_id);
                        let unfinished_todos = snapshot
                            .todos
                            .iter()
                            .filter(|todo| !todo.status.eq_ignore_ascii_case("completed"))
                            .map(|todo| UnfinishedTodo {
                                content: todo.content.clone(),
                                status: todo.status.clone(),
                                group: todo.group.clone(),
                            })
                            .collect::<Vec<_>>();
                        let unfinished =
                            (!active && !unfinished_todos.is_empty()).then(|| UnfinishedSession {
                                session_id: session_id.clone(),
                                title: session
                                    .title
                                    .clone()
                                    .filter(|title| !title.trim().is_empty())
                                    .unwrap_or_else(|| session.session_id.clone()),
                                working_dir: session.working_dir.clone(),
                                todos: unfinished_todos,
                            });
                        let rows = snapshot
                            .todos
                            .into_iter()
                            .map(|todo| (todo.content, todo.status))
                            .collect();
                        if self
                            .updates
                            .send(Update::RemoteCatalogTodo {
                                session_id,
                                rows,
                                unfinished,
                            })
                            .is_err()
                        {
                            return;
                        }
                        todo_versions.insert(session.session_id.clone(), (session, Instant::now()));
                    }
                }
            }
            let until = Instant::now() + self.every;
            while Instant::now() < until && !self.stop.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}
