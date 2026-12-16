//! The per-machine state link against an in-process daemon that speaks the
//! Desktop state requests: one status per machine from a real connect and
//! capability check, the daemon's state and other Desktops' changes forwarded,
//! and writes routed with their outcome.
use super::*;
use crate::harness::machine_link::{MachineLinks, poll_accounts};
use crate::harness::protocol::{LinkStatus, MachineStateEvent, Update};
use crate::harness::updates::update_channel;
use jcode_sdk::api::{
    API_VERSION_MAJOR, ClientFrame, DesktopStateChange, DesktopStateEntry, ServerFrame, read_frame,
    write_frame,
};
use jcode_sdk::desktop_state::{DesktopStatePut, SyncOptions};
use jcode_sdk::{ApiEvent, ApiRequest, Transport};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Store {
    rev: u64,
    entries: BTreeMap<String, (u64, Value)>,
    subscribers: Vec<(u64, Arc<Mutex<UnixStream>>)>,
    connections: Vec<UnixStream>,
    next_connection: u64,
}

/// A daemon with Desktop state, or (`modern: false`) one that predates it.
#[derive(Clone)]
pub(super) struct FakeDaemon {
    store: Arc<Mutex<Store>>,
    modern: Arc<AtomicBool>,
    refusing: Arc<AtomicBool>,
    todo_enabled: Arc<AtomicBool>,
    todo_reads: Arc<AtomicUsize>,
    todo_completed: Arc<AtomicBool>,
    session_version: Arc<AtomicUsize>,
    /// Whether `list_sessions` reports a user client connected to each session.
    user_connected: Arc<AtomicBool>,
    /// What `list_sessions` answers; `None` cuts the connection instead, as a
    /// daemon whose list request dies does.
    sessions: Arc<Mutex<Option<Vec<String>>>>,
}

struct Pipe(UnixStream);

impl Transport for Pipe {
    fn split(
        self: Box<Self>,
    ) -> jcode_sdk::Result<(Box<dyn BufRead + Send>, Box<dyn Write + Send>)> {
        let writer = self.0.try_clone().expect("clone");
        Ok((Box::new(BufReader::new(self.0)), Box::new(writer)))
    }
}

fn entries_since(store: &Store, rev: u64) -> Vec<DesktopStateEntry> {
    store
        .entries
        .iter()
        .filter(|(_, (changed, _))| *changed > rev)
        .map(|(key, (changed, value))| DesktopStateEntry {
            key: key.clone(),
            rev: *changed,
            value: Some(value.clone()),
        })
        .collect()
}

impl FakeDaemon {
    pub(super) fn new(modern: bool) -> Self {
        Self {
            store: Arc::default(),
            modern: Arc::new(AtomicBool::new(modern)),
            refusing: Arc::default(),
            todo_enabled: Arc::default(),
            todo_reads: Arc::default(),
            todo_completed: Arc::default(),
            session_version: Arc::default(),
            user_connected: Arc::default(),
            sessions: Arc::new(Mutex::new(Some(Vec::new()))),
        }
    }

    pub(super) fn set_sessions(&self, sessions: Option<Vec<&str>>) {
        *self.sessions.lock().unwrap() =
            sessions.map(|ids| ids.into_iter().map(str::to_owned).collect());
    }

    pub(super) fn set_modern(&self, modern: bool) {
        self.modern.store(modern, Ordering::Release);
    }

    pub(super) fn set_refusing(&self, refusing: bool) {
        self.refusing.store(refusing, Ordering::Release);
    }

    /// Cut every open connection, like a daemon restart.
    pub(super) fn drop_connections(&self) {
        for stream in self.store.lock().unwrap().connections.drain(..) {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        self.store.lock().unwrap().subscribers.clear();
    }

    /// What another Desktop would write, applied straight to the store.
    pub(super) fn write_as_other_desktop(&self, key: &str, value: Value) {
        let mut store = self.store.lock().unwrap();
        store.rev += 1;
        let rev = store.rev;
        store.entries.insert(key.to_owned(), (rev, value));
        let push = ServerFrame::event(ApiEvent::DesktopStateChanged {
            space: "desktop".into(),
            rev,
            device: "other".into(),
            entries: entries_since(&store, rev - 1),
        });
        for (_, writer) in &store.subscribers {
            let _ = write_frame(&mut *writer.lock().unwrap(), &push);
        }
    }

    pub(super) fn connect(&self) -> jcode_sdk::Result<jcode_sdk::JcodeClient> {
        if self.refusing.load(Ordering::Acquire) {
            return Err(jcode_sdk::Error::new(
                jcode_sdk::ErrorKind::ConnectFailed,
                "refused",
            ));
        }
        let (client_end, server_end) = UnixStream::pair().expect("pair");
        let id = {
            let mut store = self.store.lock().unwrap();
            store.next_connection += 1;
            store
                .connections
                .push(server_end.try_clone().expect("clone"));
            store.next_connection
        };
        let daemon = self.clone();
        std::thread::spawn(move || daemon.serve(id, server_end));
        jcode_sdk::JcodeClient::connect_with(
            Box::new(Pipe(client_end)),
            jcode_sdk::ConnectOptions::default(),
        )
    }

    fn serve(&self, id: u64, stream: UnixStream) {
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        let writer = Arc::new(Mutex::new(stream));
        let send = |frame: ServerFrame| {
            let _ = write_frame(&mut *writer.lock().unwrap(), &frame);
        };
        while let Ok(frame) = read_frame::<_, ClientFrame>(&mut reader) {
            let reply = |event| send(ServerFrame::reply(frame.id, event));
            let mut store = self.store.lock().unwrap();
            match frame.request {
                ApiRequest::Hello { .. } => reply(ApiEvent::HelloOk {
                    version: API_VERSION_MAJOR,
                    server: "fake".into(),
                    runtime_identity: None,
                    capabilities: {
                        let mut caps = Vec::new();
                        if self.modern.load(Ordering::Acquire) {
                            caps.push("desktop_state_v1".into());
                        }
                        if self.todo_enabled.load(Ordering::Acquire) {
                            caps.push("todo_state".into());
                        }
                        caps
                    },
                }),
                ApiRequest::DesktopStateGet { space }
                | ApiRequest::DesktopStateSubscribe { space } => {
                    store.subscribers.push((id, Arc::clone(&writer)));
                    reply(ApiEvent::DesktopState {
                        space,
                        rev: store.rev,
                        entries: entries_since(&store, 0),
                    });
                }
                ApiRequest::DesktopStatePut {
                    space,
                    expected_rev,
                    changes,
                    device,
                } => {
                    let moved = changes.iter().any(|change| {
                        store
                            .entries
                            .get(&change.key)
                            .is_some_and(|(changed, _)| *changed > expected_rev)
                    });
                    if moved {
                        reply(ApiEvent::DesktopStateConflict {
                            space,
                            rev: store.rev,
                            full: false,
                            entries: entries_since(&store, expected_rev),
                        });
                        continue;
                    }
                    store.rev += 1;
                    let rev = store.rev;
                    for change in changes {
                        match change.value {
                            Some(value) => store.entries.insert(change.key, (rev, value)),
                            None => store.entries.remove(&change.key),
                        };
                    }
                    let entries = entries_since(&store, rev - 1);
                    let push = ServerFrame::event(ApiEvent::DesktopStateChanged {
                        space: space.clone(),
                        rev,
                        device,
                        entries: entries.clone(),
                    });
                    for (other, subscriber) in &store.subscribers {
                        if *other != id {
                            let _ = write_frame(&mut *subscriber.lock().unwrap(), &push);
                        }
                    }
                    reply(ApiEvent::DesktopStateApplied {
                        space,
                        rev,
                        entries,
                    });
                }
                ApiRequest::ListSessions { .. } => match self.sessions.lock().unwrap().clone() {
                    Some(ids) => reply(ApiEvent::Sessions {
                        sessions: ids
                            .into_iter()
                            .map(|id| {
                                serde_json::from_value(json!({"session_id": id, "status": "idle", "user_connected": self.user_connected.load(Ordering::Acquire), "updated_at_ms": self.session_version.load(Ordering::Acquire)}))
                                    .expect("a minimal session")
                            })
                            .collect(),
                        workers: if self.todo_enabled.load(Ordering::Acquire) {
                            [("session_fox_123_deadbeef".into(), jcode_sdk::WorkerMeta {
                                model: Some("remote-model".into()), ..Default::default()
                            })].into()
                        } else { Default::default() },
                    }),
                    None => {
                        let _ = writer.lock().unwrap().shutdown(std::net::Shutdown::Both);
                        return;
                    }
                },
                ApiRequest::GetTodoState { session_id } => {
                    self.todo_reads.fetch_add(1, Ordering::AcqRel);
                    let state = serde_json::from_value(json!({
                        "session_id": session_id,
                        "todos": [{"id": "1", "content": "remote task", "status": if self.todo_completed.load(Ordering::Acquire) { "completed" } else { "pending" }, "priority": "high"}]
                    })).unwrap();
                    reply(ApiEvent::TodoState { session_id, state });
                }
                ApiRequest::GetAccountUsage => reply(ApiEvent::AccountUsage {
                    anthropic: Vec::new(),
                    openai: Vec::new(),
                    providers: None,
                }),
                _ => {}
            }
        }
    }
}

#[test]
fn account_polls_reuse_connection_and_reconnect_after_closure() {
    let daemon = FakeDaemon::new(true);
    let connect: Arc<dyn Fn() -> jcode_sdk::Result<jcode_sdk::JcodeClient> + Send + Sync> = {
        let daemon = daemon.clone();
        Arc::new(move || daemon.connect())
    };
    let mut client = None;
    for _ in 0..12 {
        assert!(poll_accounts(&mut client, &connect).is_some());
    }
    assert_eq!(daemon.store.lock().unwrap().next_connection, 1);
    daemon.drop_connections();
    assert!(poll_accounts(&mut client, &connect).is_none());
    assert!(client.is_none());
    for _ in 0..12 {
        assert!(poll_accounts(&mut client, &connect).is_some());
    }
    assert_eq!(daemon.store.lock().unwrap().next_connection, 2);
}

fn fast() -> SyncOptions {
    SyncOptions {
        initial_backoff: Duration::from_millis(20),
        max_backoff: Duration::from_millis(60),
        poll: Duration::from_millis(20),
    }
}

fn links() -> (MachineLinks, crate::harness::updates::UpdateReceiver) {
    let (updates, receiver) = update_channel();
    (
        MachineLinks::with_options(updates, fast(), Duration::from_millis(50)),
        receiver,
    )
}

fn attach(links: &mut MachineLinks, host: Option<&str>, daemon: &FakeDaemon) {
    let daemon = daemon.clone();
    links.attach(host.map(str::to_owned), Arc::new(move || daemon.connect()));
}

/// Waits for an update `accept` takes, within a few seconds.
fn next(
    receiver: &crate::harness::updates::UpdateReceiver,
    what: &str,
    mut accept: impl FnMut(Update) -> Option<Update>,
) -> Update {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        match receiver.try_recv() {
            Ok(update) => {
                if let Some(found) = accept(update) {
                    return found;
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    panic!("timed out waiting for {what}");
}

fn status(receiver: &crate::harness::updates::UpdateReceiver, want: LinkStatus) {
    next(receiver, &format!("{want:?}"), |update| match update {
        Update::MachineLink { status, .. } if status == want => Some(update),
        _ => None,
    });
}

fn draft(text: &str) -> Value {
    json!({"v": 1, "text": text, "cursor": text.len()})
}

#[test]
fn a_machine_reads_connecting_then_connected_and_delivers_what_its_daemon_holds() {
    let daemon = FakeDaemon::new(true);
    daemon.write_as_other_desktop("draft/p1", draft("held"));
    let (mut links, updates) = links();
    attach(&mut links, Some("paired:aa"), &daemon);
    status(&updates, LinkStatus::Connecting);
    status(&updates, LinkStatus::Connected);
    let Update::MachineState { host, event } = next(&updates, "the snapshot", |update| {
        matches!(update, Update::MachineState { .. }).then_some(update)
    }) else {
        unreachable!()
    };
    assert_eq!(host.as_deref(), Some("paired:aa"));
    let MachineStateEvent::Snapshot(snapshot) = event else {
        panic!("a snapshot comes first")
    };
    assert_eq!(snapshot.rev, 1);
    assert_eq!(snapshot.entries[0].value, Some(draft("held")));
}

#[test]
fn another_desktops_change_arrives_and_a_put_on_the_head_is_applied() {
    let daemon = FakeDaemon::new(true);
    let (mut links, updates) = links();
    attach(&mut links, None, &daemon);
    status(&updates, LinkStatus::Connected);
    daemon.write_as_other_desktop("draft/p1", draft("from the other desktop"));
    let Update::MachineState { event, .. } = next(&updates, "the push", |update| {
        matches!(
            update,
            Update::MachineState {
                event: MachineStateEvent::Changed { .. },
                ..
            }
        )
        .then_some(update)
    }) else {
        unreachable!()
    };
    let MachineStateEvent::Changed { rev, device, .. } = event else {
        unreachable!()
    };
    assert_eq!((rev, device.as_str()), (1, "other"));

    links.put(
        None,
        7,
        rev,
        vec![DesktopStateChange {
            key: "draft/p2".into(),
            value: Some(draft("mine")),
        }],
    );
    let Update::MachineStatePut { token, result, .. } = next(&updates, "the put", |update| {
        matches!(update, Update::MachineStatePut { .. }).then_some(update)
    }) else {
        unreachable!()
    };
    assert_eq!(token, 7);
    assert!(
        matches!(result, Ok(DesktopStatePut::Applied { rev: 2, .. })),
        "{result:?}"
    );
}

#[test]
fn a_daemon_without_desktop_state_reads_needs_update_and_never_connected() {
    let daemon = FakeDaemon::new(false);
    let (mut links, updates) = links();
    attach(&mut links, Some("paired:aa"), &daemon);
    status(&updates, LinkStatus::NeedsUpdate);
    // It never claims to be connected, and a put is refused rather than lost.
    links.put(Some("paired:aa".into()), 1, 0, Vec::new());
    let mut connected = false;
    let Update::MachineStatePut { result, .. } = next(&updates, "the refused put", |update| {
        match &update {
            Update::MachineLink {
                status: LinkStatus::Connected,
                ..
            } => connected = true,
            Update::MachineStatePut { .. } => return Some(update),
            _ => {}
        }
        None
    }) else {
        unreachable!()
    };
    assert!(!connected);
    assert!(result.is_err());
}

#[test]
fn a_lost_machine_reads_lost_then_connected_again_with_its_state_intact() {
    let daemon = FakeDaemon::new(true);
    daemon.write_as_other_desktop("draft/p1", draft("kept"));
    let (mut links, updates) = links();
    attach(&mut links, None, &daemon);
    status(&updates, LinkStatus::Connected);

    daemon.set_refusing(true);
    daemon.drop_connections();
    status(&updates, LinkStatus::Lost);
    daemon.set_refusing(false);
    status(&updates, LinkStatus::Connected);
    let Update::MachineState { event, .. } = next(&updates, "the resync", |update| {
        matches!(
            update,
            Update::MachineState {
                event: MachineStateEvent::Snapshot(_),
                ..
            }
        )
        .then_some(update)
    }) else {
        unreachable!()
    };
    let MachineStateEvent::Snapshot(snapshot) = event else {
        unreachable!()
    };
    assert_eq!(snapshot.entries[0].value, Some(draft("kept")));
}

#[test]
fn a_machine_that_was_updated_stops_needing_an_update_without_a_restart() {
    let daemon = FakeDaemon::new(false);
    let (mut links, updates) = links();
    attach(&mut links, None, &daemon);
    status(&updates, LinkStatus::NeedsUpdate);
    // Jcode is updated on that machine; the link asks again by itself.
    daemon.set_modern(true);
    status(&updates, LinkStatus::Connected);
}

#[test]
fn only_the_attached_machine_connects() {
    let (a, b) = (FakeDaemon::new(true), FakeDaemon::new(true));
    let (mut links, updates) = links();
    attach(&mut links, None, &a);
    status(&updates, LinkStatus::Connected);
    assert_eq!(
        b.store.lock().unwrap().next_connection,
        0,
        "lazy: nothing asked for it"
    );
    attach(&mut links, Some("paired:bb"), &b);
    next(&updates, "the second machine", |update| match update {
        Update::MachineLink {
            host: Some(_),
            status: LinkStatus::Connected,
        } => Some(update),
        _ => None,
    });
    // Attaching twice reuses the link (and its session discovery).
    std::thread::sleep(Duration::from_millis(100));
    let before = b.store.lock().unwrap().next_connection;
    assert!(before >= 1);
    attach(&mut links, Some("paired:bb"), &b);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(b.store.lock().unwrap().next_connection, before);
}

const PAIRED: &str = "paired:eae8d012243d4dc59adf08618e8439a6";

#[test]
fn machine_discovery_delivers_namespaced_worker_facts_and_checklists() {
    let daemon = FakeDaemon::new(true);
    daemon.todo_enabled.store(true, Ordering::Release);
    daemon.set_sessions(Some(vec!["session_fox_123_deadbeef"]));
    let (links, updates) = links();
    let mut links = links
        .discovering_every(Duration::from_millis(100))
        .refreshing_idle_todos_after(Duration::MAX);
    attach(&mut links, Some(PAIRED), &daemon);
    let id = "paired://eae8d012243d4dc59adf08618e8439a6/session_fox_123_deadbeef";
    let Update::MachineWorkerFacts { host, workers } = next(&updates, "worker facts", |update| {
        matches!(update, Update::MachineWorkerFacts { .. }).then_some(update)
    }) else {
        unreachable!()
    };
    assert_eq!(host, PAIRED);
    assert_eq!(workers[id].model.as_deref(), Some("remote-model"));
    let Update::RemoteCatalogTodo {
        session_id,
        rows,
        unfinished,
    } = next(&updates, "remote checklist", |update| {
        matches!(update, Update::RemoteCatalogTodo { .. }).then_some(update)
    })
    else {
        unreachable!()
    };
    assert_eq!(session_id, id);
    assert_eq!(rows, [("remote task".into(), "pending".into())]);
    let unfinished = unfinished.expect("idle session has unfinished work");
    assert_eq!(unfinished.session_id, id);
    assert_eq!(unfinished.todos[0].content, "remote task");
    // Each listing is delivered before its checklist work, so the third
    // repeated listing proves that the previous two polls finished.
    for _ in 0..3 {
        next(&updates, "repeated listing", |update| {
            matches!(update, Update::MachineSessions { result: Ok(_), .. }).then_some(update)
        });
    }
    assert_eq!(daemon.todo_reads.load(Ordering::Acquire), 1);
    daemon.session_version.store(1, Ordering::Release);
    next(&updates, "checklist after session changes", |update| {
        matches!(update, Update::RemoteCatalogTodo { .. }).then_some(update)
    });
    assert_eq!(daemon.todo_reads.load(Ordering::Acquire), 2);
    let before_reconnect = daemon.todo_reads.load(Ordering::Acquire);
    daemon.drop_connections();
    let mut connected = false;
    let mut refreshed = false;
    next(&updates, "link reconnect and checklist refresh", |update| {
        match &update {
            Update::MachineLink {
                status: LinkStatus::Connected,
                ..
            } => connected = true,
            Update::RemoteCatalogTodo { .. } => refreshed = true,
            _ => {}
        }
        (connected && refreshed).then_some(update)
    });
    assert!(daemon.todo_reads.load(Ordering::Acquire) > before_reconnect);
    let before_failure = daemon.todo_reads.load(Ordering::Acquire);
    daemon.set_refusing(true);
    next(&updates, "failed listing", |update| {
        matches!(update, Update::MachineSessions { result: Err(_), .. }).then_some(update)
    });
    daemon.set_refusing(false);
    next(&updates, "checklist after reconnect", |update| {
        matches!(update, Update::RemoteCatalogTodo { .. }).then_some(update)
    });
    assert!(daemon.todo_reads.load(Ordering::Acquire) > before_failure);
}

#[test]
fn a_connected_session_is_not_reread_every_listing_while_its_record_is_unchanged() {
    let daemon = FakeDaemon::new(true);
    daemon.todo_enabled.store(true, Ordering::Release);
    daemon.user_connected.store(true, Ordering::Release);
    daemon.set_sessions(Some(vec!["session_fox_123_deadbeef"]));
    let (links, updates) = links();
    let mut links = links
        .discovering_every(Duration::from_millis(40))
        .refreshing_idle_todos_after(Duration::MAX);
    attach(&mut links, Some(PAIRED), &daemon);
    let Update::RemoteCatalogTodo { unfinished, .. } =
        next(&updates, "initial checklist", |update| {
            matches!(update, Update::RemoteCatalogTodo { .. }).then_some(update)
        })
    else {
        unreachable!()
    };
    // A connected session is in use, not abandoned work.
    assert!(unfinished.is_none());
    // Each listing is delivered before its checklist work, so the third
    // repeated listing proves that the previous two polls finished.
    for _ in 0..3 {
        next(&updates, "repeated listing", |update| {
            matches!(update, Update::MachineSessions { result: Ok(_), .. }).then_some(update)
        });
    }
    assert_eq!(daemon.todo_reads.load(Ordering::Acquire), 1);
    daemon.session_version.store(1, Ordering::Release);
    next(&updates, "checklist after the record changes", |update| {
        matches!(update, Update::RemoteCatalogTodo { .. }).then_some(update)
    });
    assert_eq!(daemon.todo_reads.load(Ordering::Acquire), 2);
}

#[test]
fn idle_remote_checklist_refreshes_without_a_session_catalog_change() {
    let daemon = FakeDaemon::new(true);
    daemon.todo_enabled.store(true, Ordering::Release);
    daemon.set_sessions(Some(vec!["session_fox_123_deadbeef"]));
    let (links, updates) = links();
    let mut links = links
        .discovering_every(Duration::from_millis(40))
        .refreshing_idle_todos_after(Duration::from_millis(120));
    attach(&mut links, Some(PAIRED), &daemon);
    next(&updates, "initial checklist", |update| {
        matches!(update, Update::RemoteCatalogTodo { .. }).then_some(update)
    });
    daemon.todo_completed.store(true, Ordering::Release);
    let update = next(
        &updates,
        "changed checklist with unchanged session",
        |update| match &update {
            Update::RemoteCatalogTodo { rows, .. }
                if rows
                    .first()
                    .is_some_and(|(_, status)| status == "completed") =>
            {
                Some(update)
            }
            _ => None,
        },
    );
    assert!(matches!(
        update,
        Update::RemoteCatalogTodo {
            unfinished: None,
            ..
        }
    ));
}

#[test]
fn a_paired_machine_lists_its_own_sessions_addressed_as_its_own() {
    let daemon = FakeDaemon::new(true);
    daemon.set_sessions(Some(vec!["session_a", "session_b"]));
    let (mut links, updates) = links();
    attach(&mut links, Some(PAIRED), &daemon);
    let Update::MachineSessions { host, result } = next(&updates, "the listing", |update| {
        matches!(update, Update::MachineSessions { .. }).then_some(update)
    }) else {
        unreachable!()
    };
    assert_eq!(host, PAIRED);
    let ids: Vec<_> = result.unwrap().into_iter().map(|s| s.session_id).collect();
    assert_eq!(
        ids,
        [
            "paired://eae8d012243d4dc59adf08618e8439a6/session_a",
            "paired://eae8d012243d4dc59adf08618e8439a6/session_b"
        ]
    );
}

#[test]
fn a_listing_that_fails_says_so_and_is_tried_again() {
    let daemon = FakeDaemon::new(true);
    daemon.set_sessions(None);
    let (links, updates) = links();
    let mut links = links.discovering_every(Duration::from_millis(50));
    attach(&mut links, Some(PAIRED), &daemon);
    let Update::MachineSessions { result, .. } = next(&updates, "the failed listing", |update| {
        matches!(update, Update::MachineSessions { .. }).then_some(update)
    }) else {
        unreachable!()
    };
    assert!(result.unwrap_err().contains("closed"), "the cause is kept");
    daemon.set_sessions(Some(vec!["session_a"]));
    next(
        &updates,
        "a later listing that works",
        |update| match update {
            Update::MachineSessions {
                result: Ok(ref sessions),
                ..
            } if sessions.len() == 1 => Some(update),
            _ => None,
        },
    );
}

#[test]
fn this_machine_is_not_listed_through_a_link() {
    // Its sessions come from the local catalog.
    let daemon = FakeDaemon::new(true);
    let (mut links, updates) = links();
    attach(&mut links, None, &daemon);
    status(&updates, LinkStatus::Connected);
    std::thread::sleep(Duration::from_millis(300));
    while let Ok(update) = updates.try_recv() {
        assert!(!matches!(update, Update::MachineSessions { .. }));
    }
}
