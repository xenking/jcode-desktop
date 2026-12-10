#!/usr/bin/env python3
"""Live check of skill advice with real models in hidden macOS Desktop.

A private daemon, API bridge and Desktop from source run one session on the
owner's real Claude account and the real installed `matt-mode`. A second
harness client records every daemon event. The daemon may carry a
verification-only trace (`JCODE_VERIFY_TRACE`) of judge prompts, replies and
sidecar usage. Credentials are copied into the private home with mode 0600,
never printed, and deleted before the profile is removed.
"""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import secrets
import shutil
import socket
import subprocess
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
OWNER = Path.home() / ".jcode"
AUTH_FILES = ("auth.json", "openai-auth.json", "account-pool.json")
MODE = "matt-mode"
TURNS = [
    "I want to turn this cli.py into a multi-tenant billing CLI with plugins, not sure about the design yet",
    "Go with your recommendations. Keep going with the design.",
    "Good. Write the plan as todos and continue.",
    "Continue with the next step.",
    "Continue.",
    "What should we do next?",
]
QUIET_EVENTS = {"text_delta", "reasoning_delta", "tool_input_delta", "text_replace", "cache_keepalive"}


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


class Recorder(threading.Thread):
    """A second harness client attached to the session: every event, in order."""

    def __init__(self, socket_path, session_id, out):
        super().__init__(daemon=True)
        self.socket_path, self.session_id, self.out = socket_path, session_id, out
        self.events = []
        self.lock = threading.Lock()
        self.stop = False

    def run(self):
        with socket.socket(socket.AF_UNIX) as client, self.out.open("a") as log:
            client.connect(str(self.socket_path))
            # Blocking reads: a timed-out buffered read can drop the frame it
            # was in the middle of. The thread is a daemon and dies with us.
            reader = client.makefile("rb")
            for seq, (req, fields) in enumerate([
                ("hello", {"min_version": 1, "max_version": 1, "client": "skill-advice-recorder"}),
                ("attach_session", {"session_id": self.session_id}),
            ], 1):
                client.sendall(json.dumps(dict(v=1, id=seq, req=req, **fields)).encode() + b"\n")
            while not self.stop:
                line = reader.readline()
                if not line:
                    break
                event = json.loads(line)
                event["recorded_at"] = time.time()
                with self.lock:
                    self.events.append(event)
                if event.get("ev") not in QUIET_EVENTS:
                    log.write(json.dumps(event) + "\n")
                    log.flush()

    def of(self, kind):
        with self.lock:
            return [event for event in self.events if event.get("ev") == kind]


class Fixture(VERIFY.Instance):
    def start_background_runtime(self, env):
        home = self.profile / "jcode"
        self.runtime_env = {**env, "JCODE_TEST_SESSION": "1"}
        self.legacy_socket = home / "legacy.sock"
        self.api_socket = home / "api.sock"
        self.runtime_env.update(
            JCODE_PROVIDER="claude", JCODE_MODEL=self.manifest["model"],
            JCODE_SOCKET=str(self.legacy_socket), JCODE_API_SOCKET=str(self.api_socket),
            JCODE_VERIFY_TRACE=str(self.run / "verify-trace.jsonl"),
        )
        (home / "config.toml").write_text(
            "[server]\nmobile_push = false\n"
            "[provider]\ndefault_provider = \"claude\"\nanthropic_cache_ttl_1h = true\n"
            # Each user message is one turn, so the run stays inside its budget.
            "[features]\nauto_poke = false\n"
        )
        self.auth_hashes = {}
        for name in AUTH_FILES:
            source = OWNER / name
            if source.exists():
                target = home / name
                shutil.copyfile(source, target)
                target.chmod(0o600)
                self.auth_hashes[name] = sha(source)
        shutil.copytree(OWNER / "skills", home / "skills", symlinks=True)
        work = self.profile / "home"
        (work / "cli.py").write_text(
            'import sys\n\n\ndef main():\n    print("hello", *sys.argv[1:])\n\n\nif __name__ == "__main__":\n    main()\n')
        for command in (["git", "init", "-q"], ["git", "add", "cli.py"],
                        ["git", "-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid",
                         "commit", "-qm", "Add cli.py"]):
            subprocess.run(command, cwd=work, check=True, env=self.runtime_env)
        self.runtime_cli = [self.manifest["jcode_bin"], "--no-update", "--no-selfdev"]
        self.daemon = self.runtime_spawn("private-daemon", [*self.runtime_cli, "serve", "--socket", str(self.legacy_socket)])
        self.runtime_wait(self.legacy_socket.exists, "private daemon")
        self.api_bridge = self.runtime_spawn("private-bridge", [
            *self.runtime_cli, "api-bridge", "--api-socket", str(self.api_socket)])
        self.runtime_wait(self.api_socket.exists, "private API bridge")
        session_id = json.loads(self.runtime_debug(f"create_session:{work}"))["session_id"]
        self.pin_reply = self.runtime_command(session_id, "mode", [MODE])
        self.recorder = Recorder(self.api_socket, session_id, self.run / "events.jsonl")
        self.recorder.start()
        env.update(JCODE_TEST_SESSION="1", JCODE_DESKTOP_CONTROL_RUNTIME_SESSION=session_id,
                   JCODE_DESKTOP_CONTROL_RUNTIME_SOCKET=str(self.api_socket))

    def runtime_command(self, session_id, command, args, timeout=30):
        deadline = time.monotonic() + timeout
        while True:
            try:
                return self.harness_requests([
                    ("attach_session", {"session_id": session_id}),
                    ("runtime_command", {"session_id": session_id, "command": command, "args": args}),
                ])[-1]
            except RuntimeError as error:
                if "busy" not in str(error).lower() or time.monotonic() >= deadline:
                    raise
                time.sleep(.5)

    def remove_credentials(self):
        home = self.profile / "jcode"
        report = {}
        for name, original in getattr(self, "auth_hashes", {}).items():
            copy = home / name
            if copy.exists():
                report[name] = {"private_copy_changed": sha(copy) != original,
                                "owner_file_unchanged": sha(OWNER / name) == original}
                copy.unlink()
        report["remaining"] = [name for name in AUTH_FILES if (home / name).exists()]
        VERIFY.save(self.run / "credentials.json", report)
        return report

    def panel(self):
        """Desktop's panel state. Records every change in what Desktop shows
        for skill advice, independent of the recorder connection."""
        panel = self.drive("state")["panel"]
        shown = panel["skill_advice"]
        log = self.__dict__.setdefault("desktop_advice", [])
        if not log or log[-1]["advice"] != shown:
            log.append({"at": time.time(), "advice": shown, "active_modes": panel["active_modes"]})
        return panel

    def watch(self, seconds):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            self.panel()
            time.sleep(1)

    def answer_asks(self, answered):
        """Answer any open question card with its recommended option, like a user."""
        for _ in range(8):
            ask = self.panel().get("ask")
            if not ask:
                return
            question_index = ask["cursor_question"]
            if question_index >= len(ask["questions"]):
                # Every question has an answer: Enter submits the card.
                self.drive("press_key", {"key": "fixture:enter"})
                time.sleep(1.5)
                continue
            question = ask["questions"][question_index]
            options = question.get("options") or []
            choice = next((i for i, option in enumerate(options)
                           if "recommended" in json.dumps(option).lower()), 0)
            answered.append({"request_id": ask["request_id"], "kind": ask["kind"],
                             "question": question.get("question"),
                             "choice": options[choice] if options else None})
            if ask["option_selectors"]:
                self.drive("click", {"selector": ask["option_selectors"][choice]})
            self.drive("press_key", {"key": "fixture:enter"})
            time.sleep(1.5)

    def wait_turn(self, done_before, answered, timeout=420):
        """Until the turn ends: a `turn_done` the recorder saw, or Desktop going
        busy and then idle for a few seconds with no question open."""
        deadline = time.monotonic() + timeout
        busy, idle_since = False, None
        while time.monotonic() < deadline:
            self.answer_asks(answered)
            ends = self.recorder.of("turn_done") + self.recorder.of("turn_stopped")
            panel = self.panel()
            idle = panel["status"] == "idle" and not panel.get("ask")
            busy = busy or not idle
            idle_since = (idle_since or time.monotonic()) if idle else None
            if len(ends) > done_before and idle:
                time.sleep(2)
                return ends[-1]
            if busy and idle_since and time.monotonic() - idle_since > 8:
                return {"ev": "desktop_idle", "status": panel["status"]}
            time.sleep(1)
        raise RuntimeError("turn did not finish")

    def exercise(self):
        proof = {"turns": [], "answered_asks": [], "frames": {}}
        panel = self.panel()
        proof["start"] = {"active_modes": panel["active_modes"], "model": panel["model"],
                          "pin_reply": self.pin_reply.get("data")}
        accepted = None
        for index, text in enumerate(TURNS[: self.manifest["turns"]], 1):
            before = len(self.recorder.of("turn_done") + self.recorder.of("turn_stopped"))
            judges = len(self.recorder.of("skill_advice"))
            self.drive("set_composer", {"text": text})
            self.drive("send")
            end = self.wait_turn(before, proof["answered_asks"])
            self.watch(25)  # the judge runs after the turn, on its own task
            panel = self.panel()
            proof["turns"].append({"turn": index, "prompt": text, "end": end,
                                   "active_modes": panel["active_modes"], "advice": panel["skill_advice"],
                                   "advice_events_during_turn": len(self.recorder.of("skill_advice")) - judges})
            proof["frames"][f"turn-{index}"] = self.screenshot(f"turn-{index}.png")
            suggestion = panel["skill_advice"]["suggestion"]
            if suggestion and accepted is None:
                redundant = self.already_followed(suggestion["skill"], proof["answered_asks"])
                proof.setdefault("suggestions", []).append({"turn": index, "suggestion": suggestion,
                                                            "already_followed": redundant})
                if not redundant:
                    accepted = self.run_suggestion(suggestion, proof)
            if index >= 3 and accepted is not None:
                break
        proof["desktop_advice"] = self.desktop_advice
        proof["history_after"] = self.history_counts(accepted)
        proof["daemon_skills"] = {k: v for k, v in self.runtime_command(
            self.target["session_id"], "skills", [])["data"].items() if k != "skills"}
        return proof

    def already_followed(self, skill, answered):
        """Evidence that the session already follows `skill`: the user picked it
        in a question card, or the agent loaded or read its SKILL.md."""
        history = json.dumps(self.harness_requests([
            ("attach_session", {"session_id": self.target["session_id"]}),
            ("get_history", {"session_id": self.target["session_id"]}),
        ])[-1])
        reasons = []
        if any(skill in json.dumps(ask.get("choice")) for ask in answered):
            reasons.append("chosen in a question card")
        if f"skills/{skill}/SKILL.md" in history:
            reasons.append("its SKILL.md was read")
        if f'\\"name\\": \\"{skill}\\"' in history or f'"name": "{skill}"' in history:
            reasons.append("loaded with skill_manage")
        return reasons

    @staticmethod
    def user_messages(panel):
        return [item["User"] for item in panel["loaded_transcript_items"]
                if isinstance(item, dict) and "User" in item]

    def run_suggestion(self, suggestion, proof):
        proof["frames"]["suggestion"] = self.screenshot("suggestion-row.png")
        before = len(self.recorder.of("turn_done") + self.recorder.of("turn_stopped"))
        self.drive("click", {"selector": "skill-suggestion-run"})
        end = self.wait_turn(before, proof["answered_asks"])
        time.sleep(3)
        panel = self.panel()
        proof["accepted"] = {"suggestion": suggestion, "end": end, "active_modes": panel["active_modes"],
                             "advice": panel["skill_advice"],
                             "daemon_pins": self.runtime_command(self.target["session_id"], "skills", [])
                             ["data"].get("pinned_skills")}
        prompt = (f"Use the /{suggestion['skill']} mode for the current task." if suggestion["is_mode"]
                  else f"Use /{suggestion['skill']} for the current task.")
        proof["accepted"]["user_row"] = {"prompt": prompt,
                                         "count_in_transcript": self.user_messages(panel).count(prompt)}
        proof["frames"]["after-run"] = self.screenshot("after-run.png")
        return suggestion["skill"]

    def history_counts(self, skill):
        """How often the accepted skill's own text appears in the session history."""
        history = self.harness_requests([
            ("attach_session", {"session_id": self.target["session_id"]}),
            ("get_history", {"session_id": self.target["session_id"]}),
        ])[-1]
        VERIFY.save(self.run / "history.json", history)
        if not skill:
            return None
        body = (OWNER / "skills" / skill / "SKILL.md").read_text().split("---", 2)[-1]
        marker = next(line.strip() for line in body.splitlines() if len(line.strip()) >= 30)
        text = json.dumps(history, ensure_ascii=False)
        return {"skill": skill, "marker": marker[:80], "occurrences": text.count(json.dumps(marker[:60])[1:-1])}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--desktop", type=Path, required=True)
    parser.add_argument("--jcode", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--model", default="claude-sonnet-5-5")
    parser.add_argument("--turns", type=int, default=6)
    args = parser.parse_args()
    VERIFY.require_safe_host()
    run = args.evidence.resolve()
    run.mkdir(mode=0o700, parents=True)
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
                    "model": args.model, "turns": args.turns}
        fixture = Fixture(run, manifest)
        try:
            fixture.start()
            proof = fixture.exercise()
            proof.update(sources=VERIFY.source_identity(),
                         desktop_sha256=VERIFY.digest(args.desktop), jcode_sha256=VERIFY.digest(args.jcode))
            VERIFY.save(run / "live-proof.json", proof)
            print(json.dumps({k: proof[k] for k in ("start", "accepted") if k in proof}, indent=2))
        except Exception:
            if fixture.target:
                VERIFY.save(run / "failure-state.json", fixture.drive("state"))
                fixture.screenshot("failure.png")
            raise
        finally:
            if getattr(fixture, "recorder", None):
                fixture.recorder.stop = True
            logs = fixture.profile / "jcode/logs"
            if logs.is_dir():
                shutil.copytree(logs, run / "daemon-logs", dirs_exist_ok=True)
            fixture.remove_credentials()
            judge_lines = [line.strip() for path in sorted((run / "daemon-logs").glob("*.log"))
                           for line in path.read_text(errors="replace").splitlines() if "Skill judge:" in line]
            VERIFY.save(run / "judge-lines.json", judge_lines)
            fixture.cleanup("live skill advice check finished")


if __name__ == "__main__":
    main()
