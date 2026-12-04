#!/usr/bin/env python3
"""Send both paste samples from an isolated native Desktop to a fixture model."""
import argparse
import importlib.util
import json
from pathlib import Path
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
MARKDOWN = "\n".join(["# Notes", "- Review this", "## Транскрипт"]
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
                        dest.shutdown(socket.SHUT_WR)
                        continue
                    if source is self.request:
                        lines = (pending + packet).split(b"\n")
                        pending = lines.pop()
                        for line in lines:
                            frame = json.loads(line)
                            if frame.get("req") == "send_message":
                                with self.server.lock, self.server.wire.open("ab") as log:
                                    log.write(line + b"\n")
                    dest.sendall(packet)


class Fixture(VERIFY.Instance):
    relay = None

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

    def press(self, key):
        return self.drive("press_key", {"key": f"fixture:{key}"})

    def exercise(self, baseline):
        def panel():
            return self.drive("state")["panel"]

        self.runtime_wait(lambda: not panel()["status"].startswith("lost:"), "attached Desktop")
        self.drive("focus")
        self.drive("set_composer", {"text": PROSE})
        self.press(f"paste-text:{JS}")
        for key in ("space", "n", "e", "w", "space"):
            self.press(f"type-character:{key}")
        self.press(f"paste-text:{MARKDOWN}")
        draft = panel()["composer"]
        if baseline:
            assert "[Pasted text, 15 lines]" in draft and "[Pasted text, 150 lines]" in draft, draft
        else:
            assert draft == PROSE + "[Paste #1, 15 lines]" + BETWEEN + "[Paste #2, 150 lines]", draft
        proof = {"composer": self.screenshot("paste-composer.png")}
        self.press("enter")
        wire = self.runtime_wait(lambda: next(iter(ndjson(self.relay.wire)), None), "Desktop send frame")
        requests = self.run / "fake-requests.jsonl"

        def captured_prompt():
            for call in ndjson(requests):
                for item in call["messages"]:
                    if item.get("role") == "user" and model_text(item).startswith(PROSE):
                        return model_text(item)
            return None

        captured = self.runtime_wait(captured_prompt, "model-visible user prompt")
        (self.run / "paste-model-visible.txt").write_bytes(captured.encode())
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
        def persisted_user():
            history, = self.harness_requests([("get_history", {"session_id": self.target["session_id"]})])
            return next((message for message in history["messages"] if message.get("role") == "user"), None)

        user = self.runtime_wait(persisted_user, "persisted user attachment history")
        assert user["content"] == compact and user["attachments"] == attachments, user
        items = panel()["loaded_transcript_items"]
        row = next(i for i, item in enumerate(items)
                   if isinstance(item.get("User"), dict) and item["User"]["text"] == compact)
        assert items[row]["User"]["pastes"] == [{"text": a["text"], "anchor": a["anchor"]}
                                                for a in attachments]
        assert panel()["expanded_paste"] is None
        proof["collapsed"] = self.screenshot("paste-sent-collapsed.png")
        self.drive("click", {"selector": f"sent-paste-{row}-1"})
        assert panel()["expanded_paste"] == [row, 1]
        proof["expanded"] = self.screenshot("paste-sent-expanded.png")
        return {**proof, "wire": "paste-wire.jsonl", "model": "paste-model-visible.txt",
                "history_exact": True, "attachment_lines": [15, 150]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--desktop", type=Path, required=True)
    parser.add_argument("--jcode", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--expect-baseline", action="store_true",
                        help="use a base Desktop with only the private paste fixture hook backported")
    args = parser.parse_args()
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
                    "scratch": str(scratch), "token": token, "fixture": "swarm-dm",
                    "binary": str(args.desktop.resolve(strict=True)),
                    "jcode_bin": str(args.jcode.resolve(strict=True)), "sources": VERIFY.source_identity()}
        fixture = Fixture(evidence, manifest)
        try:
            fixture.start()
            proof = fixture.exercise(args.expect_baseline)
            VERIFY.save(evidence / "paste-proof.json", proof)
            print(json.dumps(proof))
        finally:
            fixture.cleanup("paste acceptance finished")
            if fixture.relay is not None:
                fixture.relay.shutdown()
                fixture.relay.server_close()


if __name__ == "__main__":
    main()
