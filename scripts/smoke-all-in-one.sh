#!/usr/bin/env bash
# Run `everruns-server all-in-one` end to end with no Docker and no other
# services: first start (bundled PostgreSQL, generated secrets), sign in, a
# turn on the built-in data plane, a second process refused on the same data
# directory, then a restart that keeps the data and runs another turn. The
# chat pages run too, as a stand-in app: what is checked is the process, its
# hostname routing, its environment and its restricted database login.
#
# Usage: scripts/smoke-all-in-one.sh [path-to-everruns-server]
#   KEEP_DATA=1 leaves the data directory for inspection.
# Run as a non-root user: the bundled PostgreSQL refuses root.
# Needs node and psql.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="${1:-$ROOT/target/debug/everruns-server}"
DATA="$(mktemp -d)"
LOG="$DATA.log"
PORT="${SMOKE_PORT:-19300}"
BASE="http://127.0.0.1:$PORT"
PID=""

step() { printf '\n==> %s\n' "$*"; }
# shellcheck source=lib/smoke-turn.sh
. "$ROOT/scripts/lib/smoke-turn.sh"
fail() {
  echo "::error title=all-in-one smoke::$*" >&2
  tail -n 200 "$LOG" >&2 || true
  exit 1
}
stop() {
  if [ -n "$PID" ] && kill -0 "$PID" 2>/dev/null; then
    kill -TERM "$PID"
    for _ in $(seq 1 90); do kill -0 "$PID" 2>/dev/null || break; sleep 1; done
    kill -0 "$PID" 2>/dev/null && fail "all-in-one did not stop within 90 s of SIGTERM"
  fi
  PID=""
}
cleanup() {
  stop || true
  [ "${KEEP_DATA:-}" = "1" ] || rm -rf "$DATA" "$LOG"
}
trap cleanup EXIT

CHAT_DIR="$DATA/chat-app"
mkdir -p "$CHAT_DIR/apps/chat-ui"
cat >"$CHAT_DIR/apps/chat-ui/server.js" <<'JS'
const fs = require("node:fs");
fs.writeFileSync(`${__dirname}/env.json`, JSON.stringify(process.env), { mode: 0o600 });
require("node:http")
  .createServer((req, res) => res.end(`chat ${req.headers.host} ${req.url}`))
  .listen(process.env.PORT, process.env.HOSTNAME);
JS
chat_env() { node -p "require('$CHAT_DIR/apps/chat-ui/env.json')['$1'] ?? ''"; }

start() {
  AUTH_ADMIN_EMAIL=smoke@example.com \
    EVERRUNS_CHAT_DIR="$CHAT_DIR" \
    CHAT_DOMAIN=chat.example \
    CHAT_OIDC_ISSUER=https://id.example \
    CHAT_OIDC_CLIENT_ID=smoke \
    CHAT_OIDC_CLIENT_SECRET=smoke-secret \
    "$BIN" all-in-one --data "$DATA" --listen "127.0.0.1:$PORT" >>"$LOG" 2>&1 &
  PID=$!
  for _ in $(seq 1 300); do
    curl -fsS "$BASE/health" >/dev/null 2>&1 && return 0
    kill -0 "$PID" 2>/dev/null || fail "all-in-one exited during startup"
    sleep 1
  done
  fail "all-in-one did not answer /health within 300 s"
}

step "First start: bundled PostgreSQL, generated secrets"
start
[ "$(stat -c %a "$DATA/secrets.env" 2>/dev/null || stat -f %Lp "$DATA/secrets.env")" = 600 ] || fail "secrets.env is not mode 0600"
password="$(sed -n 's/^AUTH_ADMIN_PASSWORD=//p' "$DATA/secrets.env")"
[ -n "$password" ] || fail "no admin password in secrets.env"
# The sign-in is printed once the data plane is up, which can be a moment
# after the API first answers /health.
for _ in $(seq 1 30); do grep -q "Sign in as smoke@example.com" "$LOG" && break; sleep 1; done
grep -q "Sign in as smoke@example.com" "$LOG" || fail "the first start did not print the sign-in"
assert_password_not_logged() {
  # Do not print the log on failure: it might contain the generated credential.
  if grep -Fq -f <(printf '%s\n' "$password") "$LOG"; then
    echo "::error title=all-in-one smoke::generated admin password appeared in startup output" >&2
    exit 1
  fi
}
assert_password_not_logged

step "A turn runs on the built-in data plane"
token="$(smoke_token "$BASE" smoke@example.com "$password")"
session="$(smoke_turn "$BASE" "$token" all-in-one-smoke)"

check_chat() {
  local answer="" url
  for _ in $(seq 1 60); do
    answer="$(curl -sS -H 'Host: one.chat.example' "$BASE/health" || true)"
    [ "$answer" = "chat one.chat.example /health" ] && break
    sleep 1
  done
  [ "$answer" = "chat one.chat.example /health" ] || fail "a chat hostname did not reach the chat pages: $answer"
  curl -fsS "$BASE/health" | grep -q '"status"' || fail "the main hostname no longer reaches the API"
  [ "$(chat_env CHAT_API_URL)" = "$BASE/api" ] || fail "wrong CHAT_API_URL"
  for name in DATABASE_URL SECRETS_ENCRYPTION_KEY AUTH_ADMIN_PASSWORD EVERRUNS_DP_KEY; do
    [ -z "$(chat_env "$name")" ] || fail "the chat pages were given $name"
  done
  url="$(chat_env CHAT_DATABASE_URL)"
  psql "$url" -Atqc 'SELECT count(*) FROM hosted_chat_credentials' >/dev/null \
    || fail "the chat login cannot read its own table"
  if psql "$url" -Atqc 'SELECT count(*) FROM organizations' >/dev/null 2>&1; then
    fail "the chat login can read other tables"
  fi
}
step "Chat pages answer on their own hostnames, with only their own access"
check_chat
chat_key="$(chat_env CHAT_SESSION_KEY)"

step "A second process on the same data directory is refused"
if "$BIN" all-in-one --data "$DATA" --listen "127.0.0.1:$((PORT + 1))" >"$DATA.second.log" 2>&1; then
  fail "a second all-in-one started on the same data directory"
fi
grep -q "another Everruns is running" "$DATA.second.log" || fail "second start failed for another reason: $(cat "$DATA.second.log")"
rm -f "$DATA.second.log"

step "Restart keeps the data"
stop
start
api="$(smoke_management_api_url "$BASE")"
curl -fsS "$api/sessions/$session" -H "Authorization: Bearer $token" >/dev/null \
  || fail "the session from before the restart is gone"
smoke_turn "$BASE" "$token" all-in-one-smoke-2 >/dev/null
check_chat
[ "$(chat_env CHAT_SESSION_KEY)" = "$chat_key" ] || fail "a restart changed the chat session key"
grep -c "Sign in as" "$LOG" | grep -qx 1 || fail "a restart printed the sign-in again"
assert_password_not_logged

echo
echo "all-in-one smoke passed"
