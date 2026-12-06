//! Live check of transcript file references through Desktop's real bridge and
//! a real jcode daemon. Nothing is faked between `Bridge` and the host.
//!
//! ```text
//! JCODE_LIVE_DAEMON_BINARY=/path/to/jcode \
//!   justrust test -p jcode-desktop-harness live_file_references -- --ignored
//! ```

use std::path::Path;
use std::process::{Child, Command as Process, Stdio};
use std::time::{Duration, Instant};

use jcode_sdk::api::{FileReferenceKind, FileReferencePreview, FileReferenceResolution};
use jcode_sdk::{ConnectOptions, JcodeClient};

use super::*;

struct Daemon {
    binary: std::path::PathBuf,
    root: tempfile::TempDir,
    bridge: Option<Child>,
}

impl Daemon {
    fn command(&self, args: &[&str]) -> Process {
        let root = self.root.path();
        let var = |name: &str| root.join(name).display().to_string();
        let mut command = Process::new(&self.binary);
        command
            .args(["--no-update", "--no-selfdev"])
            .args(args)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", var("home"))
            .env("USER", "test")
            .env("TMPDIR", var("run"))
            .env("XDG_RUNTIME_DIR", var("run"))
            .env("JCODE_HOME", var("jcode"))
            .env("JCODE_RUNTIME_DIR", var("run"))
            .env("JCODE_SOCKET", var("run/j.sock"))
            .env("JCODE_TEST_SESSION", "1")
            .env("JCODE_NO_TELEMETRY", "1")
            .env("JCODE_NO_AUTO_UPDATE", "1")
            .current_dir(root);
        command
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if let Some(mut bridge) = self.bridge.take() {
            let _ = bridge.kill();
            let _ = bridge.wait();
        }
        let _ = self.command(&["server", "stop", "--force"]).output();
    }
}

fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
#[ignore = "live: starts a private jcode daemon from JCODE_LIVE_DAEMON_BINARY"]
fn live_file_references_resolve_and_open_on_a_real_session_host() {
    let binary = std::env::var_os("JCODE_LIVE_DAEMON_BINARY")
        .expect("JCODE_LIVE_DAEMON_BINARY names a jcode binary");
    // Unix socket paths are short, so the private home lives directly in /tmp.
    let root = tempfile::Builder::new()
        .prefix("r3lf-")
        .tempdir_in("/tmp")
        .unwrap();
    for name in ["home", "run", "jcode", "project"] {
        std::fs::create_dir(root.path().join(name)).unwrap();
    }
    let project = root.path().canonicalize().unwrap().join("project");
    for name in ["report.md", "details.md", "dm.md"] {
        write(&project.join("docs").join(name), &format!("# {name}\n"));
    }
    write(&project.join("notes.txt"), "Text preview\n");

    let mut daemon = Daemon {
        binary: binary.into(),
        root,
        bridge: None,
    };
    let started = daemon
        .command(&["server", "start", "--json"])
        .output()
        .unwrap();
    assert!(
        started.status.success(),
        "server start: {}{}",
        String::from_utf8_lossy(&started.stdout),
        String::from_utf8_lossy(&started.stderr)
    );
    let api_socket = daemon.root.path().join("jcode/api.sock");
    daemon.bridge = Some(
        daemon
            .command(&["api-bridge", "--api-socket"])
            .arg(&api_socket)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let connect = || {
        JcodeClient::connect(ConnectOptions {
            socket_path: Some(api_socket.clone()),
            ensure_runtime: false,
            ..ConnectOptions::default()
        })
    };
    wait_for("the harness API bridge", || connect().is_ok());
    let client = connect().unwrap();
    let session = client
        .create_session(Some(project.display().to_string()))
        .unwrap()
        .session_id;
    client.attach_session(&session).unwrap();

    // Desktop's own bridge, pointed at the private daemon the same way its
    // control acceptance tests do.
    // SAFETY: this ignored test runs alone, before the bridge thread starts.
    unsafe {
        std::env::set_var("JCODE_HOME", daemon.root.path().join("jcode"));
        std::env::set_var("JCODE_TEST_SESSION", "1");
        std::env::set_var("JCODE_DESKTOP_SCREENSHOT", "1");
        std::env::set_var("JCODE_DESKTOP_CONTROL_TEST", "1");
        std::env::set_var("JCODE_DESKTOP_CONTROL_RUNTIME_SOCKET", &api_socket);
    }
    assert_eq!(controlled_runtime_socket().as_deref(), Some(&*api_socket));
    let bridge = spawn();
    bridge.send(Command::Watch {
        session_id: session.clone(),
    });

    let resolve = |references: &[&str]| {
        let (reply, answers) = async_channel::bounded(1);
        bridge.send(Command::ResolveFileReferences {
            session_id: session.clone(),
            references: references.iter().map(|r| (*r).to_owned()).collect(),
            reply,
        });
        answers.recv_blocking().unwrap().unwrap()
    };
    let found = |path: &str, kind, line| FileReferenceResolution::Found {
        path: project.join(path).display().to_string(),
        kind,
        line,
    };
    assert_eq!(
        resolve(&[
            "docs/report.md",
            "docs/details.md:12",
            "docs/dm.md",
            "notes.txt:12",
            "docs/missing.md",
        ]),
        [
            found("docs/report.md", FileReferenceKind::Text, None),
            found("docs/details.md", FileReferenceKind::Text, Some(12)),
            found("docs/dm.md", FileReferenceKind::Text, None),
            found("notes.txt", FileReferenceKind::Text, Some(12)),
            FileReferenceResolution::Missing,
        ],
    );

    let open = || {
        let (reply, preview) = async_channel::bounded(1);
        bridge.send(Command::OpenFileReference {
            session_id: session.clone(),
            path: project.join("docs/report.md").display().to_string(),
            reply,
        });
        preview.recv_blocking().unwrap().unwrap()
    };
    let expected = FileReferencePreview::Text {
        content: "# report.md\n".into(),
    };
    assert_eq!(open(), expected);
    bridge.send(Command::Unwatch {
        session_id: session.clone(),
    });
    assert_eq!(open(), expected, "a preview can outlive its source chat");
}
