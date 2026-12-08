#!/usr/bin/env bash
# Model-check the shard protocols on agentd's real state machine
# (crates/agentd/tests/protocol_model.rs, Stateright).
#
# First the checks must pass on the code as it is. Then each patch in
# crates/agentd/tests/protocol_model_bugs/ takes out one rule of the
# protocol (a move bug the random simulation found) and the checks must
# fail with the invariant it breaks. A bug patch that stops failing means
# the checks no longer cover what they claim to; one that stops applying
# means the rule moved, and the patch needs redoing against the new code.
#
# The walk needs an optimized build (a debug build walks about 3,000 states
# a second, roughly an eighth of this), so the test target is left out of
# `cargo test` and runs here and in the `Protocol models` workflow.
#
# Usage: scripts/agentd/check-protocol-model.sh          (checks + bug patches)
#        scripts/agentd/check-protocol-model.sh --safe   (checks only)
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
BUGS="crates/agentd/tests/protocol_model_bugs"
PROFILE="${PROTOCOL_MODEL_PROFILE:-release-ci}"

run_checks() {
  cargo test --locked --profile "$PROFILE" -p everruns-agentd --test protocol_model \
    -- --test-threads=1 --nocapture
}

echo "== checks on the code as it is"
run_checks

if [[ "${1:-}" == "--safe" ]]; then
  exit 0
fi

# patch  invariant the checks must report. The walk runs on several threads,
# so which broken state it reports first varies between runs; each message
# starts with the invariant it breaks, and that prefix is what is matched.
expectations=(
  "late-freeze-retargets.patch|one owner"
  "late-thaw.patch|one owner"
  "revoke-on-driver-clock.patch|lost acknowledged write"
)

if ! git diff --quiet -- crates/agentd/src; then
  echo "crates/agentd/src has uncommitted changes; the bug patches would mix with them" >&2
  exit 1
fi

restore() { git checkout --quiet -- crates/agentd/src; }
trap restore EXIT

failed=0
for entry in "${expectations[@]}"; do
  patch="${entry%%|*}"
  expected="${entry#*|}"
  echo "== $patch must break \"$expected\""
  if ! git apply "$BUGS/$patch"; then
    echo "FAIL: $patch no longer applies; redo it against the current code" >&2
    failed=1
    continue
  fi
  log="$(mktemp)"
  if run_checks >"$log" 2>&1; then
    echo "FAIL: the checks pass with $patch applied" >&2
    failed=1
  elif grep -q "$expected" "$log"; then
    grep -A40 "panicked at" "$log" | grep -v '^ *[0-9]*: \|^ *at ' | head -40
    echo "ok: $patch reproduces \"$expected\""
  else
    echo "FAIL: $patch broke something other than \"$expected\":" >&2
    tail -60 "$log" >&2
    failed=1
  fi
  rm -f "$log"
  restore
done

exit "$failed"
