#!/usr/bin/env bash
# CLI E2E Test Script
# Tests the everruns CLI against a running server
#
# Prerequisites:
# - Server running via local dev scripts (`localhost:9301` by default) or raw binary defaults (`localhost:9000`)
# - CLI binary built: cargo build -p everruns-cli
# - EVERRUNS_API_KEY set (any value works with AUTH_MODE=none)
#
# Usage: ./scripts/cli-e2e-test.sh
# Set CLI_E2E_LLMSIM=1 only on a disposable server to provision an offline model.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"

cd "$PROJECT_ROOT"

# Configuration
detect_api_url() {
  if [ -n "${EVERRUNS_API_URL:-}" ]; then
    echo "$EVERRUNS_API_URL"
    return
  fi

  if [ -n "${API_PORT:-}" ]; then
    echo "http://localhost:${API_PORT}"
    return
  fi

  if [ -n "${PORT_PREFIX:-}" ]; then
    echo "http://localhost:${PORT_PREFIX}01"
    return
  fi

  for candidate in "http://localhost:9301" "http://localhost:9000"; do
    if curl -s "$candidate/health" > /dev/null 2>&1; then
      echo "$candidate"
      return
    fi
  done

  # Prefer script-managed local dev defaults when nothing is up yet.
  echo "http://localhost:9301"
}

API_URL="$(detect_api_url)"

# Resolve CLI binary: PATH > release build > debug build > build from source
if command -v everruns >/dev/null 2>&1; then
  CLI="$(command -v everruns)"
elif [ -f "./target/release/everruns" ]; then
  CLI="./target/release/everruns"
elif [ -f "./target/debug/everruns" ]; then
  CLI="./target/debug/everruns"
else
  CLI="./target/debug/everruns"
fi

# Colors for output
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
NC='\033[0m' # No Color

# Test counters
PASSED=0
FAILED=0

# Helper functions
log_test() {
  echo -e "${YELLOW}[TEST]${NC} $1"
}

log_pass() {
  echo -e "${GREEN}[PASS]${NC} $1"
  PASSED=$((PASSED + 1))
}

log_fail() {
  echo -e "${RED}[FAIL]${NC} $1"
  FAILED=$((FAILED + 1))
}

# Check CLI is built
if [ ! -f "$CLI" ] && ! command -v everruns >/dev/null 2>&1; then
  echo "CLI not found at $CLI. Building..."
  cargo build -p everruns-cli
  CLI="./target/debug/everruns"
fi

# Verify server is running
log_test "Checking server health..."
# `all-in-one` serves the API under /api and its health check at the root.
if ! curl -s "$API_URL/health" > /dev/null && ! curl -s "${API_URL%/api}/health" > /dev/null; then
  echo "Server not running at $API_URL"
  exit 1
fi
log_pass "Server is healthy"

echo ""
echo "========================================"
echo "  Everruns CLI E2E Tests"
echo "  API: $API_URL"
echo "========================================"
echo ""

# ========================================
# Test: Capabilities
# ========================================
log_test "capabilities list"
CAPS_OUTPUT=$("$CLI" --api-url "$API_URL" capabilities list --output json 2>&1) || {
  log_fail "capabilities list failed"
  echo "$CAPS_OUTPUT"
  exit 1
}
if echo "$CAPS_OUTPUT" | jq -e '.data | length >= 0' > /dev/null 2>&1; then
  log_pass "capabilities list returned valid JSON"
else
  log_fail "capabilities list did not return valid JSON array"
  echo "$CAPS_OUTPUT"
fi

# ========================================
# Test: Harness seed readiness
# ========================================

log_test "get seed harness"
HARNESSES_OUTPUT=""
HARNESS_NAME=""
for _ in {1..30}; do
  HARNESSES_OUTPUT=$(curl -s "$API_URL/v1/platform/harnesses" -H "Authorization: ${EVERRUNS_API_KEY:-test}") || {
    sleep 1
    continue
  }
  HARNESS_NAME=$(echo "$HARNESSES_OUTPUT" | jq -r '.data[0].name')
  if [ -n "$HARNESS_NAME" ] && [ "$HARNESS_NAME" != "null" ]; then
    break
  fi
  sleep 1
done
if [ -n "$HARNESS_NAME" ] && [ "$HARNESS_NAME" != "null" ]; then
  log_pass "found seed harness: $HARNESS_NAME"
else
  log_fail "no harness found (required for agent and session creation)"
  echo "$HARNESSES_OUTPUT"
  exit 1
fi

# ========================================
# Test: Agents CRUD
# ========================================

# Data plane v2 requires a model before it will admit the first message.
# Leave the provider configuration of manually selected servers alone.
model_args=()
if [ "${CLI_E2E_LLMSIM:-0}" = 1 ]; then
  source "$SCRIPT_DIR/lib/smoke-turn.sh"
  fail() { log_fail "$1" >&2; exit 1; }
  model="$(smoke_llmsim_model "$API_URL/v1/platform" "${EVERRUNS_API_KEY:-test}")"
  model_args=(--model "$model")
fi

# Create agent
log_test "agents create"
AGENT_OUTPUT=$("$CLI" --api-url "$API_URL" agents create \
  "${model_args[@]}" --name "cli-test-agent" \
  --system-prompt "You are a test agent for CLI e2e testing." \
  --description "Test agent created by CLI e2e tests" \
  --output json 2>&1) || {
  log_fail "agents create failed"
  echo "$AGENT_OUTPUT"
  exit 1
}

AGENT_ID=$(echo "$AGENT_OUTPUT" | jq -r '.id')
if [ -n "$AGENT_ID" ] && [ "$AGENT_ID" != "null" ]; then
  log_pass "agents create returned id: $AGENT_ID"
else
  log_fail "agents create did not return valid id"
  echo "$AGENT_OUTPUT"
  exit 1
fi

# List agents
log_test "agents list"
LIST_OUTPUT=$("$CLI" --api-url "$API_URL" agents list --output json 2>&1) || {
  log_fail "agents list failed"
  echo "$LIST_OUTPUT"
}
AGENT_COUNT=$(echo "$LIST_OUTPUT" | jq -e '.data | length' 2>/dev/null)
if [ -n "$AGENT_COUNT" ] && [ "$AGENT_COUNT" -ge 1 ]; then
  log_pass "agents list returned $AGENT_COUNT agent(s)"
else
  log_fail "agents list did not return valid data"
  echo "$LIST_OUTPUT"
fi

# Get agent (uses prefixed ID directly)
log_test "agents get"
GET_OUTPUT=$("$CLI" --api-url "$API_URL" agents get "$AGENT_ID" --output json 2>&1) || {
  log_fail "agents get failed"
  echo "$GET_OUTPUT"
}
AGENT_NAME=$(echo "$GET_OUTPUT" | jq -r '.name')
if [ "$AGENT_NAME" = "cli-test-agent" ]; then
  log_pass "agents get returned correct agent"
else
  log_fail "agents get did not return correct agent name"
  echo "$GET_OUTPUT"
fi

# ========================================
# Test: Sessions CRUD
# ========================================

# Create session (uses a harness name and a prefixed agent ID)
log_test "sessions create"
SESSION_OUTPUT=$("$CLI" --api-url "$API_URL" sessions create \
  --harness "$HARNESS_NAME" \
  --agent "$AGENT_ID" \
  --title "CLI E2E Test Session" \
  --output json 2>&1) || {
  log_fail "sessions create failed"
  echo "$SESSION_OUTPUT"
  exit 1
}

SESSION_ID=$(echo "$SESSION_OUTPUT" | jq -r '.id')
if [ -n "$SESSION_ID" ] && [ "$SESSION_ID" != "null" ]; then
  log_pass "sessions create returned id: $SESSION_ID"
else
  log_fail "sessions create did not return valid id"
  echo "$SESSION_OUTPUT"
  exit 1
fi

# List sessions
log_test "sessions list"
LIST_SESSIONS_OUTPUT=$("$CLI" --api-url "$API_URL" sessions list --output json 2>&1) || {
  log_fail "sessions list failed"
  echo "$LIST_SESSIONS_OUTPUT"
}
SESSION_COUNT=$(echo "$LIST_SESSIONS_OUTPUT" | jq -e '.data | length' 2>/dev/null)
if [ -n "$SESSION_COUNT" ] && [ "$SESSION_COUNT" -ge 1 ]; then
  log_pass "sessions list returned $SESSION_COUNT session(s)"
else
  log_fail "sessions list did not return valid data"
  echo "$LIST_SESSIONS_OUTPUT"
fi

# Get session (uses prefixed session ID directly)
log_test "sessions get"
GET_SESSION_OUTPUT=$("$CLI" --api-url "$API_URL" sessions get "$SESSION_ID" --output json 2>&1) || {
  log_fail "sessions get failed"
  echo "$GET_SESSION_OUTPUT"
}
SESSION_TITLE=$(echo "$GET_SESSION_OUTPUT" | jq -r '.title')
if [ "$SESSION_TITLE" = "CLI E2E Test Session" ]; then
  log_pass "sessions get returned correct session"
else
  log_fail "sessions get did not return correct session title"
  echo "$GET_SESSION_OUTPUT"
fi

# ========================================
# Test: Chat
# ========================================
# --no-stream returns after admission. Check the recorded input directly.
log_test "chat --no-stream"
CHAT_OUTPUT=$("$CLI" --api-url "$API_URL" chat "Hello from the CLI e2e" --session "$SESSION_ID" --no-stream 2>&1) || {
  log_fail "chat --no-stream failed"
  echo "$CHAT_OUTPUT"
}
EVENTS_OUTPUT=$("$CLI" --api-url "$API_URL" sessions events list --session-id "$SESSION_ID" --output json 2>&1)
if echo "$EVENTS_OUTPUT" | jq -e '[.data[] | select(.type == "input.message")] | length >= 1' > /dev/null 2>&1; then
  log_pass "chat --no-stream recorded the message"
else
  log_fail "chat --no-stream did not record an input.message event"
  echo "$EVENTS_OUTPUT"
fi

# ========================================
# Test: Delete agent (cleanup)
# ========================================
log_test "agents delete"
DELETE_OUTPUT=$("$CLI" --api-url "$API_URL" agents delete "$AGENT_ID" --output json 2>&1) || {
  log_fail "agents delete failed"
  echo "$DELETE_OUTPUT"
}
log_pass "agents delete completed"

# Verify agent is archived or inaccessible after delete
log_test "agents get (verify archived)"
if VERIFY_DELETE_OUTPUT=$("$CLI" --api-url "$API_URL" agents get "$AGENT_ID" --output json 2>&1); then
  AGENT_STATUS=$(echo "$VERIFY_DELETE_OUTPUT" | jq -r '.status // empty')
  if [ "$AGENT_STATUS" = "archived" ]; then
    log_pass "agents get returned archived status after delete"
  else
    log_fail "agents get returned unexpected post-delete response"
    echo "$VERIFY_DELETE_OUTPUT"
  fi
else
  log_pass "agents get correctly fails for deleted agent"
fi

# ========================================
# Summary
# ========================================
echo ""
echo "========================================"
echo "  Test Summary"
echo "========================================"
echo -e "  ${GREEN}Passed:${NC} $PASSED"
echo -e "  ${RED}Failed:${NC} $FAILED"
echo "========================================"

if [ "$FAILED" -gt 0 ]; then
  exit 1
fi

echo ""
echo "All CLI E2E tests passed!"
