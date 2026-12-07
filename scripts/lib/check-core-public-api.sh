#!/usr/bin/env bash
# Public-boundary guard (EVE-906): snapshot the published core API, reject
# compatibility owners/concrete backends, and ratchet documentation debt.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
cd "$PROJECT_ROOT"
source "$SCRIPT_DIR/core-feature-modules.sh"

SNAPSHOT="$PROJECT_ROOT/crates/core/public-api.txt"
TOOLCHAIN="${CORE_API_TOOLCHAIN:-nightly}"
MISSING_DOCS_BUDGET=1124
FAILED=0

fail() {
  echo "$1" >&2
  FAILED=1
}

# Decision SPI lives below core for credential-free vendor drivers.
# The two thin concern modules re-export only those neutral contracts.
# The runtime SPI lives in `everruns_contracts::runtime` so integrations skip
# core, but it is still core's own surface: whole-module re-exports keep it.
if core_kernel_source_files | xargs grep -n -E \
  '^pub use (everruns_provider|everruns_capability|everruns_contracts|crate::(compact|driver_registry|error|execution_phase|llm_retry|model|model_profiles|model_spec|provider|runtime_provider|tool_types|typed_id))' \
  | grep -v -F 'pub use everruns_contracts::tools::{ToolExecutionResult, ToolInternalError};' \
  | grep -v -E '^crates/core/src/(decisions|decision_driver)\.rs:[0-9]+:pub use everruns_contracts::(decisions|decision_driver)::\*;' \
  | grep -v -E '^crates/core/src/lib\.rs:[0-9]+:pub use everruns_contracts::runtime::[a-z_]+;$'; then
  fail "everruns-core publicly re-exports a provider/capability compatibility owner"
fi

if grep -R -n -E --include='*.rs' '\bResolvedModel\b' crates/core/src; then
  fail "everruns-core still contains the legacy credential-bearing ResolvedModel path"
fi

if grep -n -E \
  '^pub mod (atoms|in_memory|openai_protocol|openresponses_protocol|model_discovery|runtime_provider|driver_registry|typed_id|tool_types);' \
  crates/core/src/lib.rs; then
  fail "everruns-core exposes a forbidden implementation/compatibility module"
fi

if [ -e crates/core/src/atoms ]; then
  fail "everruns-core still contains atom execution implementation"
fi

if core_kernel_source_files | grep -v '^crates/core/src/engine/' | xargs grep -n -E \
  'pub (struct|trait) (ActAtom|InputAtom|ReasonAtom|Atom)\b'; then
  fail "everruns-core must expose contracts, not concrete atom executors"
fi

for engine_source in input.rs reason.rs act.rs act_hooks.rs tool_scheduler.rs; do
  if [ ! -f "crates/core/src/engine/execution/$engine_source" ]; then
    fail "core engine is missing execution kernel source: $engine_source"
  fi
done

# Vendor integrations now live under crates/, which the scan already covers.
if grep -R -n -E --include='*.rs' 'everruns_core::atoms|crate::atoms' \
  crates examples tests; then
  fail "Rust consumers must use core engine executors or concern-owned core contracts"
fi

if ! grep -q -F '#![cfg_attr(not(any(test, feature = "host")), forbid(unsafe_code))]' crates/core/src/lib.rs; then
  fail "everruns-core must forbid unsafe code in the published library"
fi
if ! grep -q -E '^#!\[deny\(rustdoc::broken_intra_doc_links\)\]' crates/core/src/lib.rs; then
  fail "everruns-core must deny broken rustdoc links"
fi

TARGET_DIRECTORY="$(cargo metadata --no-deps --format-version 1 | jq -r '.target_directory')"
API_JSON="$TARGET_DIRECTORY/doc/everruns_core.json"
API_CURRENT="$(mktemp "${TMPDIR:-/tmp}/everruns-core-api.XXXXXX")"
DOC_LOG="$(mktemp "${TMPDIR:-/tmp}/everruns-core-docs.XXXXXX")"
trap 'rm -f "$API_CURRENT" "$DOC_LOG"' EXIT

# The pinned nightly only provides rustdoc JSON, and it predates the workspace
# `rust-version`. Ignore the floor so moving the floor does not require bumping
# the pin in ci.yml too.
if ! cargo "+$TOOLCHAIN" rustdoc -p everruns-core --lib --ignore-rust-version -- \
  -Z unstable-options --output-format json >"$DOC_LOG" 2>&1; then
  cat "$DOC_LOG" >&2
  fail "everruns-core rustdoc JSON generation failed with $TOOLCHAIN"
else
  {
    echo '# Generated from rustdoc JSON by scripts/lib/check-core-public-api.sh.'
    echo '# path<TAB>kind; update intentionally with UPDATE_CORE_PUBLIC_API=1.'
    jq -r '.paths | to_entries[] | select(.value.path[0] == "everruns_core") | [(.value.path|join("::")), .value.kind] | @tsv' \
      "$API_JSON" | LC_ALL=C sort -u
  } >"$API_CURRENT"

  if [ "${UPDATE_CORE_PUBLIC_API:-0}" = "1" ]; then
    cp "$API_CURRENT" "$SNAPSHOT"
    echo "Updated $SNAPSHOT"
  elif ! diff -u "$SNAPSHOT" "$API_CURRENT"; then
    fail "everruns-core public API changed; audit it, then run UPDATE_CORE_PUBLIC_API=1 bash scripts/lib/check-core-public-api.sh"
  fi
fi

MISSING_DOCS_LOG="$(mktemp "${TMPDIR:-/tmp}/everruns-core-missing-docs.XXXXXX")"
trap 'rm -f "$API_CURRENT" "$DOC_LOG" "$MISSING_DOCS_LOG"' EXIT
if ! RUSTFLAGS='-W missing-docs' cargo check -p everruns-core --lib \
  --message-format=short > /dev/null 2>"$MISSING_DOCS_LOG"; then
  cat "$MISSING_DOCS_LOG" >&2
  fail "everruns-core missing-docs audit did not compile"
else
  MISSING_DOCS_COUNT=$(grep -c -E '^crates/core/.*missing documentation' "$MISSING_DOCS_LOG" || true)
  MISSING_DOCS_COUNT=${MISSING_DOCS_COUNT:-0}
  if [ "$MISSING_DOCS_COUNT" -gt "$MISSING_DOCS_BUDGET" ]; then
    fail "everruns-core missing-doc warnings increased: $MISSING_DOCS_COUNT > $MISSING_DOCS_BUDGET"
  fi
fi

if [ "$FAILED" -ne 0 ]; then
  echo "Core public API guard failed (EVE-906)." >&2
  exit 1
fi

echo "Core public API guard passed: rustdoc snapshot stable; compatibility paths absent; missing-doc debt ${MISSING_DOCS_COUNT}/${MISSING_DOCS_BUDGET}."
