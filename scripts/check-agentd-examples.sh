#!/usr/bin/env bash
# Run the examples that use agentd directly (no control plane) against a real
# model, each on a fresh `serve --dev` install of its own:
#
#   examples/agentd-standalone   a controller app: customers as groups, spend
#                                limits, labels, the stream
#   examples/agentd-assistant    agentd embedded in your own Rust binary with a
#                                tool of its own
#   examples/agentd-client-tools tools your app runs: the turn waits for the
#                                app's tool results
#
# Needs OPENAI_API_KEY (the examples call gpt-6.2-sol and gpt-6-luna). CI runs
# it under `doppler run` on main only (.github/workflows/agentd-examples.yml).
#
# Usage: scripts/check-agentd-examples.sh [standalone|assistant|client-tools ...]
# AGENTD_BIN and ASSISTANT_BIN default to the debug builds in target/.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET="${CARGO_TARGET_DIR:-$ROOT/target}"
AGENTD_BIN="${AGENTD_BIN:-$TARGET/debug/agentd}"
ASSISTANT_BIN="${ASSISTANT_BIN:-$TARGET/debug/everruns-agentd-example-assistant}"
WORK="$(mktemp -d)"
PORT=17790
PIDS=()
failed=()

: "${OPENAI_API_KEY:?set OPENAI_API_KEY: the examples run against a real model}"

cleanup() {
  for pid in "${PIDS[@]:-}"; do [ -n "$pid" ] && kill "$pid" 2>/dev/null || true; done
  rm -rf "$WORK"
}
trap cleanup EXIT

# Start `$1 serve --dev [the rest]` on a fresh port and data folder; sets URL.
start() {
  local bin="$1"; shift
  PORT=$((PORT + 1))
  local data="$WORK/data-$PORT"
  mkdir -p "$data"
  "$bin" serve --dev --data "$data" --listen "127.0.0.1:$PORT" "$@" > "$WORK/agentd-$PORT.log" 2>&1 &
  PIDS+=($!)
  URL="http://127.0.0.1:$PORT"
  for _ in $(seq 1 60); do
    curl -fsS "$URL/health" >/dev/null 2>&1 && return 0
    sleep 1
  done
  echo "agentd did not start:" >&2
  tail -30 "$WORK/agentd-$PORT.log" >&2
  return 1
}

json() { python3 -c "import json,sys; print(json.load(sys.stdin)$1)"; }

standalone() {
  start "$AGENTD_BIN" --group-label customer
  local out
  out="$(AGENTD_URL="$URL" python3 "$ROOT/examples/agentd-standalone/controller.py")"
  echo "$out"
  # Both customers got a triaged, non-empty answer and a cost from the stream.
  grep -Eq '^\[acme\] \([a-z-]+\) ' <<<"$out" && grep -Eq '^\[globex\] \([a-z-]+\) ' <<<"$out" \
    && [ "$(grep -Ec '^  -> .{10,}' <<<"$out")" = 2 ] \
    && grep -Eq '^acme: \$0\.[0-9]*[1-9][0-9]* this run' <<<"$out"
}

assistant() {
  start "$ASSISTANT_BIN"
  local agent session reply
  agent="$(curl -fsS -X PUT "$URL/v1/agents/assistant" -H 'content-type: application/json' \
    -d @"$ROOT/examples/agentd-assistant/agents/assistant.json")"
  echo "agent assistant: revision $(json '["revision"]' <<<"$agent")"
  session="$(curl -fsS -X POST "$URL/v1/sessions" -H 'content-type: application/json' \
    -d '{"agent_id":"assistant"}' | json '["id"]')"
  curl -fsS -X POST "$URL/v1/sessions/$session/messages?wait=true" -H 'content-type: application/json' \
    -d '{"text":"What time is it in UTC right now? Answer as HH:MM."}' >/dev/null
  # The node's own clock tool ran, and the answer carries the time it gave.
  for _ in $(seq 1 60); do
    reply="$(curl -fsS "$URL/v1/sessions/$session/messages")"
    python3 -c 'import json,sys; m=json.load(sys.stdin)["data"]; sys.exit(0 if m and m[-1]["role"]!="user" and any(c.get("type")=="text" for c in m[-1]["content"]) else 1)' <<<"$reply" && break
    sleep 2
  done
  python3 - "$reply" <<'PY'
import datetime, json, re, sys
messages = json.loads(sys.argv[1])["data"]
calls = [c for m in messages for c in m["content"] if c.get("type") == "tool_call"]
text = " ".join(c["text"] for c in messages[-1]["content"] if c.get("type") == "text")
print(f"tool calls: {[c['name'] for c in calls]}\nanswer: {text}")
assert any(c["name"] == "utc_now" for c in calls), "the node's utc_now tool did not run"
now = datetime.datetime.now(datetime.timezone.utc)
times = {(now + datetime.timedelta(minutes=d)).strftime("%H:%M") for d in range(-5, 2)}
assert any(t in text for t in times), f"the answer does not carry the current UTC time ({sorted(times)})"
PY
}

client_tools() {
  start "$AGENTD_BIN"
  AGENTD_URL="$URL" python3 "$ROOT/examples/agentd-client-tools/app.py"
}

run() {
  echo "==> $1"
  if "$2"; then echo "ok: $1"; else echo "::error title=agentd examples::$1 failed"; failed+=("$1"); fi
}

selected=("$@")
[ ${#selected[@]} -gt 0 ] || selected=(standalone assistant client-tools)
for example in "${selected[@]}"; do
  case "$example" in
    standalone) run agentd-standalone standalone ;;
    assistant) run agentd-assistant assistant ;;
    client-tools) run agentd-client-tools client_tools ;;
    *) echo "unknown example: $example" >&2; exit 2 ;;
  esac
done
[ ${#failed[@]} = 0 ] || { echo "failed: ${failed[*]}" >&2; exit 1; }
echo "all agentd examples passed"
