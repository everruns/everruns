# Everruns development commands
# Install just: cargo install just (or ./scripts/init-cloud-env.sh for pre-built binary)
# Usage: just <recipe>   (or: just --list)

mod ui
mod docs
mod durable
mod example

# Default recipe: show available commands
default:
    @just --list

# === Setup ===

# Install all development dependencies (Rust tools + UI + Docs)
init:
    ./scripts/lib/setup.sh init

# Install the everruns CLI from local source
install-cli:
    cargo install --path crates/cli --force

# Upload example agents from examples/agents/
upload-agents:
    ./scripts/lib/setup.sh upload-agents

# === Infrastructure Services ===

# Start infrastructure services (Postgres via pg_ctl, Valkey as process)
start-infra:
    ./scripts/lib/infra.sh start

# Stop infrastructure services
stop-infra:
    ./scripts/lib/infra.sh stop

# Stop and remove all infrastructure data (pg data, valkey)
reset:
    ./scripts/lib/infra.sh reset

# Create a new server migration named by UTC time (YYYYMMDDHHMMSS_<name>.sql)
new-migration name:
    #!/usr/bin/env bash
    set -euo pipefail
    name="{{name}}"
    if ! [[ "$name" =~ ^[a-z0-9_]+$ ]]; then
        echo "migration name must be lowercase letters, digits and underscores" >&2
        exit 1
    fi
    file="crates/server/migrations/$(date -u +%Y%m%d%H%M%S)_${name}.sql"
    printf -- '-- %s\n' "$name" > "$file"
    echo "$file"

# === Build & Test ===

# Build all crates
build:
    cargo build

# Run all tests (Rust + UI e2e)
# Note: uses default features only. PostgreSQL-gated tests (postgres-tests, failpoints)
# are run via `just test-integration` which starts local infrastructure and enables those features.
test:
    cargo test
    cd apps/ui && pnpm run e2e 2>/dev/null || echo "(e2e skipped)"

# Run repository shell-layer tests (scripts/test-*.sh)
test-shell:
    ./scripts/run-shell-tests.sh

# Run a verifier, e.g. `just verify agents-1m --plan` (verifiers/<name>/verify).
verify name *args:
    verifiers/{{name}}/verify {{args}}

# Validate the canonical knowledge/ OKF v0.2 bundle. The upstream linter is
# optional locally and pinned in CI; install it with `just install-okf-lint`.
check-okf:
    #!/usr/bin/env bash
    set -euo pipefail
    python3 scripts/check_okf.py knowledge
    if command -v okf-lint >/dev/null; then
        okf-lint knowledge --max-line-length 10000
    else
        echo "okf-lint not installed — skipping upstream check"
    fi

# Install the upstream OKF v0.2 linter version used by CI.
install-okf-lint:
    cargo install okf-lint --version 0.1.1 --locked

# Run pure unit tests (no PostgreSQL required) - fast feedback
test-unit:
    cargo test -p everruns-drivers --lib --all-features
    cargo test -p everruns-internal-protocol --lib --all-features
    cargo test -p everruns-core --lib --all-features
    cargo test -p everruns --all-features --test host -- --test-threads=1
    cargo test -p everruns-cli --test auth_integration_test -- --test-threads=1

# Run integration tests (requires PostgreSQL via start-infra or externally)
test-integration: start-infra
    #!/usr/bin/env bash
    set -e
    if [ -z "${DATABASE_URL:-}" ]; then
        DB_HOST="${DB_HOST:-localhost}"
        DB_PORT="${DB_PORT:-${PORT_PREFIX:+${PORT_PREFIX}32}}"
        DB_PORT="${DB_PORT:-9332}"
        DB_USER="${DB_USER:-everruns}"
        DB_NAME="${DB_NAME:-everruns_test}"
        export DB_HOST DB_PORT DB_USER DB_NAME
        export DATABASE_URL="postgres://everruns:everruns@${DB_HOST}:${DB_PORT}/${DB_NAME}"
        # Wait for postgres
        for i in {1..30}; do
            if pg_isready -h "${DB_HOST}" -p "${DB_PORT}" -U "${DB_USER}" 2>/dev/null; then break; fi
            sleep 1
        done
        createdb -h "${DB_HOST}" -p "${DB_PORT}" -U "${DB_USER}" "${DB_NAME}" 2>/dev/null || true
    fi
    # Run migrations
    sqlx migrate run --source crates/server/migrations
    # Run tests
    cargo test -p everruns-server --lib
    cargo test -p everruns-server --test contracts
    cargo test -p everruns-server --test server_integration -- --test-threads=1
    cargo test -p everruns-server --test domain -- --test-threads=1
    cargo test -p everruns-durable --test postgres_integration_test --features postgres-tests -- --test-threads=1
    cargo test -p everruns-durable --test postgres_repository_test --features postgres-tests -- --test-threads=1
    cargo test -p everruns-durable --test store_conformance_test --test schema_drift_test --features postgres-tests -- --test-threads=1
    cargo test -p everruns-durable --test failure_injection_test --test agent_reliability_test --features "failpoints,postgres-tests" -- --test-threads=1

# Run workflow tests (requires running server + worker)
test-workflow:
    cargo test -p everruns-server --test workflow_test -- --test-threads=1

# Run LLM tests against real APIs (provider API keys required; MODEL_API_KEY covers Meta)
# Skip providers: SKIP_LLM_INTEGRATION_TESTS_PROVIDERS=gemini just test-llm
test-llm:
    cargo test -p everruns-llm-tests --test agent_run_basic
    cargo test -p everruns-llm-tests --test agent_run_with_thinking

# Run all formatters and linters (auto-fix)
fmt:
    cargo fmt
    cargo clippy --all-targets --fix --allow-dirty --allow-staged 2>/dev/null || true
    cd apps/ui && pnpm run format 2>/dev/null || true
    cd apps/ui && pnpm run lint -- --fix 2>/dev/null || true

# Run format, lint, and test checks
check:
    cargo fmt --check
    cargo clippy --all-targets -- -D warnings
    cargo test

# Run changed-surface checks with a dedicated Rust cache shared across worktrees.
pre-push:
    ./scripts/lib/pre-push.sh

# Run every pre-push check regardless of the changed files.
pre-push-full:
    EVERRUNS_PRE_PUSH_FULL=1 ./scripts/lib/pre-push.sh

# Check a release PR against crates.io before merge: new version, new names.
release-preflight:
    python3 scripts/release-preflight.py --registry

# Report crates in the publish set still missing the workspace version on crates.io.
release-status:
    python3 scripts/release-preflight.py --audit

# Run all pre-PR checks (fmt, clippy, tests, UI, OpenAPI, docs)
pre-pr:
    ./scripts/lib/pre-pr.sh

# Clean build artifacts
clean:
    cargo clean

# Reclaim disk by dropping incremental caches, keeping compiled artifacts
prune:
    ./scripts/lib/prune-build-cache.sh

# === Services ===

# Start in DEV MODE (in-memory storage, no PostgreSQL required)
start-dev *args:
    ./scripts/lib/services.sh start-dev {{args}}

# Start everything with auto-reload (Postgres, Valkey, API, Worker, UI)
start-all *args:
    ./scripts/lib/services.sh start-all {{args}}

# Put an org that already has v1 sessions on the local data plane (needs `just start-all` running)
dp-enable org:
    ./scripts/lib/services.sh dp-enable {{org}}

# Start in PRODUCTION MODE (release builds, no watchers, production UI)
start-production *args:
    ./scripts/lib/services.sh start-production {{args}}

# Stop all services (API, Worker, UI, Postgres, Valkey)
stop-all:
    ./scripts/lib/services.sh stop-all

# SeaweedFS local S3 for object-storage testing: start|stop|reset|bucket|logs (knowledge/runtime-resources/object-storage.md)
seaweedfs cmd="start":
    ./scripts/lib/seaweedfs.sh {{cmd}}

# === Load Testing ===

# Load test subcommand: just load-test <profile> [args]
# Profiles: quick, medium, heavy
# Example: just load-test medium
#          just load-test quick --help
#          SESSIONS=200 just load-test medium
[no-cd]
load-test profile="medium" *args:
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{profile}}" in
        quick)
            SESSIONS="${SESSIONS:-10}" \
            MESSAGES_PER_SESSION="${MESSAGES_PER_SESSION:-10}" \
            MAX_CONCURRENT="${MAX_CONCURRENT:-10}" \
            cargo bench --package everruns-server --bench load_test -- {{args}}
            ;;
        medium)
            SESSIONS="${SESSIONS:-100}" \
            MESSAGES_PER_SESSION="${MESSAGES_PER_SESSION:-50}" \
            MAX_CONCURRENT="${MAX_CONCURRENT:-50}" \
            cargo bench --package everruns-server --bench load_test -- {{args}}
            ;;
        heavy)
            SESSIONS="${SESSIONS:-500}" \
            MESSAGES_PER_SESSION="${MESSAGES_PER_SESSION:-100}" \
            MAX_CONCURRENT="${MAX_CONCURRENT:-100}" \
            cargo bench --package everruns-server --bench load_test -- {{args}}
            ;;
        *)
            echo "Unknown profile: {{profile}}"
            echo "Available profiles: quick, medium, heavy"
            echo ""
            echo "Usage: just load-test <profile> [args]"
            echo ""
            echo "Profiles:"
            echo "  quick     - 10 sessions, 10 messages (100 total)"
            echo "  medium    - 100 sessions, 50 messages (5000 total) [default]"
            echo "  heavy     - 500 sessions, 100 messages (50000 total)"
            echo ""
            echo "Examples:"
            echo "  just load-test quick"
            echo "  just load-test heavy"
            echo "  SESSIONS=200 just load-test medium"
            exit 1
            ;;
    esac

# Starts the server and a gRPC worker in process against PostgreSQL
# (migrated on start), llmsim answering instantly. Example: --smoke
# Server end-to-end turn latency bench (p50/p95 per turn)
[no-cd]
bench-turn-latency *args:
    DATABASE_URL="${DATABASE_URL:-postgres://everruns:everruns@localhost:${DB_PORT:-9332}/everruns_test}" \
        cargo bench --package everruns-server --bench turn_latency -- {{args}}

# Local stress bench: per-turn DB/WAL/CPU cost under the hosted agent mix, with sweeps.
# Needs release binaries (low-memory settings as for chaos: CARGO_PROFILE_RELEASE_LTO=off) and
# PostgreSQL, NATS, Valkey installed (it starts its own).
# Example: just stress --sessions 200 --prod-shaped --sweep env:MAX_CONCURRENT_MODEL_WAITS=200,2000
[no-cd]
stress *args:
    python3 scripts/stress/run.py \
        --server-bin "${CARGO_TARGET_DIR:-target}/release/everruns-server" \
        --worker-bin "${CARGO_TARGET_DIR:-target}/release/everruns-worker" {{args}}

# Needs running infra (PORT_PREFIX=433 bash scripts/lib/infra.sh start) and release
# binaries in ${CARGO_TARGET_DIR:-target}/release. Example: just chaos --sessions 200 --no-chaos
# Multi-process chaos + load harness: 2 servers, 3 workers, SIGKILLs, turn assertions
[no-cd]
chaos *args:
    python3 scripts/chaos/run.py \
        --server-bin "${CARGO_TARGET_DIR:-target}/release/everruns-server" \
        --worker-bin "${CARGO_TARGET_DIR:-target}/release/everruns-worker" {{args}}

# Authenticated Chat / Agent API / Work Chat capacity bench; simulated models only.
# Default is a small smoke. Full run: just bench-chat-capacity --qualification
[no-cd]
bench-chat-capacity *args:
    cd scripts && "${CAPACITY_PYTHON:-python3}" -m capacity.local {{args}}

# Monty interpreter, durable resume and Linux kernel isolation (Landlock ABI >= 3).
test-monty:
    ./.github/scripts/qualify-monty.sh
