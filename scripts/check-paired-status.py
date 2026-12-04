#!/usr/bin/env python3
"""Run the Desktop parity test against a private jcode daemon and loopback gateway."""

import argparse
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.request import Request, urlopen

MODEL = "kimi-k2.5"
ACCOUNT = "parity-account"


class Provider(BaseHTTPRequestHandler):
    release = threading.Event()
    workers = []
    root_key = None

    def log_message(self, *_):
        pass

    def do_GET(self):
        value = {"data": [{"id": MODEL, "object": "model"}]}
        if self.path.rstrip("/").endswith("/usage"):
            percent = 99 if self.headers.get("Authorization") == "Bearer fixture-main-key" else 0
            value = {"usage": {"rolling": {"status": "ok", "percent": percent,
                                             "resetsAt": "2099-01-01T00:00:00Z"}}}
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps(value).encode())

    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        if b"PARITY-ROOT" in body and b"PARITY-WORKER" not in body:
            type(self).root_key = self.headers.get("Authorization")
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for task in (b"PARITY-WORKER-A", b"PARITY-WORKER-B"):
            if task in body:
                self.workers.append(task)
                self.release.wait(timeout=120)
                break
        usage = {"prompt_tokens": 41000, "completion_tokens": 2, "total_tokens": 41002}
        chunks = [
            {"choices": [{"index": 0, "delta": {"role": "assistant", "content": "fixture complete"}}]},
            {"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]},
            {"choices": [], "usage": usage},
        ]
        try:
            for chunk in chunks:
                frame = {"id": "parity", "object": "chat.completion.chunk", "model": MODEL, **chunk}
                self.wfile.write(b"data: " + json.dumps(frame).encode() + b"\n\n")
            self.wfile.write(b"data: [DONE]\n\n")
        except (BrokenPipeError, ConnectionResetError):
            pass


def until(fn, timeout=20):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            if result := fn():
                return result
        except OSError:
            pass
        time.sleep(0.05)
    raise AssertionError(f"Timed out waiting for {fn.__name__}")


def seed(path, project):
    client = socket.socket(socket.AF_UNIX)
    client.settimeout(30)
    client.connect(str(path))
    events = client.makefile("rb")

    def send(kind, index, **fields):
        client.sendall(json.dumps({"type": kind, "id": index, **fields}).encode() + b"\n")

    def receive(predicate):
        until_at = time.monotonic() + 30
        while time.monotonic() < until_at:
            line = events.readline()
            if not line:
                break
            frame = json.loads(line)
            if predicate(frame):
                return frame
        raise AssertionError("Daemon did not send the fixture event")

    def done(index):
        return receive(lambda event: event.get("id") == index and event["type"] in ("done", "error"))

    send("subscribe", 1, working_dir=str(project), continue_on_disconnect=True)
    session = receive(lambda event: event["type"] == "session")["session_id"]
    assert done(1)["type"] == "done"
    send("set_context_cap", 2, session_id=session, max_context_tokens=125000)
    cap = receive(lambda event: event.get("id") == 2 and event["type"] in
                  ("context_cap_changed", "error"))
    assert cap["type"] == "context_cap_changed", cap
    send("message", 3, content="PARITY-ROOT: reply once")
    assert done(3)["type"] == "done"
    for index, tag in enumerate(("PARITY-WORKER-A", "PARITY-WORKER-B"), 4):
        send("comm_spawn", index, session_id=session, working_dir=str(project),
             label=tag, initial_message=tag)
        result = receive(lambda event: event.get("id") == index and event["type"] in
                         ("comm_spawn_response", "error"))
        assert result["type"] == "comm_spawn_response", result
    return session, client, events


def check(args, root, provider):
    home, user, client_home, project = (root / name for name in ("daemon", "home", "client", "project"))
    for directory in (home, user, client_home, project):
        directory.mkdir(mode=0o700)
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        port = reserve.getsockname()[1]
    (home / "config.toml").write_text(f'''
[gateway]
enabled = true
bind_addr = "127.0.0.1"
port = {port}
harness_enabled = true
max_harness_connections = 1

[routing]
mode = "auto"

[[routing.accounts]]
id = "opencode-go"
kind = "subscription"
priority = 2
on_limit = "switch"

[[routing.accounts]]
id = "opencode-go:{ACCOUNT}"
kind = "subscription"
priority = 1

[api_key_profiles.opencode-go]
base_url = "http://127.0.0.1:{provider.server_port}/v1"

[api_key_profiles.opencode-go.keys.{ACCOUNT}]
key_command = ["echo", "fixture-named-key"]
''')
    daemon_socket, api_socket = home / "d.sock", home / "api.sock"
    env = {
        "PATH": os.environ["PATH"], "HOME": str(user), "TMPDIR": str(home),
        "JCODE_HOME": str(home), "JCODE_RUNTIME_DIR": str(home), "JCODE_TEST_SESSION": "1",
        "JCODE_GATEWAY_ENABLED": "1", "JCODE_TELEMETRY": "off", "JCODE_NO_AUTO_UPDATE": "1",
        "OPENCODE_GO_API_KEY": "fixture-main-key",
    }
    cli = [str(args.binary.resolve()), "--no-update", "--no-selfdev", "--provider", "opencode-go",
           "--model", MODEL, "--socket", str(daemon_socket)]
    endpoint = f"http://127.0.0.1:{port}"
    with (root / "run.log").open("w") as log:
        daemon = subprocess.Popen(cli + ["serve"], env=env, cwd=project, stdout=log, stderr=log)
        bridge = None
        try:
            until(lambda: urlopen(endpoint + "/health", timeout=1).close() is None)
            output = subprocess.check_output(cli + ["pair", "--harness"], cwd=project, env=env,
                                             stderr=subprocess.STDOUT, text=True)
            code = re.search(r"pairing code: (\S+)", output).group(1)
            request = Request(endpoint + "/pair", method="POST",
                              headers={"Content-Type": "application/json"}, data=json.dumps({
                                  "code": code, "device_id": "parity-e2e", "device_name": "Parity Laptop",
                                  "scope": "harness",
                              }).encode())
            with urlopen(request, timeout=5) as response:
                token = json.load(response)["token"]
            bridge = subprocess.Popen(cli + ["api-bridge", "--api-socket", str(api_socket)],
                                      env=env, cwd=project, stdout=log, stderr=log)
            until(api_socket.exists)
            session, seed_client, seed_events = seed(daemon_socket, project)
            with seed_client, seed_events:
                until(lambda: set(Provider.workers) == {b"PARITY-WORKER-A", b"PARITY-WORKER-B"})
                assert Provider.root_key == "Bearer fixture-named-key", Provider.root_key
                test_env = dict(env, TMPDIR=str(client_home), JCODE_RUNTIME_DIR=str(client_home),
                                JCODE_HOME=str(client_home),
                                JCODE_PAIRED_PARITY_ENDPOINT=endpoint, JCODE_PAIRED_PARITY_TOKEN=token,
                                JCODE_PAIRED_PARITY_API=str(api_socket), JCODE_PAIRED_PARITY_SESSION=session)
                return subprocess.run([str(args.test.resolve()), "paired_status_matches_local", "--ignored",
                                       "--nocapture", "--test-threads=1"], env=test_env).returncode
        except Exception:
            print((root / "run.log").read_text(errors="replace"))
            raise
        finally:
            Provider.release.set()
            for process in (bridge, daemon):
                if process is not None:
                    process.terminate()
                    process.wait(timeout=10)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, help="jcode CLI binary")
    parser.add_argument("test", type=Path, help="Desktop harness test binary")
    args = parser.parse_args()
    with ThreadingHTTPServer(("127.0.0.1", 0), Provider) as provider, \
         tempfile.TemporaryDirectory(prefix="jcp.", dir="/tmp") as directory:
        threading.Thread(target=provider.serve_forever, daemon=True).start()
        raise SystemExit(check(args, Path(directory), provider))


if __name__ == "__main__":
    main()
