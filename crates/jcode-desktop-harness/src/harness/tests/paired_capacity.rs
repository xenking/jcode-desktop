//! Live check of a paired machine that shows many tabs, against a real jcode
//! daemon and gateway. Desktop holds one paired socket per open remote tab,
//! then its Desktop state link, then a new session. A gateway whose limit fits
//! that load answers all three. A gateway at its limit says so in words naming
//! the limit, instead of "try again in a moment".
//!
//! Run by `scripts/check-paired-capacity.sh`, which starts the isolated daemon
//! (own `JCODE_HOME`, private socket, loopback gateway) and pairs this Desktop.
use super::*;
use crate::connect_failure::ConnectFailure;
use crate::harness::machine_link::MachineLinks;
use crate::harness::protocol::{MachineStateEvent, Update};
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

/// The machine's own Desktop writes a tab, on the daemon socket it uses locally.
fn open_tab_on_the_machine(socket: &str, session: &str) {
    let stream = std::os::unix::net::UnixStream::connect(socket).expect("machine daemon socket");
    let put = serde_json::json!({
        "type": "desktop_state_put", "id": 1, "space": "desktop", "device": "work-desktop",
        "expected_rev": 0,
        "changes": [{"key": format!("panel/{session}"), "value": {"v": 1, "kind": "session", "session_id": session, "title": "opened on WORK"}}],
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

        // The laptop's open WORK tabs: each session worker holds its own socket.
        let mut open = Vec::new();
        let mut refused = Vec::new();
        for _ in 0..tabs {
            match transports.connect(&host).and_then(|client| {
                let session = client.create_session(None)?;
                Ok((client, session))
            }) {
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
        open_tab_on_the_machine(&socket, &opened);
        let pushed = next(&updates, Duration::from_secs(10), |update| {
            matches!(update, Update::MachineState { event: MachineStateEvent::Changed { entries, .. }, .. }
                if entries.iter().any(|entry| entry.key == format!("panel/{opened}")))
        });
        assert!(
            pushed.is_some(),
            "a tab opened on WORK never reached the laptop"
        );
        eprintln!("tab opened on WORK reached the laptop: panel/{opened}");
    });
}
