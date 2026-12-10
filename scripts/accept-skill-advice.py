#!/usr/bin/env python3
"""Drive skill suggestions and mode states in hidden macOS Desktop.

A private daemon, API bridge and loopback provider back one session. The
provider answers the skill judge with the first candidate it lists, so the
suggestion row is real daemon output. Todo writes move a pinned mode with
declared `states` from `plan` to `build`, which must show beside its icon.
"""
import argparse
from http.server import ThreadingHTTPServer
import importlib.util
import json
from pathlib import Path
import re
import secrets
import shutil
import tempfile
import threading
import time


def load(path, name):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


HERE = Path(__file__).resolve().parent
VERIFY = load(HERE / "verify-jcode-desktop.py", "verify_desktop")
ASK = load(HERE.parent.parent / "jcode/scripts/accept-ask-reload.py", "ask_runtime")

JUDGE_MARKER = "You watch a coding session"
REVIEW_BODY = "REVIEW-HELPER-BODY-MARKER"
LINT_BODY = "LINT-MODE-BODY-MARKER"
SKILLS = {
    "flow-mode": (
        "---\nname: flow-mode\ndescription: A staged plan and build workflow\nmode: true\n"
        "suggests: review-helper, test-helper, lint-mode, doc-helper\nstates:\n"
        "  - plan | Planning | 📝\n  - build | Building | check\n  - verify\n---\n"
        "Work in stages.\n"
    ),
    "review-helper": (
        "---\nname: review-helper\ndescription: Review the finished change\n---\n"
        f"{REVIEW_BODY}\nReview the change.\n"
    ),
    "test-helper": "---\nname: test-helper\ndescription: Write tests for the change\n---\nWrite tests.\n",
    "lint-mode": (
        "---\nname: lint-mode\ndescription: Keep the linter clean while working\nmode: true\n"
        f"icon: zap\n---\n{LINT_BODY}\nRun the linter.\n"
    ),
    "doc-helper": "---\nname: doc-helper\ndescription: Document the change\n---\nWrite docs.\n",
}


def todo_call(active):
    item = lambda name, phase: {"name": name,
                                "status": "in_progress" if phase == active else
                                ("completed" if phase < active else "pending"),
                                "priority": "high", "confidence": "plausible"}
    return {"intent": "track the parser work", "phases": [
        {"phase": 1, "lanes": [{"lane": "plan", "items": [item("Sketch the parser", 1)]}]},
        {"phase": 2, "lanes": [{"lane": "build", "items": [item("Write the parser", 2)]}]},
    ]}


class Provider(ASK.Provider):
    judge_calls = []
    turns = []

    def respond(self, delta, finish):
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for choice in ({"index": 0, "delta": delta}, {"index": 0, "delta": {}, "finish_reason": finish}):
            chunk = {"id": "advice-fixture", "object": "chat.completion.chunk",
                     "model": "fake-model", "choices": [choice]}
            self.wfile.write(b"data: " + json.dumps(chunk).encode() + b"\n\n")
        self.wfile.write(b"data: [DONE]\n\n")
        self.wfile.flush()

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        messages = request.get("messages", [])
        text = json.dumps(messages)
        if JUDGE_MARKER in text:
            prompt = str(messages[-1]["content"])
            used = set(re.findall(r"(?m)^(?:Used|Dismissed) skills: (.*)$", prompt))
            used = {name.strip() for line in used for name in line.split(",")}
            candidates = re.findall(r"(?m)^- ([\w-]+)(?: \(mode\))?: ", prompt.split("Candidate skills:")[-1]
                                    .split("Pinned mode states:")[0])
            skill = next((name for name in candidates if name not in used), None)
            verdict = {"skill": skill, "reason": "The parser plan is ready for a careful second look before more code lands on it.",
                       "confidence": 0.9, "state": None}
            self.judge_calls.append({"candidates": candidates, "excluded": sorted(used),
                                     "verdict": verdict, "time": time.monotonic()})
            return self.respond({"role": "assistant", "content": json.dumps(verdict)}, "stop")
        user = next((i for i in range(len(messages) - 1, -1, -1) if messages[i]["role"] == "user"), None)
        prompt = str(messages[user]["content"]) if user is not None else ""
        results = sum(message["role"] == "tool" for message in messages[(user or 0) + 1:])
        self.turns.append({"prompt": prompt[-200:], "tool_results": results,
                           "review_bodies": text.count(REVIEW_BODY),
                           "lint_bodies": text.count(LINT_BODY),
                           "accepted_review": "Use /review-helper for the current task." in text,
                           "last_tool": next((str(message["content"])[:600] for message in reversed(messages)
                                              if message["role"] == "tool"), None)})
        if "Slow turn" in prompt:
            time.sleep(4)
        active = 1 if "Plan the parser" in prompt else 2 if "Build the parser" in prompt else None
        if active and results == 0:
            return self.respond({"role": "assistant", "tool_calls": [{
                "index": 0, "id": f"advice-todo-{active}", "type": "function",
                "function": {"name": "todo", "arguments": json.dumps(todo_call(active))}}]}, "tool_calls")
        return self.respond({"role": "assistant", "content": "Done."}, "stop")


class Fixture(VERIFY.Instance):
    def start_background_runtime(self, env):
        self.runtime_env = {**env, "JCODE_TEST_SESSION": "1"}
        self.legacy_socket = self.profile / "jcode/legacy.sock"
        self.api_socket = self.profile / "jcode/api.sock"
        self.runtime_env.update(
            JCODE_PROVIDER="openai-compatible", JCODE_MODEL="fake-model",
            OPENAI_COMPAT_API_KEY="fixture-only", JCODE_OPENAI_COMPAT_DEFAULT_MODEL="fake-model",
            JCODE_OPENAI_COMPAT_API_BASE=self.manifest["provider"],
            JCODE_SOCKET=str(self.legacy_socket), JCODE_API_SOCKET=str(self.api_socket),
        )
        (self.profile / "jcode/config.toml").write_text(
            "[server]\nmobile_push = false\n"
            "[agents]\nmemory_model = \"inherit\"\n"
            "[skill_suggestions]\nenabled = true\nevery_turns = 1\nmin_confidence = 0.5\n"
        )
        for name, body in SKILLS.items():
            path = self.profile / "jcode/skills" / name / "SKILL.md"
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(body)
        self.runtime_cli = [self.manifest["jcode_bin"], "--no-update", "--no-selfdev"]
        self.daemon = self.runtime_spawn("private-daemon", [*self.runtime_cli, "serve", "--socket", str(self.legacy_socket)])
        self.runtime_wait(self.legacy_socket.exists, "private daemon")
        self.api_bridge = self.runtime_spawn("private-bridge", [
            *self.runtime_cli, "api-bridge", "--api-socket", str(self.api_socket),
        ])
        self.runtime_wait(self.api_socket.exists, "private API bridge")
        session_id = json.loads(self.runtime_debug(f"create_session:{self.profile / 'home'}"))["session_id"]
        # Pin the mode in the daemon before Desktop attaches: Desktop control
        # submits drafts literally, so `/mode` cannot be typed through it.
        self.pin_reply = self.runtime_command(session_id, "mode", ["flow-mode"])
        env.update(JCODE_TEST_SESSION="1", JCODE_DESKTOP_CONTROL_RUNTIME_SESSION=session_id,
                   JCODE_DESKTOP_CONTROL_RUNTIME_SOCKET=str(self.api_socket))

    def runtime_command(self, session_id, command, args):
        """One harness runtime command, retried while a turn holds the session."""
        deadline = time.monotonic() + 20
        while True:
            try:
                return self.harness_requests([
                    ("attach_session", {"session_id": session_id}),
                    ("runtime_command", {"session_id": session_id, "command": command, "args": args}),
                ])[-1]
            except RuntimeError as error:
                if "busy" not in str(error) or time.monotonic() >= deadline:
                    raise
                time.sleep(.3)

    def panel(self):
        return self.drive("state")["panel"]

    def until(self, label, predicate, timeout=40):
        deadline = time.monotonic() + timeout
        while True:
            panel = self.panel()
            if predicate(panel):
                return panel
            if time.monotonic() >= deadline:
                VERIFY.save(self.run / f"timeout-{label}.json", panel)
                raise RuntimeError(f"timed out waiting for {label}")
            time.sleep(.2)

    def submit(self, text):
        self.drive("set_composer", {"text": text})
        self.drive("send")

    @staticmethod
    def state_of(panel, mode="flow-mode"):
        return next((entry for entry in panel["skill_advice"]["mode_states"] if entry["mode"] == mode), None)

    @staticmethod
    def user_messages(panel, visible=False):
        items = panel["visible_transcript_items"] or [] if visible else panel["loaded_transcript_items"]
        items = [entry["item"] for entry in items] if visible else items
        return [item["User"] for item in items if isinstance(item, dict) and "User" in item]

    def accept_prompt_shown(self, prompt, frame):
        """The daemon-started turn's user message shows as the user's own row."""
        panel = self.until(f"user row {prompt}", lambda panel: prompt in self.user_messages(panel))
        assert self.user_messages(panel).count(prompt) == 1, self.user_messages(panel)
        # Visible rows come from the last painted frame, so wait for a repaint.
        self.until(f"visible user row {prompt}", lambda panel: prompt in self.user_messages(panel, visible=True),
                   timeout=10)
        return {"prompt": prompt, "loaded_as_user": True, "visible": True,
                "frame": self.screenshot(frame)}

    def daemon_pins(self):
        return self.runtime_command(self.target["session_id"], "skills", [])["data"]["pinned_skills"]

    def judged_after(self, count, timeout=10):
        deadline = time.monotonic() + timeout
        while len(Provider.judge_calls) == count and time.monotonic() < deadline:
            time.sleep(.2)
        time.sleep(1)
        return len(Provider.judge_calls) > count

    def suggestion(self, label, skill):
        panel = self.until(label, lambda panel: (panel["skill_advice"]["suggestion"] or {}).get("skill") == skill)
        return panel["skill_advice"]["suggestion"]

    def exercise(self):
        proof = {"frames": {}, "steps": []}
        step = lambda name, **facts: proof["steps"].append({"step": name, **facts})

        panel = self.until("pinned mode", lambda panel: panel["active_modes"] == ["flow-mode"])
        assert self.state_of(panel) is None, "a mode with no todo has no state yet"
        assert panel["skill_advice"]["suggestion"] is None
        proof["frames"]["pinned"] = self.screenshot("1-pinned-no-state.png")
        step("pinned", pin_reply=self.pin_reply.get("data"), active_modes=panel["active_modes"])

        # A plain skill: Run accepts in the daemon, which runs it once and keeps the mode.
        self.submit("Plan the parser")
        panel = self.until("plan state", lambda panel: (self.state_of(panel) or {}).get("state") == "plan")
        step("plan-state", state=self.state_of(panel))
        first = self.suggestion("plain suggestion", "review-helper")
        proof["frames"]["plan"] = self.screenshot("2-plan-state-and-suggestion.png")
        self.drive("set_composer", {"text": "Keep this draft"})
        self.drive("click", {"selector": "skill-suggestion-run"})
        panel = self.panel()
        assert panel["skill_advice"]["suggestion"] is None, "run hides at once"
        assert panel["composer"] == "Keep this draft", panel["composer"]
        self.until("accepted turn", lambda panel: any(turn["accepted_review"] for turn in Provider.turns))
        panel = self.until("pins after accept", lambda panel: panel["active_modes"] == ["flow-mode"]
                           and (self.state_of(panel) or {}).get("state") == "plan")
        assert panel["composer"] == "Keep this draft", "the draft is untouched"
        proof["frames"]["plain-run"] = self.screenshot("3-plain-run-keeps-mode.png")
        proof["plain_accept_prompt"] = self.accept_prompt_shown(
            "Use /review-helper for the current task.", "3b-plain-accept-user-row.png")
        assert proof["plain_accept_prompt"]["visible"], "the accept prompt is on screen"
        step("ran-plain", suggestion=first, desktop_modes=panel["active_modes"],
             state=self.state_of(panel), daemon_pins=self.daemon_pins())

        # The next plain message must not unpin the mode or resend the skill.
        self.drive("send")
        self.until("draft turn", lambda panel: any("Keep this draft" in turn["prompt"] for turn in Provider.turns))
        time.sleep(1.5)
        pins = self.daemon_pins()
        assert pins == ["flow-mode"], pins
        bodies = [turn["review_bodies"] for turn in Provider.turns if turn["review_bodies"]]
        assert bodies and max(bodies) == 1, f"review-helper instructions per request: {bodies}"
        panel = self.panel()
        assert panel["active_modes"] == ["flow-mode"], panel["active_modes"]
        step("plain-message-after-accept", daemon_pins=pins, review_bodies_per_request=bodies,
             desktop_modes=panel["active_modes"])

        # Dismiss.
        self.submit("Build the parser")
        panel = self.until("build state", lambda panel: (self.state_of(panel) or {}).get("state") == "build")
        step("build-state", state=self.state_of(panel))
        second = self.suggestion("second suggestion", "test-helper")
        self.drive("click", {"selector": "skill-suggestion-dismiss"})
        assert self.panel()["skill_advice"]["suggestion"] is None, "dismiss hides at once"
        step("dismissed", suggestion=second)

        # A mode: Run appends it to the pinned set and both show.
        self.submit("Anything else?")
        third = self.suggestion("mode suggestion", "lint-mode")
        assert third["is_mode"], third
        proof["frames"]["mode-suggested"] = self.screenshot("4-build-state-and-mode-suggestion.png")
        self.drive("click", {"selector": "skill-suggestion-run"})
        panel = self.until("grown pin set", lambda panel: panel["active_modes"] == ["flow-mode", "lint-mode"])
        assert (self.state_of(panel) or {}).get("state") == "build", "the state survives"
        self.until("mode turn", lambda panel: any(turn["lint_bodies"] for turn in Provider.turns))
        time.sleep(1)
        pins = self.daemon_pins()
        assert pins == ["flow-mode", "lint-mode"], pins
        proof["frames"]["mode-run"] = self.screenshot("5-mode-run-both-pinned.png")
        proof["mode_accept_prompt"] = self.accept_prompt_shown(
            "Use the /lint-mode mode for the current task.", "5b-mode-accept-user-row.png")
        step("ran-mode", suggestion=third, desktop_modes=panel["active_modes"], daemon_pins=pins,
             state=self.state_of(panel))

        # Busy: Run while a turn runs is refused and the row comes back for a retry.
        self.submit("One more?")
        fourth = self.suggestion("fourth suggestion", "doc-helper")
        self.submit("Slow turn")
        time.sleep(1)
        self.drive("click", {"selector": "skill-suggestion-run"})
        panel = self.until("row back after refusal", lambda panel:
                           (panel["skill_advice"]["suggestion"] or {}).get("id") == fourth["id"], timeout=10)
        proof["frames"]["refused"] = self.screenshot("6-busy-refusal-row-back.png")
        step("refused", suggestion=fourth, status=panel["status"])

        # Mute once the turn is over: the judge still runs, nothing shows.
        time.sleep(5)  # the fake model holds "Slow turn" for 4 seconds
        self.suggestion("suggestion after the slow turn", "doc-helper")
        self.drive("click", {"selector": "skill-suggestion-mute"})
        assert self.panel()["skill_advice"]["suggestion"] is None, "mute hides at once"
        judged = len(Provider.judge_calls)
        self.submit("Last one?")
        self.until("turn after mute", lambda panel: any("Last one?" in turn["prompt"] for turn in Provider.turns))
        assert self.judged_after(judged), "the judge ran after the muted turn"
        panel = self.panel()
        assert panel["skill_advice"]["suggestion"] is None, "muted sessions get no suggestion"
        proof["frames"]["muted"] = self.screenshot("7-muted.png")
        step("muted", judge_verdicts_after_mute=[call["verdict"]["skill"] for call in Provider.judge_calls[judged:]],
             desktop_modes=panel["active_modes"], advice=panel["skill_advice"])
        return proof


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--desktop", type=Path, required=True)
    parser.add_argument("--jcode", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    args = parser.parse_args()
    VERIFY.require_safe_host()
    run = args.evidence.resolve()
    run.mkdir(mode=0o700, parents=True)
    server = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        with tempfile.TemporaryDirectory(prefix="jds-", dir="/tmp") as directory:
            scratch = Path(directory).resolve()
            token = secrets.token_hex(16)
            owner = scratch / ".owner"
            owner.write_text(token)
            owner.chmod(0o600)
            (scratch / "control").mkdir(mode=0o700)
            manifest = {"schema": VERIFY.SCHEMA, "evidence": str(run), "phase": "starting",
                        "scratch": str(scratch), "token": token, "fixture": "swarm-dm",
                        "binary": str(args.desktop.resolve()), "jcode_bin": str(args.jcode.resolve()),
                        "provider": f"http://127.0.0.1:{server.server_port}/v1"}
            fixture = Fixture(run, manifest)
            try:
                fixture.start()
                proof = fixture.exercise()
                proof.update(sources=VERIFY.source_identity(),
                             desktop_sha256=VERIFY.digest(args.desktop), jcode_sha256=VERIFY.digest(args.jcode))
                VERIFY.save(run / "skill-advice-proof.json", proof)
                print(json.dumps(proof, indent=2))
            except Exception:
                if fixture.target:
                    VERIFY.save(run / "failure-state.json", fixture.drive("state"))
                    fixture.screenshot("failure.png")
                raise
            finally:
                VERIFY.save(run / "provider.json", {"judge_calls": Provider.judge_calls, "turns": Provider.turns})
                logs = fixture.profile / "jcode/logs"
                if logs.is_dir():
                    shutil.copytree(logs, run / "daemon-logs", dirs_exist_ok=True)
                fixture.cleanup("skill advice acceptance finished")
    finally:
        server.shutdown()
        server.server_close()
        thread.join()


if __name__ == "__main__":
    main()
