#!/usr/bin/env python3
"""Send both paste samples from an isolated native Desktop to a fixture model."""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import re
import secrets
import select
import socket
import socketserver
import tempfile
import threading


HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("verify_desktop", HERE / "verify-jcode-desktop.py")
VERIFY = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(VERIFY)
JS = "\n".join(["const load = async () => tools.mcp__xdev__gitlab_api_get();"]
               + [f"// JS line {n}" for n in range(1, 15)])
MARKDOWN = "\n".join(["# Notes", "- Review this", "## 文字起こし"]
                     + [f"{n:02}:00 transcript paragraph" for n in range(1, 148)])
PROSE = "Inspect the JS. tools.mcp__xdev__gitlab_api_get "
BETWEEN = " new "


def ndjson(path):
    if not path.exists():
        return []
    lines = path.read_bytes().splitlines(keepends=True)
    return [json.loads(line) for line in lines if line.endswith(b"\n")]


def fenced(number, kind, body):
    return f"\n\n[Paste #{number}: {kind}, {len(body.encode())} bytes]\n```{kind}\n{body}\n```\n\n"


def model_text(message):
    content = message.get("content", "")
    return content if isinstance(content, str) else "\n".join(p.get("text", "") for p in content)


class WireRelay(socketserver.BaseRequestHandler):
    def handle(self):
        with socket.socket(socket.AF_UNIX) as upstream:
            upstream.connect(str(self.server.upstream))
            peers = {self.request: upstream, upstream: self.request}
            pending = b""
            while peers:
                for source in select.select(list(peers), [], [], 5)[0]:
                    dest = peers[source]
                    packet = source.recv(65536)
                    if not packet:
                        peers.pop(source)
                        try:
                            dest.shutdown(socket.SHUT_WR)
                        except OSError:
                            pass  # The other peer may already have closed its end.
                        continue
                    if source is self.request:
                        lines = (pending + packet).split(b"\n")
                        pending = lines.pop()
                        for line in lines:
                            with self.server.lock, self.server.wire.open("ab") as log:
                                log.write(line + b"\n")
                    dest.sendall(packet)


class Fixture(VERIFY.Instance):
    relay = None

    def native(self, request):
        attempts = 4 if request.get("action") == "list" else 1
        for attempt in range(attempts):
            try:
                return super().native(request)
            except RuntimeError as err:
                if attempt + 1 == attempts or "UI response timed out" not in str(err):
                    raise

    def start_desktop(self, env, modes, suffix=""):
        self.desktop_env, self.desktop_modes = dict(env), list(modes)
        super().start_desktop({**env, "JCODE_TEST_SESSION": "1"}, modes, suffix)

    def screenshot(self, name, selector=None):
        try:
            return super().screenshot(name, selector)
        except RuntimeError as err:
            if "UI response timed out" not in str(err):
                raise
        path = self.run / name

        def complete_png():
            data = path.read_bytes() if path.exists() else b""
            return data if data.endswith(b"IEND\xaeB`\x82") else None

        png = self.runtime_wait(complete_png, f"in-flight capture {name}")
        return {"path": str(path), "sha256": hashlib.sha256(png).hexdigest(), "bytes": len(png)}

    def start_background_runtime(self, env):
        super().start_background_runtime(env)
        wire = self.profile / "jcode/wire.sock"
        self.relay = socketserver.ThreadingUnixStreamServer(str(wire), WireRelay)
        self.relay.daemon_threads = True
        self.relay.upstream = self.api_socket
        self.relay.wire = self.run / "paste-wire.jsonl"
        self.relay.lock = threading.Lock()
        threading.Thread(target=self.relay.serve_forever, daemon=True).start()
        env["JCODE_DESKTOP_CONTROL_RUNTIME_SOCKET"] = str(wire)

    def start_background_daemon(self):
        self.daemon = self.runtime_spawn(
            "private-daemon", [*self.runtime_cli, "serve", "--socket", str(self.legacy_socket)])
        self.runtime_wait(self.legacy_socket.is_socket, "private daemon socket")
        self.api_bridge = self.runtime_spawn(
            "private-bridge", [*self.runtime_cli, "api-bridge", "--api-socket", str(self.api_socket)])
        self.runtime_wait(self.api_socket.is_socket, "private API bridge socket")

    def press(self, key):
        return self.drive("press_key", {"key": f"fixture:{key}"})

    def panel(self):
        return self.drive("state")["panel"]

    def compose(self, baseline):
        self.drive("focus")
        self.drive("set_composer", {"text": PROSE})
        self.press(f"paste-text:{JS}")
        for key in ("space", "n", "e", "w", "space"):
            self.press(f"type-character:{key}")
        self.press(f"paste-text:{MARKDOWN}")
        draft = self.panel()["composer"]
        if baseline:
            assert "[Pasted text, 15 lines]" in draft and "[Pasted text, 150 lines]" in draft, draft
        else:
            assert draft == PROSE + "[Paste #1, 15 lines]" + BETWEEN + "[Paste #2, 150 lines]", draft
        return self.screenshot("paste-composer.png")

    def exercise(self, baseline):
        self.runtime_wait(lambda: not self.panel()["status"].startswith("lost:"), "attached Desktop")
        proof = {"composer": self.compose(baseline)}
        self.press("enter")

        def submitted_prompt():
            for frame in ndjson(self.relay.wire):
                prompt = frame.get("prompt", frame)
                if isinstance(prompt, dict) and str(prompt.get("content", "")).startswith(PROSE):
                    return prompt
            return None

        wire = self.runtime_wait(submitted_prompt, "Desktop send frame")
        requests = self.run / "fake-requests.jsonl"

        def captured_prompt():
            for call in ndjson(requests):
                for item in call["messages"]:
                    if item.get("role") != "user":
                        continue
                    # The runtime prefixes user turns with their recorded time.
                    raw = model_text(item)
                    text = re.sub(r"^\[\d{4}-\d\d-\d\dT[^\]\n]+\] ", "", raw, count=1)
                    if text.startswith(PROSE):
                        return raw, text
            return None

        raw, captured = self.runtime_wait(captured_prompt, "model-visible user prompt")
        (self.run / "paste-model-visible.txt").write_bytes(raw.encode())
        if baseline:
            assert not wire.get("attachments"), wire
            assert captured == wire["content"] == PROSE + JS + BETWEEN + MARKDOWN
            return {**proof, "baseline_reproduced_flattening": True}

        compact = PROSE + "[#paste 1]" + BETWEEN + "[#paste 2]"
        attachments = [{"type": "pasted_text", "text": text, "anchor": i}
                       for i, text in enumerate((JS, MARKDOWN), 1)]
        assert wire["content"] == compact and wire["attachments"] == attachments, wire
        assert captured.encode() == (PROSE + fenced(1, "javascript", JS) + BETWEEN
                                     + fenced(2, "markdown", MARKDOWN)).encode(), captured
        session = {"session_id": self.target["session_id"]}

        def persisted_user():
            _, history = self.harness_requests([("attach_session", session), ("get_history", session)])
            return next((message for message in history["messages"] if message.get("role") == "user"), None)

        user = self.runtime_wait(persisted_user, "persisted user attachment history")
        assert user["content"] == compact and user["attachments"] == attachments, user
        items = self.panel()["loaded_transcript_items"]
        row = next(i for i, item in enumerate(items)
                   if isinstance(item.get("User"), dict) and item["User"]["text"] == compact)
        assert items[row]["User"]["pastes"] == [{"text": a["text"], "anchor": a["anchor"]}
                                                for a in attachments]
        assert self.panel()["expanded_paste"] is None
        proof["collapsed"] = self.screenshot("paste-sent-collapsed.png")
        self.drive("click", {"selector": f"sent-paste-{row}-1"})
        assert self.panel()["expanded_paste"] == [row, 1]
        proof["expanded"] = self.screenshot("paste-sent-expanded.png")
        sid = self.target["session_id"]
        self.runtime_stop(self.process)
        self.runtime_stop(self.api_bridge)
        self.runtime_stop(self.daemon)
        self.api_socket.unlink(missing_ok=True)
        self.legacy_socket.unlink(missing_ok=True)
        self.start_background_daemon()
        self.start_desktop(self.desktop_env, self.desktop_modes, suffix="-reopened")
        assert self.target["session_id"] == sid
        def restored():
            rows = self.panel()["loaded_transcript_items"]
            return next(((i, row["User"]) for i, row in enumerate(rows)
                         if isinstance(row.get("User"), dict) and row["User"]["text"] == compact), None)
        row, prompt = self.runtime_wait(restored, "both persisted pastes after restart")
        assert prompt["pastes"] == [{"text": a["text"], "anchor": a["anchor"]} for a in attachments]
        self.drive("click", {"selector": f"sent-paste-{row}-1"})
        assert self.panel()["expanded_paste"] == [row, 1]
        proof["reopened"] = self.screenshot("paste-reopened-expanded.png")
        return {**proof, "wire": "paste-wire.jsonl", "model": "paste-model-visible.txt",
                "history_exact": True, "attachment_lines": [15, 150]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--desktop", type=Path, required=True)
    parser.add_argument("--jcode", type=Path)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--expect-baseline", action="store_true",
                        help="use a base Desktop with only the private paste fixture hook backported")
    parser.add_argument("--composer-only", action="store_true", help="capture the draft without a daemon")
    args = parser.parse_args()
    if not args.composer_only and args.jcode is None:
        parser.error("--jcode is required for the full journey")
    VERIFY.require_safe_host()
    evidence = args.evidence.resolve()
    evidence.mkdir(mode=0o700, parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory(prefix="jdp-", dir="/tmp") as directory:
        scratch = Path(directory).resolve()
        token = secrets.token_hex(16)
        owner = scratch / ".owner"
        owner.write_text(token)
        owner.chmod(0o600)
        (scratch / "control").mkdir(mode=0o700)
        manifest = {"schema": VERIFY.SCHEMA, "evidence": str(evidence), "phase": "starting",
                    "scratch": str(scratch), "token": token,
                    "fixture": "empty" if args.composer_only else "swarm-dm",
                    "binary": str(args.desktop.resolve(strict=True)),
                    "jcode_bin": str(args.jcode.resolve(strict=True)) if args.jcode else None,
                    "sources": VERIFY.source_identity()}
        fixture = Fixture(evidence, manifest)
        try:
            fixture.start()
            proof = ({"composer": fixture.compose(args.expect_baseline)} if args.composer_only
                     else fixture.exercise(args.expect_baseline))
            VERIFY.save(evidence / "paste-proof.json", proof)
            print(json.dumps(proof))
        finally:
            fixture.cleanup("paste acceptance finished")
            if fixture.relay is not None:
                fixture.relay.shutdown()
                fixture.relay.server_close()


if __name__ == "__main__":
    main()
