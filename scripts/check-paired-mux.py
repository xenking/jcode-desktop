#!/usr/bin/env python3
"""Run the Desktop paired gateway test against a private daemon and provider."""

import argparse
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.request import Request, urlopen


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        body = json.dumps({"data": [{"id": "fake-model", "object": "model"}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if "paired mux streaming proof" not in json.dumps(request.get("messages")):
            self.send_error(400, "Unexpected fixture prompt")
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        choices = (
            {"delta": {"role": "assistant", "content": "paired "}},
            {"delta": {"content": "stream OK"}},
            {"delta": {}, "finish_reason": "stop"},
        )
        try:
            for choice in choices:
                chunk = {"id": "fixture", "object": "chat.completion.chunk", "model": "fake-model",
                         "choices": [dict(choice, index=0)]}
                self.wfile.write(b"data: " + json.dumps(chunk).encode() + b"\n\n")
                self.wfile.flush()
                time.sleep(0.1)
            self.wfile.write(b"data: [DONE]\n\n")
        except (BrokenPipeError, ConnectionResetError):
            pass


def gateway_counts(home):
    active = opened = peak = refused = 0
    for log in sorted((home / "logs").glob("*.log")):
        for line in log.read_text(errors="replace").splitlines():
            if "Gateway: Laptop e2e connected (device: laptop-e2e," in line:
                opened += 1
                active += 1
                peak = max(active, peak)
            elif "Gateway: Laptop e2e disconnected" in line:
                active -= 1
            elif "Gateway: refused" in line and "Harness connection limit reached" in line:
                refused += 1
    print(f"gateway WebSockets: opened={opened}, peak={peak}, refused={refused}", flush=True)
    return opened, peak, refused


def check(args, root, provider):
    home, user, runtime = (root / name for name in ("jcode", "home", "run"))
    for path in (home, user, runtime):
        path.mkdir(mode=0o700)
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        port = reserve.getsockname()[1]
    (home / "config.toml").write_text(
        f'[gateway]\nenabled = true\nbind_addr = "127.0.0.1"\nport = {port}\n'
        f'harness_enabled = true\nmax_harness_connections = {args.limit}\n'
    )
    env = {
        "PATH": os.environ["PATH"], "HOME": str(user), "TMPDIR": str(runtime),
        "JCODE_HOME": str(home), "JCODE_TEST_SESSION": "1", "JCODE_GATEWAY_ENABLED": "1",
        "JCODE_TELEMETRY": "off", "JCODE_NO_AUTO_UPDATE": "1",
        "JCODE_OPENAI_COMPAT_API_BASE": f"http://127.0.0.1:{provider.server_port}/v1",
        "OPENAI_COMPAT_API_KEY": "fixture-only", "JCODE_OPENAI_COMPAT_DEFAULT_MODEL": "fake-model",
    }
    sock = runtime / "daemon.sock"
    binary = str(args.binary.resolve())
    serve = [binary, "--no-update", "--no-selfdev", "--provider", "openai-compatible",
             "--model", "fake-model", "--socket", str(sock), "serve"]
    origin = f"http://127.0.0.1:{port}"
    with (root / "serve.log").open("w") as log:
        daemon = subprocess.Popen(serve, env=env, cwd=root, stdout=log, stderr=subprocess.STDOUT)
        try:
            for _ in range(100):
                try:
                    with urlopen(origin + "/health", timeout=1) as response:
                        print(response.read().decode(), flush=True)
                    break
                except OSError:
                    if daemon.poll() is not None:
                        raise RuntimeError((root / "serve.log").read_text())
                    time.sleep(0.1)
            else:
                raise RuntimeError("Private gateway never answered /health")
            pair = subprocess.check_output([binary, "--no-update", "pair", "--harness"],
                                           env=env, cwd=root, stderr=subprocess.STDOUT, text=True)
            code = re.search(r"pairing code: (\S+)", pair).group(1)
            request = Request(origin + "/pair", method="POST", headers={"Content-Type": "application/json"},
                              data=json.dumps({"code": code, "device_id": "laptop-e2e",
                                               "device_name": "Laptop e2e", "scope": "harness"}).encode())
            with urlopen(request, timeout=5) as response:
                token = json.load(response)["token"]
            client_env = dict(os.environ, JCODE_HOME=str(home / "client"), JCODE_TEST_SESSION="1",
                              TMPDIR=str(runtime), JCODE_PAIRED_E2E_ENDPOINT=origin,
                              JCODE_PAIRED_E2E_TOKEN=token, JCODE_PAIRED_E2E_SOCKET=str(sock),
                              JCODE_PAIRED_E2E_TABS=str(args.tabs), JCODE_PAIRED_E2E_EXPECT="fits",
                              JCODE_PAIRED_E2E_STREAM="1", JCODE_PAIRED_E2E_LIMIT=str(args.limit))
            Path(client_env["JCODE_HOME"]).mkdir(mode=0o700)
            test = "a_paired_machine_with_many_tabs" if args.mode != "retry" else "a_full_legacy_gateway_recovers_a_waiting_tab"
            volume = "/System/Volumes/Data" if sys.platform == "darwin" else args.desktop
            subprocess.run(["df", "-h", volume], check=True)
            disk = os.statvfs(volume)
            if disk.f_bavail * disk.f_frsize <= 20 * 1024**3:
                raise RuntimeError("Need more than 20 GiB free before building")
            result = subprocess.run(["justrust", "test", "-p", "jcode-desktop-harness", "--lib", test,
                                     "--", "--ignored", "--nocapture"], env=client_env, cwd=args.desktop)
            opened, peak, refused = gateway_counts(home)
            if result.returncode:
                return result.returncode
            if args.mode == "mux":
                assert (opened, peak, refused) == (1, 1, 0), "expected exactly one physical gateway WebSocket"
            elif args.mode == "legacy":
                assert peak > 1 and refused == 0, "expected the legacy text protocol to use multiple sockets"
            else:
                assert peak == args.limit, "expected the legacy gateway to reach capacity"
            return 0
        finally:
            daemon.terminate()
            try:
                daemon.wait(timeout=10)
            except subprocess.TimeoutExpired:
                daemon.kill()
                daemon.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--desktop", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--tabs", type=int, default=17)
    parser.add_argument("--limit", type=int, default=4)
    parser.add_argument("--mode", choices=("mux", "legacy", "retry"), default="mux")
    args = parser.parse_args()
    if args.tabs < 2 or args.limit < 4:
        parser.error("requires at least two tabs and four gateway slots")
    with ThreadingHTTPServer(("127.0.0.1", 0), Provider) as provider, tempfile.TemporaryDirectory(prefix="jpm.", dir="/tmp") as temp:
        threading.Thread(target=provider.serve_forever, daemon=True).start()
        try:
            return check(args, Path(temp), provider)
        finally:
            provider.shutdown()


if __name__ == "__main__":
    raise SystemExit(main())
