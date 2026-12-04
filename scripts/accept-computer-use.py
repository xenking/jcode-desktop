#!/usr/bin/env python3
"""Drive native computer-use tool turns on a private macOS Desktop and daemon."""

import argparse
import importlib.util
import json
from pathlib import Path
import secrets
import shutil
import subprocess
import tempfile
import time

SPEC = importlib.util.spec_from_file_location("computer_consent", Path(__file__).with_name("accept-computer-consent.py"))
CONSENT = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CONSENT)
VERIFY, ASK, COMPUTER = CONSENT.VERIFY, CONSENT.ASK, CONSENT.COMPUTER


class Run(CONSENT.Fixture):
    def start_background_runtime(self, env):
        super().start_background_runtime(env)
        if not self.manifest["baseline"]:
            self.peer = self.paired()
            self.check("no_desktop_paired_only", "check_permissions", "desktop_unavailable")
            env["JCODE_DESKTOP_CONTROL_COMPUTER_NATIVE"] = "1"
        self.desktop_env = env

    def call(self, name, arguments, *, show=None, timeout=12):
        call = f"computer_accept_{name}"
        self.provider.pending = (call, arguments)
        start = time.monotonic()
        self.monitor.send("send_message", session_id=self.sid, content=f"Run isolated computer-use check {name}.")
        if show:
            show(call)
        try:
            result = self.monitor.wait(lambda f: f.get("ev") == "tool_done" and f.get("call_id") == call,
                                       name, timeout=timeout)
        except TimeoutError:
            print(f"FAIL {name} {(time.monotonic() - start) * 1000:.0f} ms no tool result", flush=True)
            raise
        elapsed = (time.monotonic() - start) * 1000
        self.monitor.wait(lambda f: f.get("ev") == "turn_done" and f.get("session_id") == self.sid,
                          "tool turn ended")
        try:
            output, _ = json.JSONDecoder().raw_decode(result["output"])
        except ValueError:
            output = result["output"]
        return elapsed, output

    def check(self, name, action, expected, **arguments):
        elapsed, output = self.call(name, {"action": action, **arguments})
        actual = (output.get("reason") or "ok") if isinstance(output, dict) else "ok"
        passed = actual == expected and elapsed < 8_000
        print(f"{'PASS' if passed else 'FAIL'} {name} {elapsed:.0f} ms {actual}", flush=True)
        assert passed, (name, elapsed, actual, expected)
        return output

    def card(self, peer, call):
        remote = peer.wait(ASK.is_ask, f"paired Computer use card for {call}")
        assert remote["kind"] == "computer_use", remote
        assert remote["request_id"].startswith(f"ask-computer-use-{call}"), remote
        local = self.runtime_wait(lambda: self.drive("state")["panel"]["ask"], "native Desktop approval")
        assert local["request_id"] == remote["request_id"] and local["questions"] == remote["questions"], local
        print("PASS consent card visible on executor and paired viewer", flush=True)
        return remote

    def decide(self, name, arguments, choice, outcome):
        elapsed, result = self.call(name, arguments)
        assert elapsed < 8_000 and result.get("reason") == "consent_pending", (elapsed, result)
        card = self.card(self.peer, f"computer_accept_{name}")
        assert result["request_id"] == card["request_id"] and result["mac"] in result["message"], result
        assert result["mac"] == card["questions"][0]["approval"]["server"], card
        self.peer.request("ask_response", "ok", session_id=self.sid, request_id=result["request_id"],
                          response=ASK.answer(choice, card["revision"]))
        self.monitor.wait(ASK.closed(result["request_id"]), "approval closed on local client")
        self.runtime_wait(lambda: not self.drive("state")["panel"]["ask"], "native card closed")
        self.runtime_wait(lambda: f"call=computer_accept_{name} " in self.stage_log("consent_result", outcome),
                          "Desktop saved consent before retry")
        assert f"call=computer_accept_{name} " not in self.stage_log("executing"), "an action ran after returning pending"
        print(f"PASS {name} {elapsed:.0f} ms consent_pending, later {outcome}, no execution", flush=True)

    def stage_log(self, phase, outcome=None):
        lines = (line for log in (self.profile / "jcode/logs").glob("jcode-*.log")
                 for line in log.read_text(errors="replace").splitlines()
                 if f"COMPUTER_USE phase={phase} " in line)
        return "\n".join(line for line in lines if outcome is None or f"outcome={outcome}" in line)

    def duplicate_desktop(self):
        command = [self.manifest["binary"], "--no-hot-reload"]
        with (self.run / "duplicate-desktop.log").open("w") as log:
            with COMPUTER.child(command, env=self.desktop_env, cwd=self.profile / "home", stdout=log, stderr=log) as desktop:
                self.runtime_wait(lambda: any(
                    COMPUTER.desktop_request(endpoint, action="computer_target", session_id=self.sid).get("status") == "ok"
                    for endpoint in self.control.glob(f"{desktop.pid}-*.sock")
                ), "second local Desktop claiming the same session")
                output = self.check("two_local_desktops", "check_permissions", "desktop_unavailable")
                assert "duplicate local" in output["message"], output

    def cleanup(self, reason):
        phases = ("requested", "routed", "consent_asked", "consent_answered", "consent_result", "executing", "executed", "result")
        (self.run / "computer-stages.log").write_text("\n".join(self.stage_log(phase) for phase in phases) + "\n")
        super().cleanup(reason)


def baseline(run, peer):
    # Do not answer the unexpected card. No native action follows.
    def show(call):
        run.card(peer, call)

    elapsed, output = run.call("check_permissions", {"action": "check_permissions"}, show=show, timeout=190)
    assert 179_000 < elapsed < 190_000, (elapsed, output)
    assert output == {"reason": "desktop_timeout", "message": "Desktop computer use timed out"}, output
    print(f"FAIL check_permissions {elapsed:.0f} ms {output['reason']} (baseline reproduced)", flush=True)


def native_matrix(run, scope, fixture):
    status = run.check("check_permissions", "check_permissions", "ok")
    assert "Accessibility (input + AX control):" in status and "Screen Recording (screenshots/OCR):" in status, status
    guidance = run.check("setup", "setup", "ok")
    assert guidance == status, guidance
    assert "call=computer_accept_check_permissions " not in run.stage_log("consent_asked")
    ax = "Accessibility (input + AX control): granted" in status
    screen = "Screen Recording (screenshots/OCR): granted" in status
    print(f"STATUS Accessibility={ax} ScreenRecording={screen}", flush=True)
    if not ax:
        assert "System Settings > Privacy & Security > Accessibility" in guidance, guidance
    if not screen:
        assert "System Settings > Privacy & Security > Screen & System Audio Recording" in guidance, guidance

    # Never read from or write to the user's pasteboard. Prove refusal before grant.
    run.decide("get_clipboard", {"action": "get_clipboard"}, CONSENT.CHOICES[0], "consent_deferred")
    output = run.check("set_clipboard_dry_run", "set_clipboard", "ok", text="unused fixture value", dry_run=True)
    assert "no action taken" in output, output
    run.decide("approve_observe", {"action": "observe", "view": "ax", **scope}, CONSENT.CHOICES[2], "consent_saved")

    ax_reason = "ok" if ax else "accessibility_permission_required"
    snap = run.check("observe_ax", "observe", ax_reason, view="ax", **scope)
    if ax:
        assert snap["target"]["pid"] == int(scope["app"].split(":")[-1]), snap
        assert snap["target"]["window_id"] == scope["window_id"], snap
    else:
        assert "Accessibility" in snap["message"], snap
    image_reason = ax_reason if not ax or screen else "screen_recording_permission_required"
    image = run.check("observe_image", "observe", image_reason, view="image", **scope)
    if image_reason == "ok":
        assert image["frame"]["window_id"] == scope["window_id"], image
    finder = run.check("find_element", "find_element", ax_reason, query="First input", **scope)
    if ax:
        assert any("First input" in row and "first-original" in row for row in finder["tree"]), finder
    wait = run.check("wait", "wait", ax_reason, predicate="exists", query="First input", timeout_ms=1000,
                     snapshot_id=finder.get("snapshot_id", "unused"))
    assert wait["matched"] == ax, wait
    # An invalid snapshot exercises the native guard without sending input.
    for verb, fields in (("set_value", {"value": "unused"}),
                         ("type", {"text": "unused"}), ("menu_path", {"menu_path": ["File", "Unused"]})):
        expected = "stale_ref" if ax else ax_reason
        result = run.check(f"act_{verb}", "act", expected, verb=verb, snapshot_id="unused", element_ref="unused", **fields)
        assert result["delivery"] == "not_sent", result
    assert COMPUTER.state(fixture, "values") == ["first-original", "second-original"]
    if ax:
        button = run.check("find_press_target", "find_element", "ok", query="Fixture button", **scope)
        ref = next(row.split()[0] for row in button["tree"] if "AXButton" in row and "Fixture button" in row)
        result = run.check("act_press", "act", "ok", verb="press", snapshot_id=button["snapshot_id"], element_ref=ref)
        assert result["delivery"] == "sent", result
        assert COMPUTER.state(fixture, "values") == ["pressed-first", "second-original"]
    else:
        result = run.check("act_press", "act", ax_reason, verb="press", snapshot_id="unused", element_ref="unused")
        assert result["delivery"] == "not_sent", result
    assert "Windows (" in run.check("list_windows", "list_windows", "ok")
    assert "Running apps (" in run.check("list_apps", "list_apps", "ok")
    if not (ax and screen):
        print("LIMIT macOS denied the isolated binary permission; native effects requiring it were not attempted.", flush=True)


def candidate(run):
    fixture_source = CONSENT.JCODE.parent / "crates/jcode-computer/src/native/fixture.swift"
    fixture_bin = run.profile / "ax-fixture"
    if shutil.disk_usage("/System/Volumes/Data").free <= 20 * (1 << 30):
        raise RuntimeError("20 GiB disk floor reached before building the scratch window fixture")
    subprocess.run(["/usr/bin/swiftc", fixture_source, "-module-cache-path", run.profile / "cache", "-o", fixture_bin],
                   check=True, timeout=90, env=run.desktop_env)
    env = dict(run.desktop_env, JCODE_FIXTURE_BACKGROUND="1")
    with COMPUTER.child([fixture_bin], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as fixture:
        window, _ = map(int, COMPUTER.fixture_line(fixture).split("|"))
        scope = {"app": f"pid:{fixture.pid}", "window_id": window}
        native_matrix(run, scope, fixture)
    run.duplicate_desktop()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--desktop", type=Path, required=True)
    parser.add_argument("--jcode", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--baseline", action="store_true")
    args = parser.parse_args()
    VERIFY.require_safe_host()
    evidence = args.evidence.resolve()
    evidence.mkdir(mode=0o700, parents=True)
    with tempfile.TemporaryDirectory(prefix="jcu-", dir="/tmp") as directory:
        scratch = Path(directory).resolve()
        token = secrets.token_hex(16)
        marker = scratch / ".owner"
        marker.write_text(token)
        marker.chmod(0o600)
        (scratch / "control").mkdir(mode=0o700)
        run = Run(evidence, {"schema": VERIFY.SCHEMA, "evidence": str(evidence), "phase": "starting",
                             "scratch": str(scratch), "token": token, "fixture": "swarm-dm",
                             "binary": str(args.desktop.resolve()), "jcode_bin": str(args.jcode.resolve()),
                             "baseline": args.baseline, "sources": VERIFY.source_identity()})
        try:
            run.start()
            run.runtime_wait(lambda: run.drive("state")["panel"]["title"] == CONSENT.TITLE, "session panel")
            if args.baseline:
                baseline(run, run.paired())
            else:
                candidate(run)
        finally:
            run.cleanup("computer-use acceptance finished")


if __name__ == "__main__":
    main()
