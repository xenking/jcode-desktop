#!/usr/bin/env bash
# Prove that a paired machine with many open tabs still creates sessions and
# syncs tabs, against a real isolated jcode daemon and its loopback gateway.
#
#   scripts/check-paired-capacity.sh [jcode-binary] [tabs] [limit] [fits|full]
#
# Starts the daemon under a fresh JCODE_HOME with a private socket, pairs a
# Harness device over the gateway's /pair route, then runs the Desktop
# harness's live test, which uses the app's own paired transport and machine
# link. `limit` empty uses the daemon's default. Never touches ~/.jcode.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
bin="${1:-$here/../jcode/target/debug/jcode}"
tabs="${2:-17}"
limit="${3:-}"
expect="${4:-fits}"

home="$(mktemp -d /tmp/jpc.XXXXXX)"
port="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')"
{
  echo "[gateway]"
  echo "enabled = true"
  echo "bind_addr = \"127.0.0.1\""
  echo "port = $port"
  echo "harness_enabled = true"
  [ -n "$limit" ] && echo "max_harness_connections = $limit"
} >"$home/config.toml"
# A daemon on a private socket binds the gateway only when asked explicitly.
export JCODE_HOME="$home" JCODE_TEST_SESSION=1 JCODE_GATEWAY_ENABLED=1
socket="$home/d.sock"
"$bin" --version
"$bin" --no-update --socket "$socket" serve >"$home/serve.log" 2>&1 &
daemon=$!
trap 'kill $daemon 2>/dev/null; wait $daemon 2>/dev/null; rm -rf "$home"' EXIT
for _ in $(seq 1 100); do
  curl -sf "http://127.0.0.1:$port/health" >/dev/null && break
  sleep 0.2
done
curl -sf "http://127.0.0.1:$port/health"; echo
code="$("$bin" pair --harness 2>&1 | sed -n 's/.*pairing code: \([^ ]*\).*/\1/p')"
token="$(curl -sf -X POST "http://127.0.0.1:$port/pair" -H 'Content-Type: application/json' \
  -d "{\"code\":\"$code\",\"device_id\":\"laptop-e2e\",\"device_name\":\"Laptop e2e\",\"scope\":\"harness\"}" |
  python3 -c 'import json,sys; print(json.load(sys.stdin)["token"])')"
echo "paired a Harness device; gateway limit: ${limit:-default}; tabs: $tabs; expect: $expect"

cd "$here"
env -u JCODE_HOME -u JCODE_TEST_SESSION -u JCODE_GATEWAY_ENABLED \
  JCODE_PAIRED_E2E_ENDPOINT="http://127.0.0.1:$port" JCODE_PAIRED_E2E_TOKEN="$token" \
  JCODE_PAIRED_E2E_SOCKET="$socket" JCODE_PAIRED_E2E_TABS="$tabs" JCODE_PAIRED_E2E_EXPECT="$expect" \
  justrust test -p jcode-desktop-harness --lib a_paired_machine_with_many_tabs -- --ignored --nocapture
echo "gateway log:"
cat "$home"/logs/*.log 2>/dev/null | grep -oE "Gateway: (Laptop e2e (dis)?connected|refused .*)" |
  sed -E 's/refused [0-9.:]+: /refused: /' | sort | uniq -c | sort -rn | head -5 || true
