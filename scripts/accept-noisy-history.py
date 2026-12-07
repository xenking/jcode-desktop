#!/usr/bin/env python3
"""Verify clean-chat recovery and scrolling across a noisy persisted history.

Uses only generated data, a private daemon and bridge, and a hidden native Desktop.
Arguments are the same as context_usage_acceptance.py.
"""
from datetime import datetime, timedelta, timezone
import os
import re
import subprocess

from context_usage_acceptance import ContextUsage, VERIFY, main

SESSION = "session_owl_1795279000000_history_recovery"


def seed(directory, working_dir):
    start = datetime.now(timezone.utc) - timedelta(hours=1)
    messages = []
    for index in range(320):
        role = "user" if index % 2 == 0 else "assistant"
        messages.append({
            "id": f"message-{index}", "role": role,
            "timestamp": (start + timedelta(seconds=index)).isoformat(),
            "content": [{"type": "text", "text": f"Synthetic {role} turn {index}: " + "visible conversation " * 10}],
        })
    noise_start = start + timedelta(minutes=30)
    replay = [{"timestamp": (noise_start + timedelta(milliseconds=index)).isoformat(),
               "event": "display_message", "role": "error", "content": "Synthetic repeated runtime error"}
              for index in range(int(os.environ.get("JCODE_SYNTHETIC_NOISE", "512")))]
    replay.append({"timestamp": (noise_start + timedelta(seconds=1)).isoformat(),
                   "event": "compaction", "method": "shake", "trigger": "shake_cache_expiry",
                   "pre_tokens": 60_000, "post_tokens": 46_000, "duration_ms": 100})
    directory.mkdir(exist_ok=True)
    VERIFY.save(directory / f"{SESSION}.json", {
        "id": SESSION, "title": "Synthetic history recovery", "created_at": start.isoformat(),
        "updated_at": datetime.now(timezone.utc).isoformat(), "working_dir": str(working_dir),
        "messages": messages, "replay_events": replay,
    })


class HistoryRecovery(ContextUsage):
    def start_desktop(self, env, modes, suffix=""):
        self.desktop_env = env.copy()
        self.desktop_modes = modes
        return super().start_desktop(env, modes, suffix)

    def start_background_runtime(self, env):
        self.runtime_env = {**env, "JCODE_TEST_SESSION": "1", "JCODE_MEMORY_ENABLED": "false",
                            "JCODE_MEMORY_SIDECAR_ENABLED": "false"}
        self.legacy_socket = self.profile / "jcode/legacy.sock"
        self.api_socket = self.profile / "jcode/api.sock"
        self.runtime_env.update(JCODE_SOCKET=str(self.legacy_socket), JCODE_API_SOCKET=str(self.api_socket))
        seed(self.profile / "jcode/sessions", self.profile / "home")
        with (self.profile / "desktop.toml").open("a") as config:
            config.write("\n[display]\nclean_chat_default = true\n")
        self.runtime_cli = [self.manifest["jcode_bin"], "--no-update", "--no-selfdev"]
        self.start_background_daemon()
        env.update(JCODE_TEST_SESSION="1", JCODE_DESKTOP_CONTROL_RUNTIME_SOCKET=str(self.api_socket),
                   JCODE_DESKTOP_CONTROL_RUNTIME_SESSION=SESSION)

    def exercise(self):
        assert self.target["session_id"] == SESSION

        def panel():
            return self.drive("state")["panel"]

        def conversation():
            state = panel()
            rows = state["loaded_transcript_items"]
            users = [item["User"] for item in rows if "User" in item]
            assistants = [item["Assistant"] for item in rows if "Assistant" in item]
            return state if len(set(map(str, users))) >= 2 and len(set(map(str, assistants))) >= 2 else None

        def verify_scroll(label):
            def visible_turns(frame):
                text = subprocess.check_output(["tesseract", frame["path"], "stdout", "--psm", "11"],
                                               text=True, stderr=subprocess.DEVNULL)
                return {(role, int(index)) for role, index in
                        re.findall(r"Synthetic (user|assistant) turn (\d+)", text) if int(index) != 0}

            before = visible_turns(self.screenshot(f"{label}-before.png"))
            assert all(sum(role == expected for role, _ in before) >= 2 for expected in ("user", "assistant")), \
                "fewer than two distinct painted user or assistant turns"
            for attempt in range(8):
                self.drive("click", {"selector": "history:scroll-up"})
                after = visible_turns(self.screenshot(f"{label}-after-{attempt}.png"))
                if all(sum(role == expected for role, _ in after) >= 2 for expected in ("user", "assistant")) and before != after:
                    return {"before": sorted(before), "after": sorted(after)}
            raise AssertionError("wheel did not change the painted viewport")

        initial = self.runtime_wait(conversation, "multiple distinct user and assistant rows")
        initial_count = len(initial["loaded_transcript_items"])
        original_scroll = verify_scroll("original")
        for attempt in range(40):
            if len(panel()["loaded_transcript_items"]) > initial_count:
                break
            self.drive("click", {"selector": "history:scroll-up"})
            self.screenshot(f"page-progress-{attempt}.png")
        self.runtime_wait(lambda: len(panel()["loaded_transcript_items"]) > initial_count,
                          "older page loaded through the history bridge")
        self.runtime_stop(self.process)
        self.start_desktop(self.desktop_env, self.desktop_modes, suffix="-reopened")
        self.runtime_wait(conversation, "conversation after reopening Desktop")
        reopened_scroll = verify_scroll("reopened")
        VERIFY.save(self.run / "history-recovery-proof.json", {
            "passed": True, "session": SESSION,
            "original_scroll": original_scroll, "reopened_scroll": reopened_scroll,
        })


if __name__ == "__main__":
    main(HistoryRecovery)
