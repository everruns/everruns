#!/usr/bin/env bash
# Product composition and remote feature authorization belong outside agentd.
# Run after every source change; literal checks include test and doc comments.
# Provider lease cleanup and the TypeSafe decision executor are plain agentd
# services since the agentd-hosted companion was folded in (2026-12-25).
set -euo pipefail
TASK_ROOT="${1:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}"
TASK_SOURCE="$TASK_ROOT/crates/agentd/src"
[[ -d "$TASK_SOURCE" && -f "$TASK_ROOT/crates/agentd/Cargo.toml" ]] || { echo 'agentd runtime boundary: missing source' >&2; exit 1; }
python3 "$TASK_ROOT/crates/agentd/tests/layout.py"
failed=0
if rg -n 'CONTROLLER_SERVERS|worker_get_connection_token|/settings/connections|/v1/platform/auth/token' "$TASK_SOURCE"; then
  echo 'agentd runtime boundary: hosted protocol leaked into generic sources' >&2; failed=1
fi
if rg -n 'everruns-internal-protocol|embedded-platform-docs|hosted-integration-catalog' "$TASK_ROOT/crates/agentd/Cargo.toml"; then
  echo 'agentd runtime boundary: hosted product dependency enabled' >&2; failed=1
fi
for module in platform_calls saved_scripts user_mcp edge edge_commands; do
  if find "$TASK_SOURCE" -name "$module.rs" -print -quit | grep -q .; then
    echo "agentd runtime boundary: native product module remains: $module" >&2; failed=1
  fi
done
[[ $failed == 0 ]] || exit 1
echo 'agentd runtime boundary passed'
