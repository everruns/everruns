#!/usr/bin/env bash
# Exercise scripts/lib/check-log-error-field.py against a scratch repository:
# it must refuse each form that loses or smears an error, and stay quiet on the
# lines that only look like one.

set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
GUARD="$(pwd)/scripts/lib/check-log-error-field.py"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
git -C "$WORK" init -q
failures=0

# expect <pass|fail> <name> <path> <rust source> [text the output must contain]
expect() {
  local expected="$1" name="$2" path="$3" source="$4" needle="${5:-}" output status=0
  rm -rf "$WORK/crates"
  mkdir -p "$(dirname "$WORK/$path")"
  printf '%s\n' "$source" > "$WORK/$path"
  git -C "$WORK" add -A
  output="$(python3 "$GUARD" "$WORK" 2>&1)" || status=$?
  if { [ "$expected" = pass ] && [ "$status" -eq 0 ]; } \
    || { [ "$expected" = fail ] && [ "$status" -eq 1 ] && grep -qF -- "$needle" <<<"$output"; }; then
    echo "ok   $name"
  else
    echo "FAIL $name (exit $status):"
    sed 's/^/    /' <<<"$output"
    failures=$((failures + 1))
  fi
}

LIB=crates/demo/src/lib.rs

expect pass "the whole error in a field" $LIB 'warn!(error = %e.with_causes(), "Claim failed");'
expect fail "the outermost message only" $LIB 'warn!(error = %e, "Claim failed");' "lib.rs:1: \`e\` is logged without its causes"
expect fail "a shorthand field" $LIB 'warn!(%session, %error, "Claim failed");' "without its causes"
expect fail "a debug-formatted error" $LIB 'warn!(error = ?err, "Claim failed");' "without its causes"
expect fail "an error turned into text first" $LIB 'error!(error = %e.to_string(), "Claim failed");' "without its causes"
expect fail "an error on its own line" $LIB $'error!(\n    id,\n    error = %self.error,\n    "Claim failed"\n);' "without its causes"
expect fail "a positional argument" $LIB 'error!("Claim {} failed: {}", id, e);' "written into the message"
expect fail "an inline capture" $LIB 'error!("Command error: {inner}");' "written into the message"
expect fail "an inline capture with a format" $LIB 'error!("Command error: {e:#}");' "written into the message"
expect pass "a value that is not an error" $LIB 'info!("Processing table: {}", table.name);'
expect pass "a brace in a message" $LIB 'warn!(count, "expected {{e}} or a name");'
expect pass "a comment" $LIB '// warn!(error = %e, "Claim failed");'
expect pass "a test file" crates/demo/tests/claims.rs 'warn!(error = %e, "Claim failed");'

if [ "$failures" -ne 0 ]; then
  echo "$failures check(s) failed"
  exit 1
fi
echo "log error-field guard behaves"
