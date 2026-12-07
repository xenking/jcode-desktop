#!/usr/bin/env python3
"""Observe descendant MCP approval before and after root Stop with a fake provider.

No approval is answered and no real account, user daemon, or user session is used.
"""
import argparse
import importlib.util
from datetime import datetime, timezone
import hashlib
import json
import pathlib
import tempfile
import threading
import time


def module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    result = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(result)
    return result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("binary")
    parser.add_argument("--jcode-checkout", required=True, type=pathlib.Path)
    parser.add_argument("--evidence", required=True, type=pathlib.Path)
    parser.add_argument("--approval-type", choices=("mcp", "hook"), default="mcp")
    args = parser.parse_args()
    scripts = args.jcode_checkout / "scripts"
    typed = module("typed_fixture", scripts / "accept-mcp-typed.py")
    swarm = module("swarm_fixture", scripts / "accept-mcp-swarm.py")
    lock = threading.Lock()
    provider_calls = []
    started = threading.Event()
    release = threading.Event()
    original = swarm.role_provider
    if args.approval_type == "hook":
        swarm.WORKER_SCRIPT = 'return await tools.bash({command: "touch fixture-side-effect", intent: "fixture guarded write", justification: "Requested isolated test of stopped worker approvals."});'

    def provider(handler):
        # Buffer the fixture request so the standard role provider can consume it.
        import io
        body = handler.rfile.read(int(handler.headers["content-length"]))
        request = json.loads(body)
        messages = request.get("messages", [])
        worker = any(m.get("role") == "user" and "WORKER-TASK" in json.dumps(m.get("content")) for m in messages)
        with lock:
            provider_calls.append({"worker": worker, "at": time.time()})
        if worker and mode == "after_stop":
            started.set()
            if not release.wait(20):
                raise RuntimeError("worker provider release timed out")
        handler.rfile = io.BytesIO(body)
        original(handler)

    typed.Provider.do_POST = provider
    args.evidence.mkdir(parents=True, exist_ok=False)
    results = {}
    for mode in ("pending_before_stop", "after_stop"):
        started.clear()
        release.clear()
        provider_calls.clear()
        with tempfile.TemporaryDirectory(prefix="jc-a26-", dir="/tmp") as temp:
            root = pathlib.Path(temp).resolve()
            servers = typed.approval_servers(root, "case") if args.approval_type == "mcp" else {}
            run = typed.Run(args.binary, root, "case", servers, "")
            hook_attempt = run.root / "hook-attempt.log"
            if args.approval_type == "hook":
                hook = run.root / "hook.py"
                hook.write_text('''#!/usr/bin/env python3
import json, pathlib, sys
p = json.load(sys.stdin)
with pathlib.Path(__file__).with_name("hook-inputs.jsonl").open("a") as f:
    print(json.dumps(p), file=f)
if p.get("command") == "touch fixture-side-effect":
    pathlib.Path(__file__).with_name("hook-attempt.log").write_text("asked")
    print(json.dumps({"hookSpecificOutput": {"permissionDecision": "ask", "permissionDecisionReason": "fixture guard"}}))
''')
                hook.chmod(0o700)
                (run.root / "jcode" / "config.toml").write_text(f"[hooks]\npre_tool = [{json.dumps(str(hook))}]\n")
            run.env["JCODE_MCP_APPROVAL_ATTACH_WAIT_SECS"] = "1"
            client = None
            events = []
            try:
                run.spawn("serve", "--socket", run.sock)
                typed.wait_for(lambda: pathlib.Path(run.sock).exists(), "private daemon socket", 10)
                client = typed.Client(run.sock)
                client.send(type="subscribe", id=1, working_dir=str(run.root / "work"),
                            client_name="jcode-desktop-panel/test", continue_on_disconnect=True)
                session = client.until(lambda e: e.get("type") == "session", "session")["session_id"]
                client.until(lambda e: e.get("type") == "done" and e.get("id") == 1, "subscribe")
                client.socket.settimeout(10)
                client.send(type="message", id=2, content="delegate the gated writes")
                if mode == "pending_before_stop":
                    card = client.until(lambda e: e.get("type") == "ask_user_request", "worker approval")
                    assert card.get("kind") == ("worker_mcp_approval" if args.approval_type == "mcp" else "hook_approval"), card
                    initial_id = card["request_id"]
                else:
                    assert started.wait(20), "worker did not reach fake provider"
                    initial_id = None
                print(f"{mode}: card/provider reached; sending stop", flush=True)
                client.send(type="cancel", id=77)
                marker = run.root / "jcode" / "stopped-sessions" / (hashlib.sha256(session.encode()).hexdigest() + ".json")
                typed.wait_for(marker.exists, "persistent Stop marker", 10)
                stop_at = datetime.now(timezone.utc).isoformat()
                stop_index = len(client.seen)
                print(f"{mode}: stop marker persisted", flush=True)
                with lock:
                    calls_at_stop = len(provider_calls)
                    root_calls_at_stop = sum(not c["worker"] for c in provider_calls)
                release.set()
                if mode == "after_stop":
                    if args.approval_type == "mcp":
                        def refused():
                            logs = (run.root / "jcode" / "logs").glob("*.log")
                            return any("MCP_APPROVAL outcome=refused_no_client" in p.read_text() for p in logs)
                        typed.wait_for(refused, "worker approval refusal after Stop", 10)
                    else:
                        typed.wait_for(hook_attempt.exists, "worker hook attempt after Stop", 10)
                # A protocol roundtrip bounds the interval and permits pending events.
                time.sleep(2)
                print(f"{mode}: waiting for status barrier", flush=True)
                client.send(type="runtime_command", id=78, command="cache", args=["status"])
                client.until(lambda e: e.get("id") == 78 and e.get("type") in ("runtime_command_result", "error"), "status response")
                post_stop = client.seen[stop_index:]
                cards = [e for e in post_stop if e.get("type") == "ask_user_request"]
                events = client.seen.copy()
                client.close()
                client = typed.Client(run.sock)
                client.send(type="subscribe", id=79, target_session_id=session, working_dir=str(run.root / "work"), client_name="jcode-desktop-panel/test", continue_on_disconnect=True)
                client.until(lambda e: e.get("type") == "done" and e.get("id") == 79, "reattach")
                replay = [e for e in client.seen if e.get("type") == "ask_user_request"]
                assert any(e.get("type") in ("session", "history") and e.get("session_id") == session for e in client.seen), "reattached wrong session"
                events.extend(client.seen)
                saw_worker_tool = any(e.get("type") == "swarm_status" and any(
                    m.get("task_label") == "gated-writer" and "codemode" in (m.get("output_tail") or "")
                    for m in e.get("members", [])) for e in post_stop)
                if mode == "after_stop":
                    assert saw_worker_tool, "worker never reached the guarded tool after Stop"
                client.close()
                client = None
                daemon = run.procs[-1]
                daemon.terminate()
                daemon.wait(timeout=10)
                run.spawn("serve", "--socket", run.sock)
                typed.wait_for(lambda: pathlib.Path(run.sock).exists(), "restarted socket", 10)
                # Wait until the new daemon accepts connections, not merely for the old socket path.
                for _ in range(100):
                    try:
                        client = typed.Client(run.sock)
                        break
                    except (ConnectionRefusedError, FileNotFoundError):
                        time.sleep(0.05)
                assert client is not None, "restarted daemon did not accept"
                client.send(type="subscribe", id=80, target_session_id=session, working_dir=str(run.root / "work"), client_name="jcode-desktop-panel/test", continue_on_disconnect=True)
                client.until(lambda e: e.get("type") == "done" and e.get("id") == 80, "reattach after restart")
                assert any(e.get("type") in ("session", "history") and e.get("session_id") == session for e in client.seen), "restart attached wrong session"
                restart_cards = [e for e in client.seen if e.get("type") == "ask_user_request"]
                events.extend(client.seen)
                with lock:
                    calls_final = len(provider_calls)
                    root_calls_final = sum(not c["worker"] for c in provider_calls)
                results[mode] = {"stop_marker_observed_utc": stop_at, "initial_card": initial_id, "post_stop_cards": [c.get("request_id") for c in cards],
                                 "reattach_cards": [c.get("request_id") for c in replay],
                                 "restart_cards": [c.get("request_id") for c in restart_cards],
                                 "worker_tool_after_stop": saw_worker_tool,
                                 "provider_calls_at_stop": calls_at_stop, "provider_calls_final": calls_final,
                                 "root_provider_calls_at_stop": root_calls_at_stop, "root_provider_calls_final": root_calls_final,
                                 "hook_attempted": hook_attempt.exists(),
                                 "bash_side_effect": (run.root / "work" / "fixture-side-effect").exists(),
                                 "writes": run.write_lines(), "session": session}
                logs = (run.root / "jcode" / "logs").glob("*.log")
                approvals = [line for p in logs for line in p.read_text().splitlines() if "MCP_APPROVAL outcome=" in line]
                (args.evidence / (mode + ".approval-log.txt")).write_text("\n".join(approvals) + "\n")
                (args.evidence / (mode + ".events.json")).write_text(json.dumps(events, indent=2))
                (args.evidence / (mode + ".json")).write_text(json.dumps(results[mode], indent=2))
                assert not cards, (mode, "new card delivered after Stop", cards)
                assert not replay, (mode, "card replayed after Stop", replay)
                assert not restart_cards, (mode, "card replayed after restart", restart_cards)
                assert not run.write_lines(), "unapproved write reached MCP fixture"
                assert not (run.root / "work" / "fixture-side-effect").exists(), "unapproved bash ran"
                assert root_calls_final == root_calls_at_stop, "additional root model request after Stop"
            finally:
                release.set()
                if client is not None:
                    (args.evidence / (mode + ".partial-events.json")).write_text(json.dumps(client.seen, indent=2))
                    client.close()
                hook_inputs = run.root / "hook-inputs.jsonl"
                if hook_inputs.exists():
                    (args.evidence / (mode + ".hook-inputs.jsonl")).write_text(hook_inputs.read_text())
                logs = (run.root / "jcode" / "logs").glob("*.log")
                (args.evidence / (mode + ".debug.log")).write_text("\n".join(p.read_text() for p in logs))
                run.stop()
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
