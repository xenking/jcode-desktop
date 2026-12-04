#!/usr/bin/env python3
"""Exercise Computer use consent in a hidden Desktop with no native Mac access."""
import argparse
import importlib.util
import json
from pathlib import Path
import secrets
import tempfile
import threading
import urllib.request


HERE = Path(__file__).resolve().parent
JCODE = HERE.parent.parent / "jcode/scripts"


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


VERIFY = load("verify", HERE / "verify-jcode-desktop.py")
COMPUTER = load("computer", JCODE / "accept-macos-computer-use.py")
ASK = load("ask", JCODE / "accept_ask_multi_client.py")
TITLE = "Computer consent fixture"
CHOICES = ["Not now", "Deny", "Allow for this session"]


class Fixture(VERIFY.Instance):
    def start_background_runtime(self, env):
        self.legacy_socket = self.profile / "jcode/d.sock"
        self.api_socket = self.profile / "jcode/a.sock"
        self.provider = COMPUTER.ThreadingHTTPServer(("127.0.0.1", 0), COMPUTER.Provider)
        threading.Thread(target=self.provider.serve_forever, daemon=True).start()
        self.gateway_port = ASK.free_port()
        (self.profile / "jcode/config.toml").write_text(
            "[server]\nmobile_push = false\n[gateway]\nenabled = true\nharness_enabled = true\n"
            f'bind_addr = "127.0.0.1"\nport = {self.gateway_port}\n')
        env.update(JCODE_TEST_SESSION="1", JCODE_SOCKET=str(self.legacy_socket),
                   JCODE_API_SOCKET=str(self.api_socket))
        self.runtime_env = dict(env, JCODE_GATEWAY_ENABLED="1", JCODE_PROVIDER="openai-compatible",
                                JCODE_MODEL=COMPUTER.MODEL, OPENAI_COMPAT_API_KEY="fixture-only",
                                JCODE_OPENAI_COMPAT_DEFAULT_MODEL=COMPUTER.MODEL,
                                JCODE_OPENAI_COMPAT_API_BASE=f"http://127.0.0.1:{self.provider.server_port}/v1")
        self.runtime_cli = [self.manifest["jcode_bin"], "--no-update", "--no-selfdev",
                            "--tools", COMPUTER.TOOL]
        self.daemon = self.runtime_spawn("private-daemon", [*self.runtime_cli, "serve", "--socket", str(self.legacy_socket)])
        self.runtime_wait(self.legacy_socket.is_socket, "private daemon")
        self.runtime_spawn("private-bridge", [*self.runtime_cli, "api-bridge", "--api-socket", str(self.api_socket)])
        self.runtime_wait(self.api_socket.is_socket, "private API bridge")
        self.monitor = ASK.unix_client("monitor", self.api_socket)
        ASK.hello(self.monitor, "jcode-desktop-panel/acceptance")
        created = self.monitor.request("create_session", "attached", working_dir=str(self.profile / "home"))
        self.sid = created["session"]["session_id"]
        self.monitor.request("rename_session", session_id=self.sid, title=TITLE)
        env.update(JCODE_DESKTOP_CONTROL_RUNTIME_SOCKET=str(self.api_socket),
                   JCODE_DESKTOP_CONTROL_RUNTIME_SESSION=self.sid)

    def paired(self):
        output = self.runtime_spawn("pair", [*self.runtime_cli, "--socket", str(self.legacy_socket), "pair", "--harness"])
        assert output.wait(timeout=10) == 0
        log = (self.run / "pair.log").read_text()
        code = next(word.strip('`"\',.') for word in log.split()
                    if len(word.strip('`"\',.')) == 32 and all(c in "0123456789abcdef" for c in word.strip('`"\',.')))
        data = json.dumps({"code": code, "device_id": "fixture-laptop", "device_name": "Fixture laptop", "scope": "harness"}).encode()
        with urllib.request.urlopen(urllib.request.Request(f"http://127.0.0.1:{self.gateway_port}/pair", data=data,
                                                            headers={"Content-Type": "application/json"}), timeout=10) as reply:
            token = json.load(reply)["token"]
        peer = ASK.ws_client("paired laptop", self.gateway_port, token)
        ASK.hello(peer, "jcode-desktop-paired/acceptance")
        peer.request("attach_session", "attached", session_id=self.sid)
        return peer

    def turn(self, peer, tag, choice, expected, *, local=False, cancel=False):
        call = f"consent_{tag}"
        request = f"ask-computer-use-{call}"
        self.provider.pending = (call, {"action": "observe", "app": "pid:2147483647"})
        self.monitor.send("send_message", session_id=self.sid, content=f"Run isolated consent check {tag}.")
        if choice or cancel:
            remote = peer.wait(ASK.is_ask, f"paired Computer use card for {tag}", timeout=12)
            assert remote["kind"] == "computer_use" and remote["request_id"] == request, remote
            assert remote["revision"] == 0, remote
            question = remote["questions"][0]
            assert [option["label"] for option in question["options"]] == CHOICES, question
            assert question["approval"]["arguments"]["Session"] == TITLE, question
            assert question["approval"]["server"] and self.sid not in question["question"], question
            desktop = self.runtime_wait(lambda: self.drive("state")["panel"]["ask"], "native Desktop approval")
            assert desktop["request_id"] == request and desktop["questions"] == remote["questions"], desktop
            assert desktop["cursor_option"] == 0, desktop
            if cancel:
                self.monitor.request("cancel", session_id=self.sid)
                closure = peer.wait(ASK.closed(request), "closure on the paired client")
                assert closure["closure"]["outcome"] == "withdrawn", closure
            elif local:
                self.monitor.request("ask_response", "ok", session_id=self.sid, request_id=request,
                                     response=ASK.answer(choice, remote["revision"]))
                closure = peer.wait(ASK.closed(request), "closure on the paired client")
                assert closure["closure"]["outcome"] == "answered", closure
            else:
                peer.request("ask_response", "ok", session_id=self.sid, request_id=request,
                             response=ASK.answer(choice, remote["revision"]))
                closure = self.monitor.wait(ASK.closed(request), "closure on the local client")
                assert closure["closure"] == {"outcome": "answered", "by": "Jcode Desktop on a remote machine"}, closure
            self.runtime_wait(lambda: not self.drive("state")["panel"]["ask"], "Desktop card closed")
        if not cancel:
            result = self.monitor.wait(lambda f: f.get("ev") == "tool_done" and f.get("call_id") == call,
                                       "completed computer tool")
            output = json.loads(result["output"])
            if expected == "fixture_execution":
                assert output == {"fixture_execution": True}, output
            else:
                assert output.get("reason") == expected, output
        self.monitor.wait(lambda f: f.get("ev") == "turn_done" and f.get("session_id") == self.sid,
                          "the tool turn ended")
        if not (choice or cancel):
            assert not any(f.get("request_id") == request for f in self.monitor.seen), self.monitor.seen
        print(f"PASS {tag}", flush=True)

    def cleanup(self, reason):
        if getattr(self, "provider", None):
            self.provider.shutdown()
            self.provider.server_close()
        super().cleanup(reason)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--desktop", type=Path, required=True)
    parser.add_argument("--jcode", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--case", choices=("allow", "deny", "not-now", "remembered", "withdrawn"), required=True)
    args = parser.parse_args()
    VERIFY.require_safe_host()
    run = args.evidence.resolve()
    run.mkdir(mode=0o700, parents=True)
    with tempfile.TemporaryDirectory(prefix="jcu-", dir="/tmp") as directory:
        scratch = Path(directory).resolve()
        token = secrets.token_hex(16)
        owner = scratch / ".owner"
        owner.write_text(token)
        owner.chmod(0o600)
        (scratch / "control").mkdir(mode=0o700)
        manifest = {"schema": VERIFY.SCHEMA, "evidence": str(run), "phase": "starting",
                    "scratch": str(scratch), "token": token, "fixture": "swarm-dm",
                    "binary": str(args.desktop.resolve()), "jcode_bin": str(args.jcode.resolve()),
                    "sources": VERIFY.source_identity()}
        fixture = Fixture(run, manifest)
        try:
            fixture.start()
            fixture.runtime_wait(lambda: fixture.drive("state")["panel"]["title"] == TITLE,
                                 "renamed session in Desktop")
            peer = fixture.paired()
            if args.case in ("allow", "remembered"):
                fixture.turn(peer, "allow", CHOICES[2], "fixture_execution")
                if args.case == "remembered":
                    fixture.turn(peer, "remembered_allow", None, "fixture_execution")
            if args.case == "deny":
                fixture.turn(peer, "deny", CHOICES[1], "consent_denied", local=True)
                fixture.turn(peer, "remembered_deny", None, "consent_denied")
            if args.case == "not-now":
                fixture.turn(peer, "not_now", CHOICES[0], "consent_deferred")
                fixture.turn(peer, "asks_again", CHOICES[1], "consent_denied")
            if args.case == "withdrawn":
                fixture.turn(peer, "withdrawn", None, None, cancel=True)
                fixture.turn(peer, "asks_again", CHOICES[1], "consent_denied")
            denied = COMPUTER.desktop_request(fixture.endpoint, action="computer_use_with_consent",
                                               target=fixture.target, input={"action": "observe"})
            assert denied.get("code") == "desktop_unavailable", denied
            print("PASS direct non-daemon caller rejected", flush=True)
        finally:
            fixture.cleanup("computer consent acceptance finished")


if __name__ == "__main__":
    main()
