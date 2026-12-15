#!/usr/bin/env bash
# Pre-push checks: changed-surface local validation to catch CI failures early.
# Runs formatting, linting, lockfile, migration, test/example enumeration, knowledge,
# architecture isolation guards, and attribution checks.
# Usage: just pre-push (or: bash scripts/lib/pre-push.sh)

source "$(dirname "${BASH_SOURCE[0]}")/common.sh"
source "$(dirname "${BASH_SOURCE[0]}")/pre-push-context.sh"

FAILED=0
fail() { echo "   ❌ $1"; FAILED=1; }
pass() { echo "   ✅ $1"; }
skip() { echo "   ⏭️  skipped ($1)"; }

PRE_PUSH_FULL="${EVERRUNS_PRE_PUSH_FULL:-0}"
if [ "$PRE_PUSH_FULL" = "1" ]; then
  PRE_PUSH_CHANGED_FILES=""
  PRE_PUSH_SCOPE="full (requested)"
elif PRE_PUSH_CHANGED_FILES="$(pre_push_collect_changed_files)"; then
  PRE_PUSH_SCOPE="changed files"
else
  PRE_PUSH_FULL=1
  PRE_PUSH_CHANGED_FILES=""
  PRE_PUSH_SCOPE="full (no Git comparison base)"
fi
export PRE_PUSH_CHANGED_FILES

RUST_CHANGED=0
CARGO_GRAPH_CHANGED=0
UI_CHANGED=0
CORE_API_CHANGED=0
if [ "$PRE_PUSH_FULL" = "1" ] || pre_push_rust_changed; then RUST_CHANGED=1; fi
if [ "$PRE_PUSH_FULL" = "1" ] || pre_push_cargo_graph_changed; then CARGO_GRAPH_CHANGED=1; fi
if [ "$PRE_PUSH_FULL" = "1" ] || pre_push_ui_changed; then UI_CHANGED=1; fi
if [ "$PRE_PUSH_FULL" = "1" ] || pre_push_core_api_changed; then CORE_API_CHANGED=1; fi

if [ "$RUST_CHANGED" = "1" ] || [ "$CORE_API_CHANGED" = "1" ]; then
  configure_pre_push_build_cache
fi

echo "🔒 Running pre-push checks..."
echo "   Scope: $PRE_PUSH_SCOPE"
if [ -n "${CARGO_TARGET_DIR:-}" ]; then
  echo "   Rust cache: $CARGO_TARGET_DIR"
fi
echo ""

# 1. Rust formatting
echo "1/33 Rust formatting"
if [ "$RUST_CHANGED" != "1" ]; then
  skip "no Rust changes"
elif FMT_OUTPUT="$(cargo fmt --check 2>&1)"; then
  pass "cargo fmt"
else
  [ -n "$FMT_OUTPUT" ] && printf '%s\n' "$FMT_OUTPUT" | sed 's/^/   /'
  fail "cargo fmt — run: cargo fmt"
fi

# 2. Clippy
echo "2/33 Rust linting"
CLIPPY_ARGS=(--workspace)
if [ "$RUST_CHANGED" = "1" ] && [ "$PRE_PUSH_FULL" != "1" ] && [ "$CARGO_GRAPH_CHANGED" != "1" ]; then
  if CLIPPY_PACKAGES="$(printf '%s\n' "$PRE_PUSH_CHANGED_FILES" | python3 "$PROJECT_ROOT/scripts/lib/pre-push-rust.py")"; then
    CLIPPY_ARGS=()
    while IFS= read -r package; do
      [ -n "$package" ] && CLIPPY_ARGS+=(-p "$package")
    done <<< "$CLIPPY_PACKAGES"
    # A failed or empty selection must never skip the lint gate.
    if [ "${#CLIPPY_ARGS[@]}" -eq 0 ]; then
      CLIPPY_ARGS=(--workspace)
    else
      echo "   Clippy scope: $((${#CLIPPY_ARGS[@]} / 2)) affected packages"
    fi
  else
    echo "   Package selection unavailable; linting the full workspace"
  fi
fi
if [ "$RUST_CHANGED" != "1" ]; then
  skip "no Rust changes"
elif CLIPPY_OUTPUT="$(cargo clippy "${CLIPPY_ARGS[@]}" --all-targets --all-features -- -D warnings 2>&1)"; then
  pass "clippy"
else
  [ -n "$CLIPPY_OUTPUT" ] && printf '%s\n' "$CLIPPY_OUTPUT" | sed 's/^/   /'
  fail "clippy — run: cargo clippy --fix --allow-dirty"
fi

# 3. Cargo.lock freshness
echo "3/33 Cargo.lock freshness"
if [ "$CARGO_GRAPH_CHANGED" != "1" ]; then
  skip "Cargo dependency graph unchanged"
elif LOCK_OUTPUT="$(cargo fetch --locked 2>&1)"; then
  pass "Cargo.lock up to date"
else
  [ -n "$LOCK_OUTPUT" ] && printf '%s\n' "$LOCK_OUTPUT" | sed 's/^/   /'
  fail "Cargo.lock outdated — run: cargo fetch"
fi

# Both UI checks resolve their tool from apps/ui/node_modules, so an installed
# tree that lags the lockfile makes them answer with the wrong tool's rules —
# green locally while CI, which installs from the lockfile, disagrees. Decide
# once whether the toolchain can be trusted, and report the drift instead of a
# formatting or lint verdict derived from it.
UI_DEPS_STALE=0
UI_DEPS_DRIFT=""
if [ "$UI_CHANGED" = "1" ] && [ -d "$PROJECT_ROOT/apps/ui/node_modules" ]; then
  if ! UI_DEPS_DRIFT="$(bash "$PROJECT_ROOT/scripts/lib/check-node-deps-lockfile.sh" apps/ui 2>&1)"; then
    UI_DEPS_STALE=1
  fi
fi

# 4. UI formatting (skip if node_modules missing)
echo "4/33 UI formatting"
if [ "$UI_CHANGED" != "1" ]; then
  skip "no UI changes"
elif [ ! -d "$PROJECT_ROOT/apps/ui/node_modules" ]; then
  echo "   ⏭️  skipped (no node_modules)"
elif [ "$UI_DEPS_STALE" = "1" ]; then
  printf '%s\n' "$UI_DEPS_DRIFT" | sed 's/^/   /'
  fail "UI format — stale node_modules; run: cd apps/ui && pnpm install"
else
  if UI_FMT_OUTPUT="$(cd "$PROJECT_ROOT/apps/ui" && pnpm run format:check 2>&1)"; then
    pass "UI format"
  else
    [ -n "$UI_FMT_OUTPUT" ] && printf '%s\n' "$UI_FMT_OUTPUT" | sed 's/^/   /'
    fail "UI format — run: cd apps/ui && pnpm run format"
  fi
fi

# 5. UI linting (skip if node_modules missing)
echo "5/33 UI linting"
if [ "$UI_CHANGED" != "1" ]; then
  skip "no UI changes"
elif [ ! -d "$PROJECT_ROOT/apps/ui/node_modules" ]; then
  echo "   ⏭️  skipped (no node_modules)"
elif [ "$UI_DEPS_STALE" = "1" ]; then
  fail "UI lint — stale node_modules; run: cd apps/ui && pnpm install"
else
  if UI_LINT_OUTPUT="$(cd "$PROJECT_ROOT/apps/ui" && pnpm run lint 2>&1)"; then
    pass "UI lint"
  else
    [ -n "$UI_LINT_OUTPUT" ] && printf '%s\n' "$UI_LINT_OUTPUT" | sed 's/^/   /'
    fail "UI lint — run: cd apps/ui && pnpm run lint -- --fix"
  fi
fi

# 6. Migration ordering check
echo "6/33 Migration names"
if MIGRATION_ORDERING_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-migration-ordering.sh" 2>&1
)"; then
  pass "$MIGRATION_ORDERING_OUTPUT"
else
  printf '%s\n' "$MIGRATION_ORDERING_OUTPUT" | sed 's/^/   /'
  fail "migration name check failed"
fi

# 7. Migration immutability check
echo "7/33 Migration immutability"
if MIGRATION_IMMUTABILITY_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-migration-immutability.sh" 2>&1
)"; then
  pass "existing migrations unchanged"
else
  printf '%s\n' "$MIGRATION_IMMUTABILITY_OUTPUT" | sed 's/^/   /'
  fail "migration immutability check failed"
fi

# 8. Server integration test enumeration
echo "8/33 Server test enumeration"
if SERVER_TEST_ENUM_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-test-enumeration.sh" 2>&1
)"; then
  pass "$SERVER_TEST_ENUM_OUTPUT"
else
  printf '%s\n' "$SERVER_TEST_ENUM_OUTPUT" | sed 's/^/   /'
  fail "server test enumeration check failed"
fi

# 9. Public everruns example inventory and compile check
echo "9/33 Public everruns examples"
if EVERRUNS_EXAMPLES_OUTPUT="$(
  EVERRUNS_EXAMPLES_SKIP_COMPILE=1 bash "$PROJECT_ROOT/scripts/lib/check-everruns-examples.sh" 2>&1
)"; then
  if [ "$RUST_CHANGED" = "1" ]; then
    pass "public everruns example inventory uses the facade; compilation covered by clippy"
  else
    pass "public everruns example inventory uses the facade"
  fi
else
  printf '%s\n' "$EVERRUNS_EXAMPLES_OUTPUT" | sed 's/^/   /'
  fail "public everruns example check failed"
fi

# 10. Knowledge bundle conformance
echo "10/33 Knowledge bundle conformance"
if KNOWLEDGE_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/test-knowledge-okf.sh" 2>&1
)"; then
  pass "$KNOWLEDGE_OUTPUT"
else
  printf '%s\n' "$KNOWLEDGE_OUTPUT" | sed 's/^/   /'
  fail "knowledge bundle conformance check failed"
fi

# 11. Docs catalogs against the code (capability index, harness pages, event
# reference, environment-variable summary). Python only; runs in about a second.
echo "11/33 Docs catalogs"
if DOCS_CATALOGS_OUTPUT="$(
  python3 "$PROJECT_ROOT/scripts/check_docs_catalogs.py" 2>&1
)"; then
  pass "$DOCS_CATALOGS_OUTPUT"
else
  printf '%s\n' "$DOCS_CATALOGS_OUTPUT" | sed 's/^/   /'
  fail "docs catalogs drifted — see scripts/check_docs_catalogs.py"
fi

# 12. Published crate documentation contract
echo "12/33 Published crate documentation"
if PUBLISHED_DOCS_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/test-published-crate-docs.sh" 2>&1
)"; then
  pass "$PUBLISHED_DOCS_OUTPUT"
else
  printf '%s\n' "$PUBLISHED_DOCS_OUTPUT" | sed 's/^/   /'
  fail "published crate documentation check failed"
fi

# 13. Capability contract architecture guard (EVE-873)
echo "13/33 Capability contract guard"
if CAPABILITY_CONTRACT_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-capability-contract.sh" 2>&1
)"; then
  pass "$CAPABILITY_CONTRACT_OUTPUT"
else
  printf '%s\n' "$CAPABILITY_CONTRACT_OUTPUT" | sed 's/^/   /'
  fail "capability contract guard failed"
fi

# 14. Test-support isolation guard (EVE-875)
echo "14/33 Test-support isolation guard"
if TEST_SUPPORT_ISOLATION_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-test-support-isolation.sh" 2>&1
)"; then
  pass "$TEST_SUPPORT_ISOLATION_OUTPUT"
else
  printf '%s\n' "$TEST_SUPPORT_ISOLATION_OUTPUT" | sed 's/^/   /'
  fail "test-support isolation guard failed"
fi

# 15. Observability isolation guard (EVE-876)
echo "15/33 Observability isolation guard"
if OBSERVABILITY_ISOLATION_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-observability-isolation.sh" 2>&1
)"; then
  pass "$OBSERVABILITY_ISOLATION_OUTPUT"
else
  printf '%s\n' "$OBSERVABILITY_ISOLATION_OUTPUT" | sed 's/^/   /'
  fail "observability isolation guard failed"
fi

# 16. Agent-record isolation guard (EVE-877, EVE-881, EVE-882, EVE-878,
#     EVE-879: Agent, Harness, Session, eval/observer/feature-management
#     records, and connector/OAuth/email infrastructure)
echo "16/33 Agent-record isolation guard"
if AGENT_RECORD_ISOLATION_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-agent-record-isolation.sh" 2>&1
)"; then
  pass "$AGENT_RECORD_ISOLATION_OUTPUT"
else
  printf '%s\n' "$AGENT_RECORD_ISOLATION_OUTPUT" | sed 's/^/   /'
  fail "agent-record isolation guard failed"
fi

# 17. Provider isolation guard (EVE-874)
echo "17/33 Provider isolation guard"
if PROVIDER_ISOLATION_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-provider-isolation.sh" 2>&1
)"; then
  pass "$PROVIDER_ISOLATION_OUTPUT"
else
  printf '%s\n' "$PROVIDER_ISOLATION_OUTPUT" | sed 's/^/   /'
  fail "provider isolation guard failed"
fi

# 18. Integration catalog guard
echo "18/33 Integration catalog guard"
if INTEGRATION_CATALOG_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-integration-catalog.sh" 2>&1
)"; then
  pass "$INTEGRATION_CATALOG_OUTPUT"
else
  printf '%s\n' "$INTEGRATION_CATALOG_OUTPUT" | sed 's/^/   /'
  fail "integration catalog guard failed"
fi

# 19. Core kernel dependency guard (EVE-903)
echo "19/33 Core kernel dependency guard"
if CORE_KERNEL_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-core-kernel-dependencies.sh" 2>&1 &&
    bash "$PROJECT_ROOT/scripts/test-core-feature-modules.sh" 2>&1
)"; then
  pass "$CORE_KERNEL_OUTPUT"
else
  printf '%s\n' "$CORE_KERNEL_OUTPUT" | sed 's/^/   /'
  fail "core kernel dependency guard failed"
fi

# 20. Durable isolation guard: the generic engine has no everruns-* deps
echo "20/33 Durable isolation guard"
if DURABLE_ISOLATION_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-durable-isolation.sh" 2>&1 &&
    bash "$PROJECT_ROOT/scripts/test-durable-isolation.sh" 2>&1
)"; then
  pass "$DURABLE_ISOLATION_OUTPUT"
else
  printf '%s\n' "$DURABLE_ISOLATION_OUTPUT" | sed 's/^/   /'
  fail "durable isolation guard failed"
fi

# 21. Database driver ownership (including embedded SQLite).
echo "21/33 Database driver isolation guard"
if DATABASE_ISOLATION_OUTPUT="$(
  python3 "$PROJECT_ROOT/scripts/test-database-driver-isolation.py" 2>&1 &&
  bash "$PROJECT_ROOT/scripts/lib/check-database-driver-isolation.sh" 2>&1
)"; then
  pass "$DATABASE_ISOLATION_OUTPUT"
else
  printf '%s\n' "$DATABASE_ISOLATION_OUTPUT" | sed 's/^/   /'
  fail "database driver isolation guard failed"
fi

# 22. Core public API/semver and documentation guard (EVE-906)
echo "22/33 Core public API guard"
if [ "$CORE_API_CHANGED" != "1" ]; then
  skip "core API surface unchanged"
elif CORE_PUBLIC_API_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-core-public-api.sh" 2>&1
)"; then
  pass "$CORE_PUBLIC_API_OUTPUT"
else
  printf '%s\n' "$CORE_PUBLIC_API_OUTPUT" | sed 's/^/   /'
  fail "core public API guard failed"
fi

# 23. Effectful environment capability isolation guard (EVE-883)
echo "23/33 Environment capability isolation guard"
if ENVIRONMENT_CAPABILITY_ISOLATION_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-environment-capability-isolation.sh" 2>&1
)"; then
  pass "$ENVIRONMENT_CAPABILITY_ISOLATION_OUTPUT"
else
  printf '%s\n' "$ENVIRONMENT_CAPABILITY_ISOLATION_OUTPUT" | sed 's/^/   /'
  fail "environment capability isolation guard failed"
fi

# 24. Hosted-capability isolation guard (EVE-885)
echo "24/33 Hosted-capability isolation guard"
if HOSTED_CAPABILITY_ISOLATION_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-hosted-capability-isolation.sh" 2>&1
)"; then
  pass "$HOSTED_CAPABILITY_ISOLATION_OUTPUT"
else
  printf '%s\n' "$HOSTED_CAPABILITY_ISOLATION_OUTPUT" | sed 's/^/   /'
  fail "hosted-capability isolation guard failed"
fi

# 25. Portable policy built-ins isolation guard (EVE-884)
echo "25/33 Portable built-ins isolation guard"
if PORTABLE_BUILTINS_ISOLATION_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-portable-builtins-isolation.sh" 2>&1
)"; then
  pass "$PORTABLE_BUILTINS_ISOLATION_OUTPUT"
else
  printf '%s\n' "$PORTABLE_BUILTINS_ISOLATION_OUTPUT" | sed 's/^/   /'
  fail "portable built-ins isolation guard failed"
fi

# 26. Source file size ratchet
echo "26/33 Source file size ratchet"
if FILE_SIZE_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-file-size.sh" 2>&1
)"; then
  pass "$FILE_SIZE_OUTPUT"
else
  printf '%s\n' "$FILE_SIZE_OUTPUT" | sed 's/^/   /'
  fail "source file size guard failed"
fi

# 27. Log error-field ratchet
echo "27/33 Log error-field ratchet"
if LOG_ERROR_FIELD_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-log-error-field.sh" 2>&1
)"; then
  pass "$LOG_ERROR_FIELD_OUTPUT"
else
  printf '%s\n' "$LOG_ERROR_FIELD_OUTPUT" | sed 's/^/   /'
  fail "log error-field guard failed"
fi

# 28. Server layering: domains/storage/services/records never import crate::api,
#     features read session events through the port, and a shard calls its
#     control plane only through host calls (data plane v2)
echo "28/33 Server API layering and data plane boundary guards"
if SERVER_API_LAYERING_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-server-api-layering.sh" 2>&1
)"; then
  pass "$SERVER_API_LAYERING_OUTPUT"
else
  printf '%s\n' "$SERVER_API_LAYERING_OUTPUT" | sed 's/^/   /'
  fail "server API layering guard failed"
fi
if SESSION_EVENTS_PORT_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-session-events-port.sh" 2>&1
)"; then
  pass "$SESSION_EVENTS_PORT_OUTPUT"
else
  printf '%s\n' "$SESSION_EVENTS_PORT_OUTPUT" | sed 's/^/   /'
  fail "session events port guard failed"
fi
if HTTP_TIMEOUTS_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-http-client-timeouts.sh" 2>&1
)"; then
  pass "$HTTP_TIMEOUTS_OUTPUT"
else
  printf '%s\n' "$HTTP_TIMEOUTS_OUTPUT" | sed 's/^/   /'
  fail "HTTP client timeout guard failed"
fi
if AGENTD_CP_CALLS_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-agentd-control-plane-calls.sh" 2>&1
  bash "$PROJECT_ROOT/scripts/lib/check-agentd-runtime-boundary.sh" 2>&1
)"; then
  pass "$AGENTD_CP_CALLS_OUTPUT"
else
  printf '%s\n' "$AGENTD_CP_CALLS_OUTPUT" | sed 's/^/   /'
  fail "shard control plane calls guard failed"
fi

# 29. Server module layout: folder modules use mod.rs, no path attributes
echo "29/33 Server module layout guard"
if SERVER_MODULE_LAYOUT_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-server-module-layout.sh" 2>&1
)"; then
  pass "$SERVER_MODULE_LAYOUT_OUTPUT"
else
  printf '%s\n' "$SERVER_MODULE_LAYOUT_OUTPUT" | sed 's/^/   /'
  fail "server module layout guard failed"
fi

# 30. Clippy lint floor membership
echo "30/33 Clippy lint floor"
if LINT_FLOOR_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-lint-floor.sh" 2>&1
)"; then
  pass "$LINT_FLOOR_OUTPUT"
else
  printf '%s\n' "$LINT_FLOOR_OUTPUT" | sed 's/^/   /'
  fail "clippy lint floor guard failed"
fi

# 31. Links to the former docs host (the docs live at everruns.com/docs)
echo "31/33 Docs host links"
if DOCS_HOST_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-docs-host.sh" 2>&1
)"; then
  pass "$DOCS_HOST_OUTPUT"
else
  printf '%s\n' "$DOCS_HOST_OUTPUT" | sed 's/^/   /'
  fail "docs host link guard failed"
fi

# 32. Ignored Rust tests (nothing runs them)
echo "32/33 Ignored tests"
if IGNORED_TESTS_OUTPUT="$(
  bash "$PROJECT_ROOT/scripts/lib/check-no-ignored-tests.sh" 2>&1
)"; then
  pass "$IGNORED_TESTS_OUTPUT"
else
  printf '%s\n' "$IGNORED_TESTS_OUTPUT" | sed 's/^/   /'
  fail "ignored test guard failed"
fi

# 33. Commit author attribution check
echo "33/33 Commit author attribution"
if ! resolve_commit_git_identity; then
  fail "commit identity invalid — fix git config or set GIT_USER_NAME/GIT_USER_EMAIL to a real user"
elif OFFENDING_COMMIT="$(find_agent_like_outgoing_commit)"; then
  IFS=$'\t' read -r OFFENDING_SHA OFFENDING_NAME OFFENDING_EMAIL <<< "$OFFENDING_COMMIT"
  fail "outgoing commit $OFFENDING_SHA has agent-like author '$OFFENDING_NAME <$OFFENDING_EMAIL>'"
else
  pass "commit author ($RESOLVED_GIT_AUTHOR_SOURCE): $RESOLVED_GIT_AUTHOR_NAME <$RESOLVED_GIT_AUTHOR_EMAIL>"
fi

echo ""
if [ $FAILED -ne 0 ]; then
  echo "❌ Pre-push checks failed. Fix issues above."
  echo "   Auto-fix: just fmt"
  exit 1
fi
echo "✅ All pre-push checks passed."
