#!/usr/bin/env python3
"""Answer a nested spawn depth approval and a descendant worker's question in Desktop.

Launches a private daemon from the sibling jcode checkout with a scripted
provider and the real Desktop binary in a hidden window attached to one root
session. The root's model asks to spawn a worker two levels deep, which needs
the owner's depth approval; after that the worker asks the owner a question that
Desktop shows on the root. Each card is checked for its kind, its worker label
and its options, answered with the keys a person presses, and the answers are
confirmed against the provider's next request.

Usage: accept-descendant-ask.py --desktop BIN --jcode BIN --evidence DIR
"""
import argparse
import importlib.util
import json
import secrets
import tempfile
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("verify_desktop", HERE / "verify-jcode-desktop.py")
VERIFY = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(VERIFY)
RELOAD_SPEC = importlib.util.spec_from_file_location(
    "accept_ask_reload", HERE.parent.parent / "jcode/scripts/accept-ask-reload.py")
RELOAD = importlib.util.module_from_spec(RELOAD_SPEC)
RELOAD_SPEC.loader.exec_module(RELOAD)
Provider = RELOAD.Provider

ALLOW, DENY = 1, 0  # the depth card offers Deny, then Allow for this session
DEPTH_OPTIONS = ["Deny", "Allow for this session"]
WORKER_OPTIONS = ["Alpha (Recommended)", "Beta"]
ROOT_PROMPT = "Spawn a nested worker that asks me a question."
WORKER_PROMPT = "WORKER-TASK ask the owner"
WORKER_LABEL = "asker"


class NestedProvider(Provider):
    """A root that spawns a two-level worker, and a worker that asks."""

    requests = []

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        messages = request.get("messages", [])
        self.requests.append(messages)
        worker = any(message.get("role") == "user" and WORKER_PROMPT in json.dumps(message)
                     for message in messages)
        has_result = any(message.get("role") == "tool" for message in messages)
        if worker and not has_result:
            arguments = {"intent": "fixture", "questions": [{
                "question": "Choose?", "options": [{"label": "Alpha (Recommended)"}, {"label": "Beta"}]}]}
            call = ("call-worker-ask", "ask", arguments)
        elif not worker and not has_result:
            arguments = {"action": "spawn", "prompt": WORKER_PROMPT, "label": WORKER_LABEL,
                         "isolation": "shared", "spawn": {"depth": 2, "max_agents": 4}}
            call = ("call-root-spawn", "swarm", arguments)
        else:
            call = None
        if call:
            name, function, arguments = call
            delta = {"role": "assistant", "tool_calls": [{"index": 0, "id": name, "type": "function",
                     "function": {"name": function, "arguments": json.dumps(arguments)}}]}
            finish = "tool_calls"
        else:
            delta = {"role": "assistant", "content": "worker continued" if worker else "spawned"}
            finish = "stop"
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for choice in [{"index": 0, "delta": delta}, {"index": 0, "delta": {}, "finish_reason": finish}]:
            self.wfile.write(b"data: " + json.dumps({"id": "fake", "object": "chat.completion.chunk",
                                                     "model": "fake-model", "choices": [choice]}).encode() + b"\n\n")
        self.wfile.write(b"data: [DONE]\n\n")
        self.wfile.flush()

    @staticmethod
    def worker_answer():
        for messages in NestedProvider.requests:
            if WORKER_PROMPT in json.dumps(messages) and any(
                    message.get("role") == "tool" for message in messages):
                text = json.dumps(messages)
                if "Beta" in text:
                    return True
        return False


class Fixture(VERIFY.Instance):
    def start_background_runtime(self, env):
        self.runtime_env = {**env, "JCODE_TEST_SESSION": "1"}
        runtime = self.runtime_env
        self.legacy_socket = self.profile / "jcode/legacy.sock"
        self.api_socket = self.profile / "jcode/api.sock"
        self.provider = ThreadingHTTPServer(("127.0.0.1", 0), NestedProvider)
        threading.Thread(target=self.provider.serve_forever, daemon=True).start()
        runtime.update(
            JCODE_PROVIDER="openai-compatible", JCODE_MODEL="fake-model",
            OPENAI_COMPAT_API_KEY="fixture-only",
            JCODE_OPENAI_COMPAT_DEFAULT_MODEL="fake-model",
            JCODE_OPENAI_COMPAT_API_BASE=f"http://127.0.0.1:{self.provider.server_port}/v1",
            JCODE_SOCKET=str(self.legacy_socket), JCODE_API_SOCKET=str(self.api_socket),
        )
        # default_depth 1 lets the root spawn leaves; depth 2 must be approved.
        (self.profile / "jcode/config.toml").write_text(
            "[server]\nmobile_push = false\n\n[agents.nesting]\ndefault_depth = 1\nmax_depth = 3\n")
        self.runtime_cli = [self.manifest["jcode_bin"], "--no-update", "--no-selfdev",
                            "--provider", "openai-compatible", "--model", "fake-model"]
        self.daemon = self.runtime_spawn("private-daemon", [*self.runtime_cli, "serve", "--socket", str(self.legacy_socket)])
        self.runtime_wait(self.legacy_socket.exists, "private daemon")
        self.api_bridge = self.runtime_spawn("private-bridge", [*self.runtime_cli, "api-bridge", "--api-socket", str(self.api_socket)])
        self.runtime_wait(self.api_socket.exists, "private API bridge")
        # A debug-created session is headless, and a headless root cannot answer
        # a depth approval. Create the root the way a person does: attach, then
        # leave it running for the Desktop window that attaches next.
        client = RELOAD.Client(str(self.legacy_socket))
        client.send(type="subscribe", id=1, working_dir=str(self.profile / "home"),
                    continue_on_disconnect=True)
        session = client.until(lambda event: event.get("type") == "session")["session_id"]
        client.until(lambda event: event.get("type") == "done" and event.get("id") == 1)
        client.close()
        env.update(JCODE_TEST_SESSION="1", JCODE_DESKTOP_CONTROL_RUNTIME_SOCKET=str(self.api_socket),
                   JCODE_DESKTOP_CONTROL_RUNTIME_SESSION=session)

    def card(self, kind, header=None):
        def pending():
            ask = self.drive("state")["panel"]["ask"]
            if not ask or ask["submitting"] or not ask["option_selectors"]:
                return None
            if ask.get("kind") != kind:
                return None
            if header is not None and ask["questions"][0].get("header") != header:
                return None
            return ask
        return self.runtime_wait(pending, f"{kind} card in Desktop")

    def answer(self, ask, option, name):
        question = ask["questions"][0]
        self.screenshot(f"{name}.png")
        # A human approval is answered with the keys a person presses.
        self.drive("press_key", {"key": f"fixture:{option + 1}"})
        chosen = self.drive("state")["panel"]["ask"]["chosen"]
        assert chosen and chosen[0] == [option], chosen
        self.drive("press_key", {"key": "fixture:enter"})
        return question

    def exercise(self):
        self.runtime_wait(lambda: not self.drive("state")["panel"]["status"].startswith("lost:"), "Desktop attached")
        self.drive("set_composer", {"text": ROOT_PROMPT})
        self.drive("click", {"selector": "composer.send"})

        depth = self.card("premium_spawn", "Swarm depth")
        question = depth["questions"][0]
        assert question["question"].startswith("Allow "), question
        assert "levels below it" in question["question"], question
        assert [option["label"] for option in question["options"]] == DEPTH_OPTIONS, question["options"]
        assert depth["requester_label"] is None, depth["requester_label"]
        self.answer(depth, ALLOW, "depth-approval")

        descendant = self.card("question")
        question = descendant["questions"][0]
        assert [option["label"] for option in question["options"]] == WORKER_OPTIONS, question["options"]
        label = descendant["requester_label"]
        assert label and WORKER_LABEL in label, label
        self.answer(descendant, 1, "descendant-ask")

        self.runtime_wait(NestedProvider.worker_answer, "worker continued with the answer")
        self.runtime_wait(lambda: self.drive("state")["panel"]["ask"] is None,
                          "the answered card to close on the root")
        self.screenshot("answered.png")
        return {"depth_card": {"kind": depth["kind"], "options": DEPTH_OPTIONS},
                "descendant_card": {"kind": descendant["kind"], "requester_label": label,
                                    "options": WORKER_OPTIONS},
                "answers": ["Allow for this session", "Beta"], "passed": True}

    def cleanup(self, reason):
        if getattr(self, "provider", None):
            self.provider.shutdown()
        super().cleanup(reason)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--desktop", type=Path, required=True)
    parser.add_argument("--jcode", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    args = parser.parse_args()
    VERIFY.require_safe_host()
    run = args.evidence.resolve()
    run.mkdir(mode=0o700, parents=True)
    with tempfile.TemporaryDirectory(prefix="jdn-", dir="/tmp") as directory:
        scratch = Path(directory).resolve()
        token = secrets.token_hex(16)
        owner = scratch / ".owner"
        owner.write_text(token)
        owner.chmod(0o600)
        (scratch / "control").mkdir(mode=0o700)
        manifest = {"schema": VERIFY.SCHEMA, "evidence": str(run), "phase": "starting",
                    "scratch": str(scratch), "token": token, "fixture": "descendant-ask",
                    "binary": str(args.desktop.resolve()), "jcode_bin": str(args.jcode.resolve()),
                    "sources": VERIFY.source_identity()}
        fixture = Fixture(run, manifest)
        try:
            fixture.start()
            proof = fixture.exercise()
            VERIFY.save(run / "descendant-ask-proof.json", proof)
            print(json.dumps(proof))
        finally:
            fixture.cleanup("descendant ask acceptance finished")


if __name__ == "__main__":
    main()
