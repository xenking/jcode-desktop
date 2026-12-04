//! Live checks against an isolated daemon and loopback gateway.
use super::*;
use crate::connect_failure::ConnectFailure;
use crate::harness::machine_link::MachineLinks;
use crate::harness::protocol::{LinkStatus, MachineStateEvent, Update};
use crate::harness::updates::{UpdateReceiver, update_channel};
use jcode_sdk::PairedFailure;
use std::io::{BufRead, BufReader, Write};
use std::time::Instant;

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is required"))
}

fn next(
    updates: &UpdateReceiver,
    within: Duration,
    mut accept: impl FnMut(&Update) -> bool,
) -> Option<Update> {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        match updates.try_recv() {
            Ok(update) if accept(&update) => return Some(update),
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    None
}

fn open_tabs_on_the_machine(socket: &str, expected_rev: u64, sessions: &[String]) {
    let stream = std::os::unix::net::UnixStream::connect(socket).expect("machine daemon socket");
    let changes: Vec<_> = sessions.iter().map(|session| serde_json::json!({
        "key": format!("panel/{session}"),
        "value": {"v": 1, "kind": "session", "session_id": session, "title": "opened on WORK"},
    })).collect();
    let put = serde_json::json!({
        "type": "desktop_state_put", "id": 1, "space": "desktop", "device": "work-desktop",
        "expected_rev": expected_rev, "changes": changes,
    });
    let mut writer = stream.try_clone().unwrap();
    writeln!(writer, "{put}").unwrap();
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply).unwrap();
    assert!(
        reply.contains("desktop_state_applied"),
        "machine refused the tab: {reply}"
    );
}

#[test]
#[ignore = "live: needs scripts/check-paired-capacity.sh"]
fn a_paired_machine_with_many_tabs_still_syncs_and_creates() {
    let endpoint = env("JCODE_PAIRED_E2E_ENDPOINT");
    let token = env("JCODE_PAIRED_E2E_TOKEN");
    let socket = env("JCODE_PAIRED_E2E_SOCKET");
    let tabs: usize = env("JCODE_PAIRED_E2E_TABS").parse().unwrap();
    let expect_full = env("JCODE_PAIRED_E2E_EXPECT") == "full";
    crate::paired::with_home(|_| {
        crate::paired::enable_debug_loopback();
        let work = crate::paired::Destination::with_id("ab".repeat(16), &endpoint, "WORK", "/tmp")
            .unwrap();
        crate::paired::set_test_token(&work.id, &token);
        crate::paired::write_all(std::slice::from_ref(&work)).unwrap();
        let host = work.host();
        let transports = transport::RemoteTransports::default();

        // Every tab keeps its own session stream, even when idle.
        let mut open = Vec::new();
        let mut refused = Vec::new();
        let results = std::thread::scope(|scope| {
            let pending: Vec<_> = (0..tabs)
                .map(|_| {
                    scope.spawn(|| {
                        let client = transports.connect(&host)?;
                        let session = client.create_session(None)?;
                        Ok::<_, jcode_sdk::Error>((client, session))
                    })
                })
                .collect();
            pending
                .into_iter()
                .map(|tab| tab.join().unwrap())
                .collect::<Vec<_>>()
        });
        for result in results {
            match result {
                Ok(tab) => open.push(tab),
                Err(error) => refused.push(ConnectFailure::from_error(&error)),
            }
        }
        eprintln!("tabs attached: {} of {tabs}", open.len());

        // The Desktop state link that keeps the laptop's WORK tabs equal to WORK's.
        let (sender, updates) = update_channel();
        let mut links = MachineLinks::new(sender);
        let (transports_for_link, link_host) = (transports.clone(), host.clone());
        links.attach(
            Some(host.clone()),
            std::sync::Arc::new(move || transports_for_link.connect(&link_host)),
        );
        let snapshot = next(&updates, Duration::from_secs(15), |update| {
            matches!(
                update,
                Update::MachineState {
                    event: MachineStateEvent::Snapshot(_),
                    ..
                }
            )
        });

        // A new session, as the composer's create does.
        let created = transports
            .connect(&host)
            .and_then(|client| client.create_session(None));

        if expect_full {
            let failure = created.expect_err("a full gateway admits no new session");
            let summary = ConnectFailure::from_error(&failure).summary("WORK");
            eprintln!("create on a full WORK: {summary}\n  detail: {failure}");
            assert_eq!(
                failure.kind,
                jcode_sdk::ErrorKind::Paired(PairedFailure::AtCapacity)
            );
            assert!(summary.contains("max_harness_connections"), "{summary}");
            assert!(
                snapshot.is_none(),
                "the state link found a free slot on a full gateway"
            );
            assert!(!refused.is_empty());
            return;
        }

        eprintln!(
            "state snapshot: {}; new session: {}",
            snapshot.is_some(),
            created.is_ok()
        );
        assert!(
            refused.is_empty(),
            "tabs refused: {:?}",
            refused
                .iter()
                .map(|f| f.summary("WORK"))
                .collect::<Vec<_>>()
        );
        let session = created.expect("WORK creates a session while every tab is open");
        eprintln!(
            "created {} with {} tabs open",
            session.session_id,
            open.len()
        );
        assert!(snapshot.is_some(), "the state link never connected");
        let opened = format!("session_e2e_{}", std::process::id());
        open_tabs_on_the_machine(&socket, 0, std::slice::from_ref(&opened));
        let pushed = next(&updates, Duration::from_secs(10), |update| {
            matches!(update, Update::MachineState { event: MachineStateEvent::Changed { entries, .. }, .. }
                if entries.iter().any(|entry| entry.key == format!("panel/{opened}")))
        });
        assert!(
            pushed.is_some(),
            "a tab opened on WORK never reached the laptop"
        );
        eprintln!("tab opened on WORK reached the laptop: panel/{opened}");

        if std::env::var_os("JCODE_PAIRED_E2E_STREAM").is_some() {
            let ids: Vec<_> = open
                .iter()
                .map(|(_, session)| session.session_id.clone())
                .collect();
            open_tabs_on_the_machine(&socket, 1, &ids);
            assert!(next(&updates, Duration::from_secs(10), |update| {
                matches!(update, Update::MachineState { event: MachineStateEvent::Changed { entries, .. }, .. }
                    if ids.iter().all(|id| entries.iter().any(|entry| entry.key == format!("panel/{id}"))))
            }).is_some(), "not every tab reached the laptop through the state link");
            std::thread::scope(|scope| {
                for (client, session) in &open {
                    scope.spawn(|| {
                        client
                            .get_history(&session.session_id)
                            .expect("tab history")
                    });
                }
            });
            eprintln!("sync and history: {tabs}/{tabs} tabs");
            let (active, session) = &open[0];
            let events = active.events(Some(&session.session_id));
            let other = open[1].0.events(None);
            active
                .send_message(
                    &session.session_id,
                    "paired mux streaming proof",
                    Vec::new(),
                    Some(Duration::from_secs(10)),
                )
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut deltas = String::new();
            loop {
                let event = events
                    .next_timeout(deadline.saturating_duration_since(Instant::now()))
                    .expect("active tab did not finish streaming");
                match event {
                    ApiEvent::TextDelta { text, .. } => deltas.push_str(&text),
                    ApiEvent::TurnDone { .. } => break,
                    _ => {}
                }
            }
            assert_eq!(deltas, "paired stream OK");
            while let Some(event) = other.next_timeout(Duration::from_millis(20)) {
                assert!(
                    !matches!(
                        event,
                        ApiEvent::TextDelta { .. } | ApiEvent::TurnDone { .. }
                    ),
                    "response leaked into the idle tab: {event:?}"
                );
            }
            eprintln!(
                "active tab streamed {deltas:?} before TurnDone; idle tab received no turn events"
            );
        }
    });
}

#[test]
#[ignore = "live: needs scripts/check-paired-mux.py --mode retry against a legacy daemon"]
fn a_full_legacy_gateway_recovers_a_waiting_tab() {
    let endpoint = env("JCODE_PAIRED_E2E_ENDPOINT");
    let token = env("JCODE_PAIRED_E2E_TOKEN");
    let socket = env("JCODE_PAIRED_E2E_SOCKET");
    let limit: usize = env("JCODE_PAIRED_E2E_LIMIT").parse().unwrap();
    crate::paired::with_home(|_| {
        crate::paired::enable_debug_loopback();
        let work = crate::paired::Destination::with_id("ab".repeat(16), &endpoint, "WORK", "/tmp")
            .unwrap();
        crate::paired::set_test_token(&work.id, &token);
        crate::paired::write_all(std::slice::from_ref(&work)).unwrap();
        let host = work.host();
        let transports = transport::RemoteTransports::default();
        let (sender, updates) = update_channel();
        let mut links = MachineLinks::new(sender.clone());
        let (link_host, link_transports) = (host.clone(), transports.clone());
        links.attach(
            Some(host.clone()),
            std::sync::Arc::new(move || link_transports.connect(&link_host)),
        );
        let mut ready = [false; 3];
        assert!(
            next(&updates, Duration::from_secs(10), |update| {
                match update {
                    Update::MachineState {
                        event: MachineStateEvent::Snapshot(_),
                        ..
                    } => ready[0] = true,
                    Update::MachineAccounts { .. } => ready[1] = true,
                    Update::MachineSessions { .. } => ready[2] = true,
                    _ => {}
                }
                ready.into_iter().all(|yes| yes)
            })
            .is_some(),
            "WORK state, accounts and discovery did not start"
        );

        let mut held = Vec::new();
        for _ in 1..limit {
            held.push(
                transports
                    .connect(&host)
                    .expect("legacy socket to fill the gateway"),
            );
        }
        let session = held[0].create_session(None).expect("session on WORK");
        let session_id = remote::namespace(&host, &session.session_id);
        let (stop, commands) = std::sync::mpsc::channel();
        let worker_id = session_id.clone();
        let worker = std::thread::spawn(move || {
            session_worker_with_connector(worker_id, commands, sender, None, |_| {
                transports.connect(&host)
            });
        });
        let checked = |update: &Update| {
            assert!(
                !matches!(
                    update,
                    Update::SessionLost { .. }
                        | Update::MachineLink {
                            status: LinkStatus::Lost,
                            ..
                        }
                ),
                "untruthful disconnect: {update:?}"
            );
        };
        assert!(next(&updates, Duration::from_secs(10), |update| {
            checked(update);
            matches!(update, Update::SessionWaitingForCapacity { session_id: id } if id == &session_id)
        }).is_some(), "tab did not wait for gateway capacity");

        open_tabs_on_the_machine(&socket, 0, &[session.session_id]);
        assert!(
            next(&updates, Duration::from_secs(10), |update| {
                checked(update);
                matches!(
                    update,
                    Update::MachineState {
                        event: MachineStateEvent::Changed { .. },
                        ..
                    }
                )
            })
            .is_some(),
            "WORK stopped syncing while the tab waited"
        );

        drop(held.pop());
        assert!(
            next(&updates, Duration::from_secs(10), |update| {
                checked(update);
                matches!(update, Update::SessionConnected { session_id: id } if id == &session_id)
            })
            .is_some(),
            "tab did not reattach after the slot freed"
        );
        stop.send(SessionCommand::Stop).unwrap();
        worker.join().unwrap();
        eprintln!(
            "legacy tab waited, WORK continued syncing, and the tab reattached without input"
        );
    });
}
