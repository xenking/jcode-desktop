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
    def native(self, action):
        if self.manifest["phase"] != "starting":
            return super().native(action)
        for attempt in range(3):
            try:
                return super().native(action)
            except RuntimeError as error:
                if attempt == 2 or "UI response timed out" not in str(error):
                    raise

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

    def check(self, name, action, expected, *, show=None, **arguments):
        elapsed, output = self.call(name, {"action": action, **arguments}, show=show)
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

    def decide(self, name, action, choice, outcome, *, local=False):
        request = f"ask-computer-use-computer_accept_{name}"

        def answer(call):
            card = self.card(self.peer, call)
            assert card["request_id"] == request and card["questions"][0]["approval"]["server"], card
            respondent = self.monitor if local else self.peer
            respondent.request("ask_response", "ok", session_id=self.sid, request_id=request,
                               response=ASK.answer(choice, card["revision"]))

        result = self.check(name, action, outcome, show=answer)
        observer = self.peer if local else self.monitor
        closure = observer.wait(ASK.closed(request), "approval closed on the other client")
        assert closure["closure"]["outcome"] == "answered", closure
        self.runtime_wait(lambda: not self.drive("state")["panel"]["ask"], "native card closed")
        executed = f"call=computer_accept_{name} " in self.stage_log("executed")
        assert executed == (outcome == "ok"), (name, executed, outcome)
        return result

    def decide_deferred(self, name, action, choice, outcome):
        elapsed, result = self.call(name, {"action": action})
        assert elapsed < 8_000 and result.get("reason") == "consent_pending", (elapsed, result)
        card = self.card(self.peer, f"computer_accept_{name}")
        assert result["request_id"] == card["request_id"] and result["mac"] in result["message"], result
        self.peer.request("ask_response", "ok", session_id=self.sid, request_id=result["request_id"],
                          response=ASK.answer(choice, card["revision"]))
        self.monitor.wait(ASK.closed(result["request_id"]), "approval closed on local client")
        self.runtime_wait(lambda: not self.drive("state")["panel"]["ask"], "native card closed")
        self.runtime_wait(lambda: any(
            f"call=computer_accept_{name} " in line and f"outcome={outcome}" in line
            for line in self.stage_log("consent_result").splitlines()
        ), "Desktop saved consent before explicit retry")
        assert f"call=computer_accept_{name} " not in self.stage_log("executing")
        print(f"PASS {name} {elapsed:.0f} ms consent_pending, later {outcome}, no execution", flush=True)

    def expire(self):
        def show(call):
            self.card(self.peer, call)

        elapsed, result = self.call("consent_timeout", {"action": "list_apps"}, show=show, timeout=70)
        passed = result.get("reason") == "consent_timeout" and 59_000 <= elapsed < 70_000
        print(f"{'PASS' if passed else 'FAIL'} consent_timeout {elapsed:.0f} ms {result.get('reason')}", flush=True)
        assert passed and "no action was taken" in result["message"], result
        request = "ask-computer-use-computer_accept_consent_timeout"
        for client in (self.monitor, self.peer):
            closure = client.wait(ASK.closed(request), "expired approval withdrawn")
            assert closure["closure"]["outcome"] == "withdrawn", closure
        self.runtime_wait(lambda: not self.drive("state")["panel"]["ask"], "expired native card closed")
        assert "call=computer_accept_consent_timeout " not in self.stage_log("executing")

    def cancel(self):
        call = "computer_accept_consent_cancel"
        self.provider.pending = (call, {"action": "list_apps"})
        start = time.monotonic()
        self.monitor.send("send_message", session_id=self.sid, content="Cancel the isolated computer-use check.")
        card = self.card(self.peer, call)
        self.monitor.request("cancel", session_id=self.sid)
        for client in (self.monitor, self.peer):
            closure = client.wait(ASK.closed(card["request_id"]), "cancelled approval withdrawn")
            assert closure["closure"]["outcome"] == "withdrawn", closure
        self.monitor.wait(lambda f: f.get("ev") == "turn_done" and f.get("session_id") == self.sid,
                          "cancelled tool turn ended")
        self.runtime_wait(lambda: not self.drive("state")["panel"]["ask"], "cancelled native card closed")
        assert f"call={call} " not in self.stage_log("executing")
        print(f"PASS consent_cancel {(time.monotonic() - start) * 1000:.0f} ms withdrawn", flush=True)

    def stage_log(self, phase=""):
        prefix = f"COMPUTER_USE phase={phase} " if phase else "COMPUTER_USE phase="
        return "\n".join(line for log in sorted((self.profile / "jcode/logs").glob("jcode-*.log"))
                         for line in log.read_text(errors="replace").splitlines() if prefix in line)

    def duplicate_desktop(self):
        command = [self.manifest["binary"], "--no-hot-reload", f"--session={self.sid}"]
        env = dict(self.desktop_env, XDG_RUNTIME_DIR=str(self.profile / "runtime-duplicate"))
        Path(env["XDG_RUNTIME_DIR"]).mkdir(mode=0o700)
        with (self.run / "duplicate-desktop.log").open("w") as log:
            with COMPUTER.child(command, env=env, cwd=self.profile / "home", stdout=log, stderr=log) as desktop:
                self.runtime_wait(lambda: any(
                    COMPUTER.desktop_request(endpoint, action="computer_target", session_id=self.sid).get("status") == "ok"
                    for endpoint in self.control.glob(f"{desktop.pid}-*.sock")
                ), "second local Desktop claiming the same session")
                output = self.check("two_local_desktops", "check_permissions", "desktop_unavailable")
                assert "duplicate local" in output["message"], output

    def cleanup(self, reason):
        (self.run / "computer-stages.log").write_text(self.stage_log() + "\n")
        super().cleanup(reason)


def baseline(run, peer):
    # Do not answer the unexpected card. No native action follows.
    def show(call):
        run.card(peer, call)

    elapsed, output = run.call("check_permissions", {"action": "check_permissions"}, show=show, timeout=190)
    assert 179_000 < elapsed < 190_000, (elapsed, output)
    assert output == {"reason": "desktop_timeout", "message": "Desktop computer use timed out"}, output
    print(f"FAIL check_permissions {elapsed:.0f} ms {output['reason']} (baseline reproduced)", flush=True)


def permissions_and_consent(run):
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
    if run.manifest["deferred"]:
        run.decide_deferred("get_clipboard", "get_clipboard", CONSENT.CHOICES[0], "consent_deferred")
        run.decide_deferred("list_apps_requires_retry", "list_apps", CONSENT.CHOICES[2], "consent_saved")
        apps = run.check("list_apps_retry", "list_apps", "ok")
    else:
        run.expire()
        run.cancel()
        run.decide("get_clipboard", "get_clipboard", CONSENT.CHOICES[0], "consent_deferred", local=True)
        apps = run.decide("list_apps_first_protected", "list_apps", CONSENT.CHOICES[2], "ok")
    assert "Running apps (" in apps, apps
    output = run.check("set_clipboard_dry_run", "set_clipboard", "ok", text="unused fixture value", dry_run=True)
    assert "no action taken" in output, output
    return ax, screen


def native_matrix(run, scope, fixture, ax, screen):
    ax_reason = "ok" if ax else "accessibility_permission_required"
    if ax:
        run.check("observe_missing_window", "observe", "window_not_found", view="ax",
                  app=scope["app"], window_id=2**32 - 1)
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
    assert COMPUTER.state(fixture) == ["first-original"]
    if ax:
        button = run.check("find_press_target", "find_element", "ok", query="Fixture button", **scope)
        matches = [row.split()[0] for row in button["tree"] if " Button Fixture button" in row]
        assert len(matches) == 1, button
        ref = matches[0]
        result = run.check("act_press", "act", "ok", verb="press", snapshot_id=button["snapshot_id"], element_ref=ref)
        assert result["delivery"] == "sent", result
        assert COMPUTER.state(fixture) == ["pressed-first"]
    else:
        result = run.check("act_press", "act", ax_reason, verb="press", snapshot_id="unused", element_ref="unused")
        assert result["delivery"] == "not_sent", result
    if not (ax and screen):
        print("LIMIT macOS denied the isolated binary permission; native effects requiring it were not attempted.", flush=True)


def candidate(run):
    progress = {"defer_consent" if run.manifest["deferred"] else "report_progress": True}
    denied = COMPUTER.desktop_request(run.endpoint, action="computer_use_with_consent", target=run.target,
                                      input={"action": "check_permissions"}, **progress)
    assert denied.get("code") == "desktop_unavailable", denied
    print("PASS direct non-daemon caller rejected", flush=True)
    ax, screen = permissions_and_consent(run)
    # An invalid snapshot exercises the native guard without sending input.
    for verb, fields in (("set_value", {"value": "unused"}),
                         ("type", {"text": "unused"}), ("menu_path", {"menu_path": ["File", "Unused"]})):
        expected = "stale_ref" if ax else "accessibility_permission_required"
        result = run.check(f"act_{verb}", "act", expected, verb=verb, snapshot_id="unused", element_ref="unused", **fields)
        assert result["delivery"] == "not_sent", result
    assert "Windows (" in run.check("list_windows", "list_windows", "ok")
    run.duplicate_desktop()
    if not screen and not run.manifest["deferred"]:
        pid = int(Path(run.endpoint).name.split("-", 1)[0])
        reason = "screen_recording_permission_required" if ax else "accessibility_permission_required"
        denied = run.check("observe_image_permission", "observe", reason,
                           view="image", app=f"pid:{pid}", window_id=2**32 - 1)
        assert "System Settings > Privacy & Security" in denied["message"] and "frame" not in denied, denied
    fixture_source = Path(__file__).with_name("fixtures") / "computer-use.m"
    fixture_bin = run.profile / "ax-fixture"
    if shutil.disk_usage("/System/Volumes/Data").free <= 25 * (1 << 30):
        raise RuntimeError("25 GiB disk floor reached before building the scratch window fixture")
    subprocess.run(["/usr/bin/clang", "-fobjc-arc", "-framework", "AppKit", "-framework", "CoreGraphics",
                    fixture_source, "-o", fixture_bin],
                   check=True, timeout=90, env=run.desktop_env)
    aqua = subprocess.run([fixture_bin, "--check-aqua"], timeout=10, env=run.desktop_env)
    if aqua.returncode == COMPUTER.BLOCKED:
        print("LIMIT observe_ax, observe_image, find_element, wait, act_press: macOS GUI is locked or unavailable.", flush=True)
        return COMPUTER.BLOCKED
    aqua.check_returncode()
    with COMPUTER.child([fixture_bin], env=run.desktop_env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as fixture:
        window = int(COMPUTER.fixture_line(fixture))
        assert window > 0, window
        scope = {"app": f"pid:{fixture.pid}", "window_id": window}
        native_matrix(run, scope, fixture, ax, screen)
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--desktop", type=Path, required=True)
    parser.add_argument("--jcode", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    variants = parser.add_mutually_exclusive_group()
    variants.add_argument("--baseline", action="store_true", help="reproduce the old unanswered permission check")
    variants.add_argument("--deferred", action="store_true", help="verify the intermediate approval-then-retry pair")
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
                             "baseline": args.baseline, "deferred": args.deferred, "sources": VERIFY.source_identity()})
        try:
            run.start()
            run.runtime_wait(lambda: run.drive("state")["panel"]["title"] == CONSENT.TITLE, "session panel")
            if args.baseline:
                baseline(run, run.paired())
                return 0
            else:
                return candidate(run)
        finally:
            run.cleanup("computer-use acceptance finished")


if __name__ == "__main__":
    raise SystemExit(main())
