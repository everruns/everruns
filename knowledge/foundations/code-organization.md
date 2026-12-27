---
type: Specification
title: "Code Organization"
description: "Developer conventions: formatting, testing, error handling, UI patterns."
tags:
  - everruns
  - foundations
---
# Code Organization

## Abstract

Developer conventions for formatting, testing, error handling, and UI patterns. For architecture, layer separation, naming conventions, and type flow, see `knowledge/foundations/architecture.md`.

## Crate Documentation

Every workspace crate ships a `README.md` (referenced by `readme = "README.md"`
in its `Cargo.toml`) and a crate-level rustdoc comment (`//!`) on its
`lib.rs`/`main.rs`. Both are user-facing surfaces. For published crates the
README renders on crates.io and the rustdoc on docs.rs; for unpublished
workspace crates the README is read on GitHub and the rustdoc via local
`cargo doc`. Either way they must read as documentation for a newcomer, not as
internal notes.

**Every README must include:**

1. A one-line tagline under the `# crate-name` title.
2. An abstract: one short paragraph stating what the crate is and does.
3. An ecosystem line linking [everruns.com](https://everruns.com) and naming how
   the crate fits (which crates it builds on or pairs with).
4. A quick example, runnable when the crate exposes a usable standalone API;
   a minimal usage snippet for internal or generated crates that cannot run
   standalone.
5. A short "What It Provides" / "Features" list.
6. A "Documentation" section linking the relevant
   [everruns.com/docs](https://everruns.com/docs) page(s), and, for published
   crates, the docs.rs API reference.
7. A "License" section linking the repository
   [`LICENSE`](https://github.com/everruns/everruns/blob/main/LICENSE) (MIT).

**Crate-level rustdoc** should mirror the README's abstract, ecosystem line, and a
compiled example, so docs.rs and crates.io tell the same story. Examples in
`//!` blocks are compiled as doctests and must pass.

**Exclude from both surfaces:**

- Publishing/release mechanics, CI wiring, or "keep this in sync" maintainer notes.
- Links to internal `knowledge/` files (they do not resolve on crates.io or docs.rs);
  reference design intent in code comments instead, or link a published
  everruns.com/docs page.
- Internal "Decision:" scratch notes as the lead content. Reframe durable design
  rationale as a brief, user-facing "Design notes" subsection or move it to
  inline code comments.

**Badges** (crates.io version, docs.rs, license) belong only on crates whose
manifest permits crates.io publishing. A crates.io or docs.rs badge on an
unpublished crate renders as a broken link, so unpublished crates use a
badge-free header and omit docs.rs links.

### Crate dependency conventions

A crate boundary exists for ownership, not for source-file count. Retain or
introduce a crate when it provides at least one independently useful boundary:
an application/public contract, a kernel dependency firewall, a deployment or
process boundary, or a selectable integration/driver. A leaf package that only
forwards or re-exports another owner's implementation adds release overhead and
should be folded into that owner. Conversely, mechanical consolidation must not
erase one of those boundaries merely to reduce the workspace package count.

Repository folders may group related packages without merging their package
identity. `crates/drivers/` was such a grouping until the vendor drivers were
folded into one `everruns-drivers` crate with a feature per vendor: they shared
one SPI, one version, and one owner, so separate packages bought nothing but
publish slots.

The `everruns-drivers` crate (vendor modules `openai`, `anthropic`, `gemini`,
`bedrock`, `mai`, `fireworks`, `openrouter`, `meta`, `cloudflare`, `vercel`)
depends on `everruns-contracts`, **not** `everruns-core`. `everruns-contracts` is the lean provider/LLM abstraction crate
that owns the driver surface (`ChatDriver`, the shared OpenAI/OpenResponses
protocol drivers, model profiles, retry/stream helpers, typed IDs, the
credential form schema, and the LLM error taxonomy). It carries none of core's
hosted subtrees (`a2a` gRPC, concrete knowledge/vector backends, platform delegation), so a
standalone provider build never pulls them in. Connector, sandbox, SQL, knowledge, and vector extension traits share this owner;
HTTP transports, schema derives, database ID codecs, and sandbox inventory
registration are explicit features. The contracts crate has no core or platform
dependency. A provider is therefore a pure
`ChatDriver` implementation with no dependency on core's agent-loop runtime.
Since EVE-874 provider crates carry **no** `everruns-core` edge at all, not
even as a dev-dependency; wire-level tests build their fixtures in-crate, and
`scripts/lib/check-provider-isolation.sh` (pre-push + CI) rejects a direct
core/host/platform/server dependency on any edge kind, plus any heavy core
feature subtree (sqlx/utoipa/inventory/axum/tonic) in provider-only shipped
trees. Default-product registration stays a composition concern: the worker
(`crates/server/src/worker_runtime/adapters.rs`) assembles all official drivers into the
product registry, and downstream providers register through the open
`DriverRegistry` boundaries alone (see
`crates/everruns/tests/fixtures/external-consumer/provider-pack/`).

Deterministic simulation lives in the publishable `everruns-llmsim` crate:
the driver, configuration and scripted-turn types, registry helpers, and the
optional host-builder extension. The Framework facade and worker consume it
directly, so production never depends on a crate named test-support.
`everruns-test-support` owns the in-memory agentic loop, mock test doubles,
reusable writable message/event fixtures, and fake/demo capabilities. Its
0.17 simulator paths are re-exported only as a documented 0.18 migration
bridge. `everruns-core` carries no simulator edge, product registries never
register fixtures, and `scripts/lib/check-test-support-isolation.sh`
(pre-push + CI) enforces these boundaries. Concrete
application-grade agent, harness, session, and provider stores live in
`everruns-core` (`host` feature); hosted conversation writes append only to its canonical
`EventLog`, with `EventHistory` providing the read-only message projection.

Telemetry initialization and exporter implementations live in
`everruns_core::host::observability`: opt-in OTLP exporter wiring,
tracing-subscriber layers, `TelemetryConfig`/`init_telemetry`, the
`CompositeEventListener` fan-out, and the OTel/Braintrust listeners.
Default core keeps neutral contracts and carries no exporter dependencies;
server and worker binaries enable the opt-in exporter features explicitly.
`scripts/lib/check-observability-isolation.sh` (pre-push + CI) enforces the
boundary and keeps Framework/provider dependency trees exporter-free.

`everruns-durable` is a generic durable-execution engine with no `everruns-*`
normal or build dependency; it knows workflows, activities, tasks and
schedules, not agents or turns. Turns do not run on it: a worker runs each
session's turn on a leased session actor (`crates/worker/src/actor_runtime/`).
The worker's task loop (`task_driver.rs`) runs the queued activities that are
not turns. `scripts/lib/check-durable-isolation.sh` (pre-push + CI) enforces
the boundary.

Environment-backed capability implementations live outside `everruns-core`.
Core owns the capability, tool, filesystem, egress, and MCP-neutral contracts;
focused integration crates own filesystem, Bashkit, web fetch, and
OpenRouter workspace behavior. Core’s `mcp` feature owns the MCP capability
adapter; its separate `direct-egress` feature owns the concrete HTTP transport.
Core’s host module accepts injected services. `everruns::batteries` selects
concrete integrations for embedders, and `everruns-capabilities` composes the
complete hosted-product catalog. The
`scripts/lib/check-environment-capability-isolation.sh` pre-push/CI guard keeps
the implementation modules and their shell/interpreter/transport dependencies
out of default core and the default Framework dependency tree.

Core's per-turn service contracts follow the same ownership rule internally:
loading, provider resolution, tool context, filesystem, session services,
durability, events, images, connections, and delegation each have a focused module. A generic
`traits` module is not a public boundary. Host-only construction contracts,
including `SessionFileSystemFactory`, live in `everruns-core` (`host` feature) with the
composition that consumes them.

Hosted capability implementations live in `everruns-capabilities` (EVE-885):
platform depends on the neutral `everruns-core` (`host` feature) extension ports and installs
typed context services, subagent delegation, and turn-dependent hosted tools.
The reverse `host -> platform` edge is forbidden so the reusable execution
host remains product-independent.
Those implementations include Knowledge Bases and Indexes, Memories, subagent/agent/A2A delegation,
background and scheduled session work, user hooks, citations, model scouting,
OpenRouter workspace management, and platform-management tools. Core retains
the neutral `Capability`/tool/event/task/delegation contracts, generic
collection hooks, and type-keyed extension bag. Product server/worker/local
presets compose the hosted registry explicitly; the Framework preset does not
advertise service-backed product capabilities. The capability-isolation guard
keeps these implementations and their service contracts out of core.

Session metadata and key/secret storage are host services, not product
entities. `everruns-core` (`host` feature) owns `SessionMutator` plus the portable
`session` and `session_storage` capabilities, and platform re-exports that surface. The
default Framework host can therefore provide them without compiling the
control plane. `session_sql_database` and `session_sandbox` stay in
`everruns-capabilities` because their implementations are hosted resources.

Control-plane records stay in the server (EVE-1159), each in its owning domain as
`crates/server/src/domains/<domain>/record.rs`, including workspace, agent, harness,
session, provider, model, organization, and audit rows. `crates/server/src/records`
holds only shapes no single domain owns (wire conversions, feature flags, email).
`everruns-contracts` owns neutral sandbox, checkpoint, SQL, vector, knowledge, and
connector interfaces. `everruns-capabilities` owns hosted orchestration and
consumes runtime views; library hosts never materialize control-plane records.
Session task,
schedule and resource records stay while core execution still consumes them;
their deployment-specific quota policy is resolved by local/server adapters,
not from environment variables in the kernel.

`everruns-core` depends on `everruns-contracts` with default features disabled
and imports only the contracts needed by neutral execution. It does not
re-export provider-owned modules. Low-level consumers declare
`everruns-contracts` directly; the application-facing `everruns` facade may
selectively expose the coherent Framework API from either owner. Core’s optional
host modules retain that boundary; enabling a host feature does not introduce a reverse edge into the facade or product crate.

Two pin conventions follow from package publishability:

- **Unpublished** crates reference path deps without a version
  (`{ path = "../../contracts" }` for crates nested under `crates/drivers/`;
  top-level workspace crates use their corresponding sibling path).
- **Published** crates inherit the one platform version with
  `version.workspace = true` and never declare a version of their own. Their
  internal path dependencies pin that same version, including dependencies
  inherited from `[workspace.dependencies]`, so the publish set moves as a unit
  and a stranded dependant cannot be expressed.
  `scripts/sync-publish-pin-versions.py` discovers both packages and edges from
  Cargo metadata, so there is no release allowlist to update when a crate moves.
  See `knowledge/project/release-process.md` for why the platform is
  single-versioned.
- **Dev-dependencies** stay version-less by default: `cargo publish` strips a
  version-less path dev-dependency, which keeps siblings that dev-depend on each
  other free of a publish-order deadlock. A dev-dependency that needs features the
  workspace entry does not carry (`everruns-ard` dev-depends on `everruns-core`
  with `direct-egress`) spells out its own version and is then synced like any
  other pin, because a release moves every crate's version and would otherwise
  leave the published crate requesting a version that no longer exists.

## Formatting

### Rust

Use `rustfmt` (standard Rust formatter):

```bash
cargo fmt           # Format all Rust code
cargo fmt --check   # Check formatting (CI)
```

### UI (JavaScript/TypeScript)

Use `oxfmt` (Rust-powered formatter from Oxc project):

```bash
cd apps/ui
pnpm run format        # Format all UI code
pnpm run format:check  # Check formatting (CI)
```

Config: `apps/ui/oxfmt.json` (100 char width, single quotes, trailing commas)

### UI type checking

The console and standalone Work Chat use the pinned experimental `tsrs` compiler
for type checking. Their build scripts first generate Next.js route types, then
run `tsrs` with strictness controlled by each app's existing `tsconfig.json`.
A diagnostic must stop the build before Next.js compilation starts. Next.js's
built-in TypeScript checker is disabled only because that mandatory gate replaces
it; invoke the package build script rather than `next build` directly.

Keep the `typescript` package for editor integrations and tools that consume its
JavaScript compiler API. It is not the build checker. The console's release-age
exception covers only the explicitly pinned compiler and matching native binaries;
normal dependency maintenance retains the seven-day floor.

### Running All Formatters

```bash
just fmt  # Runs cargo fmt + oxfmt + oxlint --fix
```

### Policy Enforcement

Every non-GET `Command` impl MUST declare `fn policy() -> Option<&'static Policy>`. The command runner (`Command::run`) evaluates the declared policy against the `PermissionResolver` threaded through `Ctx` before dispatching to `execute`. Use `Caller::internal(org_id)` for gRPC/internal paths. See `knowledge/security/permissions.md` for the full policy model.

## Error Handling

**API errors:**
- Never expose internal details to clients
- Return generic messages: "Not found", "Invalid request", "Internal server error"
- Always log full error server-side with `tracing::error!()`

```rust
let result = db.operation().await.map_err(|e| {
    tracing::error!("Operation failed: {}", e);
    StatusCode::INTERNAL_SERVER_ERROR
})?;
```

## Testing

### Test Philosophy

Tests are organized by dependency requirements and execution speed:

1. **Unit tests (pure)** - Fast, no external dependencies, run first for quick feedback
2. **Integration tests (PostgreSQL)** - Test against real database, validate persistence
3. **Workflow tests (Server + Worker)** - End-to-end LLM execution with running services
4. **LLM tests** - Real API calls, require API keys, validate LLM integration

### Test Categories

| Category | CI Job | Dependencies | Speed | Run Command |
|----------|--------|--------------|-------|-------------|
| Shell (Repo Scripts) | `shell-test` | Bash + repo script deps | ~10s | `just test-shell` |
| Unit (Pure) | `unit-test` | None | ~30s | `just test-unit` |
| Integration | `integration-test` | PostgreSQL | ~2min | `just test-integration` |
| Workflow | `workflow-test` | Server + Worker | ~3min | `just test-workflow` |
| CLI E2E | `cli-e2e-test` | Server (DEV_MODE) | ~2min | `./scripts/cli-e2e-test.sh` |
| LLM | (manual) | API keys | varies | `just test-llm` |

`integration-test` is path-filtered in CI and runs when PostgreSQL-backed
surfaces, provider live-test crates bundled into that job, workspace dependency
files, the Rust toolchain pin, or the CI workflow itself change.

### Unit Tests (Pure)

**Goal:** Fast feedback on logic errors without infrastructure.

**Crates tested:**
- `everruns-drivers` - LLM vendor drivers, request/response parsing
- `everruns-internal-protocol` - Protobuf definitions
- `everruns-core` - Agent logic, tool handling, prompt building
- `everruns-core` (`host` feature) - in-process runtime and shared host-phase orchestration
- `everruns-cli` - subprocess integration tests for help text, auth profile handling, and file-sync argument validation

Note: `everruns-cli` is binary-only (no lib target). Keep its lightweight subprocess
coverage in `crates/cli/tests/*.rs`; use CLI E2E tests for full round-trip flows
against a running server.

**What to test:**
- Serialization/deserialization
- Pure functions
- Business logic without external dependencies
- Error handling paths

```bash
just test-unit  # Runs in ~30s, no Docker needed
```

### Integration Tests (PostgreSQL)

**Goal:** Validate API endpoints, repository layer, and durable execution against real PostgreSQL.

**Test files:**
- `crates/server/tests/server_integration/api_integration_test.rs` - HTTP API tests (in-process, no TCP)
- `crates/server/tests/server_integration/repository_conformance_test.rs` - Storage conformance tests on PostgreSQL
- `crates/server/tests/server_integration/repository_integration_test.rs` - Direct repository layer tests
- `crates/server/tests/domain/ag_ui_integration_test.rs` - AG-UI embedding + publish gating
- `crates/server/tests/domain/auth_integration_test.rs` - Refresh/revocation, cookie flags, JWT paths
- `crates/server/tests/domain/cli_auth_test.rs` - CLI login flow (start/callback/success)
- `crates/server/tests/domain/cli_auth_no_org_test.rs` - CLI exchange rejects no-org users (EVE-195)
- `crates/server/tests/domain/client_side_tools_test.rs` - Tool call / result wire format
- `crates/server/tests/domain/evals_integration_test.rs` - Eval case/score/run HTTP surface
- `crates/server/tests/domain/llm_model_default_test.rs` - Org default model upsert/clear
- `crates/server/tests/domain/org_creation_test.rs` - Organization + membership reconciliation
- `crates/server/tests/domain/org_isolation_test.rs` - Cross-org isolation (agents, mcp, models, sessions)
- `crates/server/tests/domain/org_lifecycle_test.rs` - Switch org, cookie scoping, unknown org rejection
- `crates/server/tests/domain/schedule_integration_test.rs` - Scheduled-task CRUD + pause/resume
- `crates/server/tests/domain/session_git_integration_test.rs` - Per-session git log/diff/refs
- These, plus the rest of the "domain" CI shard's suites, build into one
  `tests/domain/main.rs` binary (`cargo test -p everruns-server --test domain`)
  so the shard pays one crate link instead of one per file; see
  `knowledge/project/ci-build-time.md`.
- `crates/durable/tests/postgres_integration_test.rs` - Durable execution task queue, workflows
- `crates/durable/tests/postgres_repository_test.rs` - Durable SQL queries, circuit breakers
- `crates/durable/tests/schema_drift_test.rs` - Crate-owned schema (`PostgresWorkflowEventStore::migrate`) matches the server migrations for the durable tables
- `crates/durable/tests/failure_injection_test.rs` - fail-rs rollback and retry coverage (`failpoints,postgres-tests`)
- `crates/durable/tests/agent_reliability_test.rs` - store reliability under worker crashes, restarts and network/database failures (`failpoints,postgres-tests`)

> Not yet CI-wired: `mcp_endpoint_test.rs` and `skills_integration_test.rs` fail
> due to shared-fixture name collisions and stale catalog expectations; tracked
> as follow-ups. `workflow_test.rs` requires a live server+worker and stays a
> manual/live test.

**What to test:**
- CRUD operations for all entities
- Database constraints and migrations
- Transaction handling
- Query correctness
- Soft-delete behavior (agents archived, not hard-deleted)
- Append-only constraints (events cannot be deleted)

**Durable test requirements:**
- Tests using `claim_task` must register workers first via `register_test_worker()`
- Workers must be cleaned up via `cleanup_worker()` at test end
- This is required because `claim_task` SQL joins against `durable_workers` table

```bash
just test-integration  # Starts Docker, runs migrations, tests
```

### Workflow Tests (Server + Worker)

**Goal:** End-to-end validation of LLM workflow execution.

**Test file:** `crates/server/tests/workflow_test.rs`

**What to test:**
- Session creation and message handling
- LLM provider integration
- Background job execution
- SSE event streaming

**Requirements:**
- Running API server (`everruns-server`)
- Running data plane (`everruns-server all-in-one` includes one)
- PostgreSQL database
- `ANTHROPIC_API_KEY` or `OPENAI_API_KEY`

```bash
just start-all        # Start server + worker in another terminal
just test-workflow    # Run workflow tests
```

### LLM Tests

**Goal:** Validate LLM client implementations against real APIs.

**Test files:**
- `crates/llm-tests/tests/agent_run_basic.rs` - Basic completion + tool calls
- `crates/llm-tests/tests/agent_run_with_thinking.rs` - Extended thinking (Anthropic)

**Requirements:**
- `ANTHROPIC_API_KEY` and/or `OPENAI_API_KEY` environment variables
- Tests skip gracefully if API keys are not set

```bash
just test-llm  # Run against real LLM APIs
```

### CLI E2E Tests

`scripts/cli-e2e-test.sh` tests the CLI binary against a running server:
- Agent CRUD (create, list, get, delete)
- Session CRUD (create, list, get)
- Chat with LLM response verification
- Capabilities listing

**Requirements:**
- Server running at `localhost:9300` (use `just start-dev --no-watch` or DEV_MODE in CI)
- `DEFAULT_OPENAI_API_KEY` or `DEFAULT_ANTHROPIC_API_KEY` for chat tests
- Use `--skip-chat` flag to skip chat tests when no LLM keys available

```bash
# Run CLI e2e tests locally
just start-dev --no-watch &
./scripts/cli-e2e-test.sh

# Skip chat tests (no LLM keys)
./scripts/cli-e2e-test.sh --skip-chat
```

### Shell Helper Tests

Repo-owned shell-layer tests live in `scripts/test-*.sh` and run through the
shared `just test-shell` / `scripts/run-shell-tests.sh` entrypoint. Keep these
tests in shell when they need to exercise shell libraries, git config/env
behavior, port-prefix expansion, or process-control scripts directly.

Scope:
- `scripts/test-*.sh` covers repository shell libraries and helper behavior
- `.github/scripts/**` stays workflow-specific and is validated by the CI jobs
  that invoke those scripts directly

```bash
just test-shell
```

### Test Infrastructure

**In-process API testing:**
- Uses Tower's `ServiceExt::oneshot` for HTTP testing without TCP listener
- See `crates/server/tests/support/test_harness.rs` for `TestServer` implementation
- Provides fast, isolated tests with full router stack

**Database setup:**
- Server tests need no database to be running. `TestServer::in_memory()` gives each test a
  private copy of the migrated schema on a temporary PostgreSQL the test process starts
  (`crates/server/src/storage/embedded_postgres/`), dropped when the test ends, so constraints apply as in production.
- `TestServer::new()` shares one database: `DATABASE_URL` when set (CI, `just test`), else
  `DB_PORT` on localhost, else a shared database on that same temporary cluster.
- CI uses a PostgreSQL service container for the shared database.

### When to Add Tests

| Scenario | Required Tests |
|----------|----------------|
| New feature | Unit + Integration |
| Bug fix | Regression test reproducing the bug |
| API endpoint | API integration test |
| Database change | Repository integration test |
| LLM behavior | LLM test (if critical) |

### Running Tests

```bash
just test-shell        # Repo shell helper tests
just test-unit         # Pure unit tests (~30s)
just test-integration  # PostgreSQL tests (~2min)
just test-workflow     # E2E with server/worker
just test-llm          # Real LLM API tests
just test              # All Rust tests + UI e2e
just check             # Format + lint + test
```

### UI Component Testing

Framework: Jest 30.x with React Testing Library

Test files location: `apps/ui/src/__tests__/`

Configuration: `apps/ui/jest.config.js`

#### Test Patterns

**Hook Mocking:**
```typescript
const mockUseSchedules = jest.fn();
jest.mock("@/hooks/use-durable", () => ({
  useSchedules: () => mockUseSchedules(),
  useCreateSchedule: () => mockUseCreateSchedule(),
}));

// In beforeEach:
mockUseSchedules.mockReturnValue({
  data: { data: mockData, total: 10 },
  isLoading: false,
  error: null,
  refetch: jest.fn(),
});
```

**QueryClient Wrapper:**
```typescript
const wrapper = ({ children }: { children: ReactNode }) => (
  <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
);

// In beforeEach:
queryClient = new QueryClient({
  defaultOptions: {
    queries: { retry: false },
    mutations: { retry: false },
  },
});
```

**Test Data Factories:**
```typescript
function createSchedule(overrides?: Partial<DurableSchedule>): DurableSchedule {
  return {
    id: "sched_123",
    name: "Daily Backup",
    cron_expression: "0 0 0 * * * *",
    timezone: "UTC",
    target: { type: "workflow", name: "backup", input: {} },
    enabled: true,
    ...overrides,
  };
}
```

**Confirm Dialog Mocking:**
```typescript
const mockConfirm = jest.fn();
window.confirm = mockConfirm;

// In test:
mockConfirm.mockReturnValue(true);  // User confirms
mockConfirm.mockReturnValue(false); // User cancels
```

#### Test Categories

| Category | Focus | Example |
|----------|-------|---------|
| State Tests | Loading, error, empty states | `isLoading: true` |
| Render Tests | Correct data display | Badge variants, formatted dates |
| Interaction Tests | User actions | Button clicks, form submission |
| Filter Tests | Search/filter behavior | Query filtering, status filter |
| Dialog Tests | Modal interactions | Open, form fill, submit, close |

#### Running UI Tests

```bash
cd apps/ui
pnpm test                    # Run all tests
pnpm test -- schedules       # Run tests matching pattern
pnpm test -- --coverage      # With coverage report
pnpm test -- --watch         # Watch mode for development
```

**CI Integration:** UI tests run as part of the `ui-build` job in GitHub Actions CI. Tests must pass before PRs can be merged.

### UI Playwright Smoke

Framework: Playwright (`@playwright/test`), chromium-only.

Test files location: `apps/ui/e2e/`

Configuration: `apps/ui/playwright.config.ts`

**Scope:** PR-gated smoke coverage of shared chat primitives via the `/dev/*` reference gallery pages. These pages render without a running backend (pure Next.js, no API calls), which keeps the suite stable in CI. Product flows requiring authentication and backend state remain out of scope until we add dedicated test fixtures.

**Layering (when to put a test where):**

- Jest + React Testing Library, component-level behavior, hook mocking, dialog interactions.
- Playwright smoke, end-to-end rendering of shared primitives as composed pages; catches regressions that unit-rendered components do not (routing, SSR/CSR hydration, CSS load, provider wiring).
- Durable workflow tests (Rust `workflow-test`), backend-side end-to-end flows.

**CI Integration:** runs as the `ui-e2e` job on every PR where `apps/ui/**` changes. The job installs Playwright chromium, starts `pnpm run dev` via the Playwright webServer config, and executes `pnpm run e2e`.

```bash
cd apps/ui
pnpm run e2e          # Run all Playwright tests
pnpm run e2e:ui       # Run with UI mode
pnpm run e2e:headed   # Run in headed mode
```

### CI Jobs

| Job | What it tests | Dependencies |
|-----|---------------|--------------|
| `unit-test` | Pure logic, no dependencies | None |
| `worker-test` | Worker durable execution lib tests | None |
| `integration-test` | PostgreSQL, in-process API | None |
| `build-binaries` | Builds release binaries, uploads artifacts | None |
| `workflow-test` | Server + worker E2E | `build-binaries` |
| `cli-e2e-test` | CLI binary against DEV_MODE server | `build-binaries` |
| `ui-build` | UI format, lint, Jest, Next.js build | None |
| `ui-e2e` | Playwright smoke against `/dev/*` reference pages | None |

### CI Caching Strategy

Uses `Swatinem/rust-cache@v2` with shared keys for cross-job cache reuse:

| Shared Key | Used By | Purpose |
|------------|---------|---------|
| `clippy` | clippy | Lint checks |
| `test` | unit-test, integration-test, workflow-test | Test compilation |
| `release` | build-binaries, build, openapi-check | Release builds |

**Artifact sharing:** `build-binaries` uploads server/worker/cli binaries as GitHub artifacts. E2E jobs download pre-built binaries instead of rebuilding (~5 min saved per job).

## UI Patterns

### Dropdowns Must Show Display Names

**Rule:** Every dropdown (Select/Combobox) must show the human-readable display name of the selected option, never the raw internal value (e.g. `"Webhook"`, not `"webhook"`; `"Shared Session"`, not `"shared_session"`).

**How it works:** The shared `<Select>` wrapper at `components/ui/select.tsx` walks its `<SelectItem>` children at render time and forwards a `value → label` map to base-ui's `items` prop. base-ui's `<SelectValue>` then resolves the label automatically. Callers do not need to do anything special, just render `<SelectItem value="..."><Label/></SelectItem>` and `<SelectValue />`.

**Authoring rules:**
- Always put a human-readable label in `<SelectItem>` children, never just the raw value.
- Use `<SelectValue />` (no children, no manual lookup) for the common case. The wrapper resolves the label.
- Pass an explicit `<SelectValue>{node}</SelectValue>` only when composing extra trigger content (e.g. icon + label).
- Auto-collection traverses the JSX tree passed as `<Select>` children, it does **not** render custom wrapper components that internally return a `<SelectItem>` (e.g. `<MySelectItem />`). For such cases, or for options that aren't visible as static JSX children of `<Select>` (lists built far from the root, portals, async loads), pass an explicit `items={{ value: label, ... }}` prop on `<Select>`.
- For combobox/autocomplete, options must be `{ value, label }` pairs and the trigger must show `label`.

**Why:** Internal values like `shared_session` or `webhook` leak implementation details into the UI and look unprofessional. Centralising the resolution in the shared wrapper makes "display name" the default and prevents the bug from recurring.

### Entity Select Components

Most entities have an ID (used as value) and a display name. When creating dropdowns for entity selection, create dedicated `{Entity}Select` components that handle the ID-to-name mapping internally.

**Pattern:** `components/{entity}/{entity}-select.tsx`

```tsx
// components/agent/agent-select.tsx
export function AgentSelect({ value, onValueChange, placeholder, includeAll, ... }) {
  const { data: agents = [] } = useAgents();
  const agentMap = useMemo(() => new Map(agents.map(a => [a.id, a])), [agents]);

  return (
    <Select value={value} onValueChange={onValueChange}>
      <SelectTrigger>
        <SelectValue placeholder={placeholder}>
          {value && agentMap.get(value)?.name}
        </SelectValue>
      </SelectTrigger>
      <SelectContent>
        {includeAll && <SelectItem value="all">All</SelectItem>}
        {agents.map((agent) => (
          <SelectItem key={agent.id} value={agent.id}>{agent.name}</SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}
```

**Usage:**
```tsx
// ✅ Clean - component handles ID-to-name mapping
<AgentSelect value={agentId} onValueChange={setAgentId} />
<AgentSelect value={agentId} onValueChange={setAgentId} includeAll />

// ❌ Avoid - manual mapping is error-prone
<Select value={agentId} onValueChange={setAgentId}>
  <SelectValue>{agentMap.get(agentId)?.name}</SelectValue>
  ...
</Select>
```

**Existing components:**
- `AgentSelect` - `components/agent/agent-select.tsx`

**Why:** Centralizes the ID-to-name logic, ensures consistency, and prevents the common bug where `SelectValue` shows the ID instead of the name.

### Entity Filter Menu Components

For filtering lists by entity, use menu-style dropdowns instead of form selects. Menus provide better UX for filters (immediate action, no form submission semantics).

**Pattern:** `components/{entity}/{entity}-filter-menu.tsx`

```tsx
// components/agent/agent-filter-menu.tsx
export function AgentFilterMenu({ value, onValueChange, className }) {
  const { data: agents = [] } = useAgents();
  const [open, setOpen] = useState(false);
  const agentMap = useMemo(() => new Map(agents.map(a => [a.id, a])), [agents]);

  const displayValue = value ? agentMap.get(value)?.name : "All agents";
  const handleValueChange = (newValue: string) => {
    onValueChange(newValue);
    setOpen(false); // Close on selection
  };

  return (
    <DropdownMenu open={open} onOpenChange={setOpen}>
      <DropdownMenuTrigger className={cn(buttonVariants({ variant: "outline" }), className)}>
        {displayValue}
        <ChevronDown className="h-4 w-4 ml-2 opacity-50" />
      </DropdownMenuTrigger>
      <DropdownMenuPositioner align="end">
        <DropdownMenuContent>
          <DropdownMenuRadioGroup value={value} onValueChange={handleValueChange}>
            <DropdownMenuRadioItem value="">All agents</DropdownMenuRadioItem>
            {agents.map((agent) => (
              <DropdownMenuRadioItem key={agent.id} value={agent.id}>
                {agent.name}
              </DropdownMenuRadioItem>
            ))}
          </DropdownMenuRadioGroup>
        </DropdownMenuContent>
      </DropdownMenuPositioner>
    </DropdownMenu>
  );
}
```

**When to use:**
- `{Entity}Select` - Form inputs (creating/editing records)
- `{Entity}FilterMenu` - List filters (filtering tables/lists)

**Existing components:**
- `AgentFilterMenu` - `components/agent/agent-filter-menu.tsx`

### Entity ID Display

**Rule:** Never show entity IDs as visible text. Provide a copy button for ID access.

**Pattern:**
- Display entity name/title prominently
- Add `CopyButton` next to title for ID copying
- Tooltips may show full ID for reference
- If entity has no name, show `"{EntityType} {shortenId(id)}"` as fallback

**Implementation:**
```tsx
// In headers/titles
<h1 className="text-2xl font-bold flex items-center gap-2">
  {entity.name}
  <CopyButton value={entity.id} />
</h1>

// In cards (within Link)
<div className="flex items-center gap-2">
  <CardTitle>{entity.name}</CardTitle>
  <CopyButton value={entity.id} />
</div>

// Fallback when no name
<h1 className="text-2xl font-bold flex items-center gap-2">
  {entity.name || `Agent ${shortenId(entity.id)}`}
  <CopyButton value={entity.id} />
</h1>
```

**Why:** IDs are for programmatic use (API calls, debugging). Users need to copy them occasionally but don't need to see them constantly. This keeps the UI clean while maintaining accessibility.

**Components:**
- `CopyButton` - `components/ui/copy-button.tsx` - Hash (`#`) icon button that copies value to clipboard. Uses `Hash` icon (not generic `Copy`) to visually distinguish "copy ID" from other copy actions (e.g., URL copy buttons). Shows green `Check` icon after copying.

### List Page Structure

For pages listing entities with filters:

```
┌─────────────────────────────────────────────┐
│ Page Title                    [Action Btn]  │  ← Simple header
├─────────────────────────────────────────────┤
│ ┌─────────────────────────────────────────┐ │
│ │ Context Title        [Filter Dropdown]  │ │  ← Card header
│ │ X items                                 │ │
│ ├─────────────────────────────────────────┤ │
│ │ Item list...                            │ │  ← Card content
│ │                                         │ │
│ ├─────────────────────────────────────────┤ │
│ │ Showing 1-20 of X     [Prev] [Next]     │ │  ← Pagination
│ └─────────────────────────────────────────┘ │
└─────────────────────────────────────────────┘
```

**Rules:**
- Page header: Simple title + primary action button (no counts)
- Card header: Contextual title (changes with filter) + item count + filter control
- Card content: List items
- Pagination: Shows range and total for current filter

**Why:** Avoids confusion between "total" and "filtered" counts. The card header count always reflects the current view.

### Page Titles

Every route under `apps/ui/src/app/` MUST set a meaningful `<title>`. Browser
tabs, history, and screen readers rely on it, a single static title across
every page is not acceptable.

**Format:** `<Specific> · <Section> · Everruns`

- Separator: middle dot ` · ` (U+00B7) with single spaces.
- App suffix: always `Everruns` at the end.
- Order: most specific first, broadest last (browser tabs truncate from the
  right, so the distinguishing bit must lead).
- Two to four segments. Drop empty segments, and drop a segment that repeats
  the one before it (`Chat`, `Chat` becomes `Chat · Everruns`).

Examples:

- `Agents · Everruns` (list)
- `New Agent · Agents · Everruns` (create)
- `My Customer Bot · Agent · Everruns` (detail)
- `Edit · My Customer Bot · Agent · Everruns` (edit)
- `API Keys · Settings · Everruns` (settings sub-tab)
- `Trajectory · Friday triage · Session · Everruns` (session sub-tab)
- `Sign in · Everruns` (auth)

**Display name vs name:** for entities with both `name` and `display_name`,
the title MUST use `getDisplayName(entity)` from
`apps/ui/src/lib/entity-lifecycle.ts`. The slug `name` is for URLs, never the
title. While the entity is still loading, fall back to the kind alone
(`Agent · Everruns`), the title updates in place once data resolves.

**Implementation:** `apps/ui/src/lib/page-title.ts` exports `formatPageTitle()`
and `apps/ui/src/hooks/use-page-title.ts` exports `usePageTitle()`. The hook
sets `document.title` via `useEffect` and restores the previous title on
unmount; `null` / `undefined` segments are skipped so loading states work.
Server pages with no client interactivity SHOULD export Next.js `metadata`
instead. Mixing both is fine, the hook overrides static metadata once
mounted.

**Coverage by page type:**

- List/index: section name (`Agents`)
- Create: `New <Kind>`, with the section as a second segment
- Edit: prefix `Edit · ` to the detail title
- Detail: `<displayName> · <Kind>`
- Sub-tabs (sessions, settings, durable): `<Sub> · <Parent specific or kind>`
- Auth: action verb only (`Sign in`, `Sign up`)
- Dev / showcase: `<Component> · Dev` (and `Page not found` when the dev guard
  hides the route in production)
- Error / not-found boundaries (`error.tsx`, `not-found.tsx`): set a title
  matching the rendered fallback (e.g. `Page not found`,
  `Something went wrong`) so tabs do not advertise a nonexistent route

When adding a new route, the page title is part of the work, pages without a
title should fail review.
