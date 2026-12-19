use std::sync::mpsc::{Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use jcode_sdk::{ApiEvent, SessionInfo};

use crate::harness::hub::run_with_transports;
use crate::harness::remote::{session_address, transport::RemoteTransports};
use crate::harness::updates::{UpdateReceiver, update_channel};
use crate::harness::{Command, Update};

const FAKE_REPLY: &str = "[d0live] ack. saw_cloud_notice=False";

struct Desktop {
    commands: Sender<Command>,
    updates: UpdateReceiver,
    hub: Option<JoinHandle<()>>,
}

impl Desktop {
    fn start() -> Self {
        let (commands, received) = channel();
        let (send_updates, updates) = update_channel();
        let internal = commands.clone();
        // Use the same dispatcher and transports as the window, without its local startup.
        let hub = thread::spawn(move || {
            run_with_transports(
                send_updates,
                received,
                internal,
                RemoteTransports::default(),
            );
        });
        Self {
            commands,
            updates,
            hub: Some(hub),
        }
    }

    fn send(&self, command: Command) {
        self.commands.send(command).expect("Desktop hub is running");
    }

    fn until<T>(&self, phase: &str, mut take: impl FnMut(Update) -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            assert!(Instant::now() < deadline, "timed out waiting for {phase}");
            match self.updates.try_recv() {
                Ok(update) => {
                    if let Some(value) = take(update) {
                        return value;
                    }
                }
                Err(async_channel::TryRecvError::Empty) => thread::sleep(Duration::from_millis(10)),
                Err(async_channel::TryRecvError::Closed) => {
                    panic!("Desktop hub exited during {phase}")
                }
            }
        }
    }

    fn list(&self, target: &str) -> Result<Vec<SessionInfo>, String> {
        self.send(Command::ListRemoteSessions {
            host: target.into(),
            request_id: 1,
        });
        self.until("remote list", |update| match update {
            Update::RemoteSessions {
                request_id: 1,
                result,
            } => Some(result),
            _ => None,
        })
    }

    fn connected(&self, expected_id: &str) {
        self.until("session attachment", |update| match update {
            Update::SessionConnected { session_id } if session_id == expected_id => Some(()),
            Update::SessionMissing { session_id, .. } if session_id == expected_id => {
                panic!("remote session is missing")
            }
            _ => None,
        });
    }

    fn turn(&self, expected_id: &str, prompt: &str) {
        self.send(Command::Send {
            client_id: None,
            session_id: expected_id.into(),
            content: prompt.into(),
            images: Vec::new(),
            attachments: Vec::new(),
        });
        let mut text = String::new();
        self.until("completed model turn", |update| match update {
            Update::Event { session_id, event } if session_id == expected_id => match event {
                ApiEvent::TextDelta { text: delta, .. } => {
                    text.push_str(&delta);
                    None
                }
                ApiEvent::TurnDone { .. } => Some(()),
                ApiEvent::Error { message, .. } => panic!("remote turn failed: {message}"),
                _ => None,
            },
            Update::SendFailed {
                session_id, reason, ..
            } if session_id == expected_id => {
                panic!("remote send failed: {reason}")
            }
            _ => None,
        });
        assert_eq!(text, FAKE_REPLY);
        println!("iroh live: {prompt}: {text}");
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Shutdown);
        if let Some(hub) = self.hub.take() {
            let _ = hub.join();
        }
    }
}

fn target() -> String {
    let ticket =
        std::env::var("JCODE_IROH_LIVE_TICKET").expect("set a private daemon's full ticket");
    assert!(
        std::env::var_os("JCODE_HOME").is_some(),
        "set a private client JCODE_HOME"
    );
    format!("iroh:{ticket}")
}

#[test]
#[ignore = "requires an allowlisted private iroh daemon, a fake model and an external restart"]
fn iroh_live_desktop_reconnects_after_restart() {
    let target = target();
    let desktop = Desktop::start();
    let before = desktop.list(&target).expect("list before create");
    println!("iroh live: initial list returned {} sessions", before.len());

    desktop.send(Command::CreateRemoteSession {
        host: target.clone(),
        working_dir: None,
        request_id: Some("iroh-live-create".into()),
    });
    let id = desktop.until("remote creation", |update| match update {
        Update::SessionCreated {
            session,
            request_id,
        } if request_id.as_deref() == Some("iroh-live-create") => Some(session.session_id),
        Update::RemoteStatus {
            failed: true,
            message,
            ..
        } => panic!("remote create failed: {message}"),
        _ => None,
    });
    let (host, remote_id) = session_address(&id).expect("namespaced remote session");
    assert_eq!(host.as_deref(), Some(target.as_str()));
    assert!(before.iter().all(|session| session.session_id != id));
    desktop.connected(&id);
    assert!(
        desktop
            .list(&target)
            .expect("list after create")
            .iter()
            .any(|session| session.session_id == id)
    );
    println!("iroh live: created and listed {remote_id}");
    desktop.turn(&id, "D0 before restart");

    println!("iroh live: stop the daemon, then restart it after the session is lost");
    let lost = desktop.until("transport loss", |update| match update {
        Update::SessionLost { session_id, reason } if session_id == id => {
            println!("iroh live: lost: {reason}");
            Some(Instant::now())
        }
        _ => None,
    });
    // Do not issue a command here: input explicitly wakes the worker before its backoff elapses.
    desktop.connected(&id);
    let elapsed = lost.elapsed();
    println!("iroh live: reattached {remote_id} after {elapsed:?} from SessionLost");
    assert!(
        elapsed >= Duration::from_millis(1900),
        "expected the 2 s remote wait"
    );
    desktop.turn(&id, "D0 after restart");
}

#[test]
#[ignore = "requires a private iroh daemon that has not allowlisted this client's key"]
fn iroh_live_desktop_reports_denied_key() {
    let error = Desktop::start()
        .list(&target())
        .expect_err("unlisted key was accepted");
    println!("iroh live: denied: {error}");
    assert!(
        error.contains("allowlist") && error.contains("`jcode iroh allow`"),
        "denial should explain how to authorize this client: {error}"
    );
}
