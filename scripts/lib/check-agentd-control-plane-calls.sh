#!/usr/bin/env bash
# Shard control plane calls guard: a shard reaches its install only through
# the link module.
#
# Why: a data plane should run with no control plane at all. Its traffic with
# one is pushed desired state and reports on the feed; at call time a
# session's tools reach the control plane's injected MCP servers, named in the
# session's create (`injected::CONTROLLER_SERVERS`), with a session token. A
# new feature that builds its own request to the control plane adds a
# dependency nobody declared, which then fails on a standalone shard.
#
# What it checks: in `crates/agentd/src`, outside tests, the node-report
# paths a node calls on its install (`dp::FEED_PATH`, `dp::allowances_path`,
# or their `/install/v1/...` literals) appear only in the allowlisted files.
# Routes served (`.route(...)` lines: the install's intake for its own
# shards, `install/stream.rs`) are not calls and are not checked.
#
# Fix a violation by serving the call from an injected server or by pushing
# the value as desired state, not by adding to the allowlist.
#
# Usage: check-agentd-control-plane-calls.sh [AGENTD_SRC_DIR]
#
# Used by: scripts/lib/pre-push.sh, the repository guards CI job.
# Exits 0 on success, 1 on violation. Never silently skips.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
cd "$PROJECT_ROOT"

SRC="${1:-crates/agentd/src}"
if [ ! -d "$SRC" ]; then
  echo "Shard control plane calls guard: missing $SRC; the guard would check nothing." >&2
  exit 1
fi

# Platform credential exchange belongs only to crates/edge, even in comments
# or test helpers: the generic execution crate must not regain that coupling.
if grep -R -n -F '/v1/platform/auth/token' "$SRC" --include='*.rs'; then
  echo "Platform token exchange belongs to the platform edge (crates/edge), outside generic agentd." >&2
  exit 1
fi

ALLOWED=(
  "cluster/node_control.rs"   # the link: feed, allowances
)

PATTERN='/install/v1/(tenants/|feed")|dp::(FEED_PATH|allowances_path)'

FAILED=0
checked=0
while IFS= read -r -d '' file; do
  rel="${file#"$SRC"/}"
  case "$rel" in *_tests.rs | */tests.rs | tests/* | */tests/*) continue ;; esac
  checked=$((checked + 1))
  skip=0
  for allowed in "${ALLOWED[@]}"; do
    [ "$rel" = "$allowed" ] && skip=1
  done
  [ "$skip" -eq 1 ] && continue
  hits=$(awk '/^[[:space:]]*#\[cfg\(test\)\]/ { exit } { print FILENAME ":" FNR ": " $0 }' "$file" \
    | grep -E "$PATTERN" | grep -vE ':[0-9]+: *//' | grep -vE ':[0-9]+: *\.route\(' || true)
  if [ -n "$hits" ]; then
    echo "$hits" | sed 's/^/  /'
    FAILED=1
  fi
done < <(find "$SRC" -type f -name '*.rs' -print0)

if [ "$FAILED" -ne 0 ]; then
  echo "Shard control plane calls guard failed: a shard asks its control plane only"
  echo "through the link (cluster/node_control.rs), its injected servers, or pushed state."
  exit 1
fi

echo "Shard control plane calls guard passed: $checked files reach the control plane only through the link."
