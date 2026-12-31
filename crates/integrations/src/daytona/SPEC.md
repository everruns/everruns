# Daytona Capability Specification

## Abstract

The Daytona capability integrates [Daytona](https://www.daytona.io/) cloud-based sandboxes as an agent execution environment. Agents can create, manage, and interact with multiple isolated environments per session via the Daytona REST API. Supports multiple sandboxes per session, each identified by a `sandbox_id`.

**Status**: Available (All environments)

## Architecture

### Daytona v2 migration

New provisioning uses the v2 platform API at `https://api.daytona.com`. Existing
legacy IDs still route to the v0 management and toolbox endpoints below; no
legacy sandbox is created by default. The v2 transport uses the authenticated
sandbox record's HTTPS proxy URL, verifies the Daytona hostname and path, and
follows no redirects. It polls v2 processes and log cursors, and treats image
capture/listing as the v2 equivalent of the legacy snapshot API.

The committed recovery binding is authoritative. On eligible legacy resume,
lookup imported buckets by exact `imported_from` ID under the pinned credential,
mount the old session prefix read-only and a separately created v2 bucket
read-write, verify and copy complete revisions, and restore the committed
revision. The host persists the new physical ID and binding together. Replaying
a failed create uses the same idempotency key; legacy compute retirement is
separate from the explicit logical deletion path, which purges recovery files.
Never write to or delete the imported legacy bucket during migration. The
archived-container import path verifies ownership and provenance and requires a
warning-free provider receipt; no force import or empty replacement when a
legacy backup is unavailable.

See the [v2 management OpenAPI](https://api.daytona.com/openapi.json) and
[toolbox OpenAPI](https://www.daytona.com/docs/toolbox-openapi.json). A compact
wire-contract manifest is checked against these public specs without
provisioning compute. Existing generated v0 clients remain for legacy resources.
Run the read-only `scripts/daytona-v2-inventory.py` with each authorized
default-project credential to inventory dormant imports and imported bucket
metadata before the provider cutoff. It does not read workspace contents or
launch compute; lazy migration remains the normal path on sandbox access.

### Legacy two-tier API (v0)

Daytona exposes two API layers:

1. **Management API** (`https://app.daytona.io/api`), sandbox lifecycle (create, start, stop, delete). Auth: `Bearer <api_key>`.
2. **Toolbox API** (`https://proxy.app.daytona.io/toolbox/{sandboxId}`), in-sandbox operations (exec, files). Auth: `Bearer <api_key>`.

```
┌────────────────────────────────────────────┐
│              Agent Session                  │
│                                             │
│  Tool Call (daytona_exec, etc.)             │
│         ↓                                   │
│  Load SandboxState from session KV store   │
│         ↓                                   │
│  ┌─────────────────────────────────────┐   │
│  │ DaytonaClient                       │   │
│  │  - Management API (lifecycle)       │   │
│  │  - Toolbox API (exec/files)         │   │
│  └─────────────────────────────────────┘   │
│         ↓                                   │
│  Return result to agent                    │
└────────────────────────────────────────────┘
```

### State Management

Per-sandbox state is stored in session **secrets** (encrypted at rest via AES-256-GCM envelope encryption):

- **Per-sandbox state**: secret name `daytona_sandbox:{sandbox_id}`, value is JSON-serialized `SandboxState`

### API Key Resolution

The Daytona API key is resolved via **user connection** for the `daytona` provider (Settings > Connections).
If not configured, a `ToolError` guides the user to set up in Settings.

### User Connection

Daytona registers as a `ConnectionProviderPlugin` (API-key type). Users configure their key in **Settings > Connections**:

1. User enters API key (from [Daytona Dashboard](https://app.daytona.com) > API Keys)
2. Key validated via `GET /sandbox` endpoint
3. Key encrypted and stored in `user_connections` table

This avoids entering the key in chat (see TM-AGENT-016).

## Data Model

### SandboxState (persisted per sandbox)

| Field | Type | Description |
|-------|------|-------------|
| `sandbox_id` | String | Daytona sandbox ID |
| `workspace_path` | String | Default workspace path in sandbox |
| `started_at` | String (ISO 8601) | When the sandbox was started |

### API Response Types

| Type | Fields | Source |
|------|--------|--------|
| `SandboxInfo` | `id`, `name?`, `state` | `POST /sandbox`, `GET /sandbox/{id}` |
| `ExecResult` | `stdout`, `stderr`, `result`, `exit_code` | Session exec logs + status APIs |

## API Integration

The legacy v0 client is generated at build time from Daytona's own OpenAPI specs,
vendored in [`openapi/daytona/`](../../openapi/daytona/): `api.json`
(Management API, served at `app.daytona.io/api-json`) and `toolbox.json`
(Toolbox API, served by the daemon in every sandbox at `/swagger/doc.json`,
converted from Swagger 2.0). [`operations.json`](../../openapi/daytona/operations.json)
lists the operations Everruns uses:

- `client`: generated into typed calls (`daytona::api`), used by `DaytonaClient`.
- `raw`: called without generated types: multipart upload, byte downloads
  (files, command logs) and the Computer Use endpoints.
- `agent`: described in the spec mounted at `/daytona/openapi.yaml` for
  `daytona_api_call`.

Generation is strict for request bodies (a renamed field fails the build) and
lenient for responses (no required fields, enums read as strings, every
property may be null), so a new sandbox state or an extra `null` does not
fail a call. Error responses are left out of the generated types; a non-2xx
reaches the tools as `"Daytona API error ({status}): {body}"` or
`"Sandbox API error ({status}): {body}"`.

Keeping current: the v2 contract check compares the used paths and wire fields against the public management and toolbox specifications. The vendored v0 copies remain for legacy compatibility and are exercised offline.

Paginated listings (`GET /sandbox`, `GET /snapshots`) are followed to the last
page.

## Tools

### daytona_create_sandbox

Creates a new sandbox. Optionally uploads files from session storage.

- **Parameters**:
  - `title`: string (optional), sandbox name
  - `size`: string (optional), sandbox size tier: `small` (1 vCPU, 1 GiB RAM, 10 GiB disk), `medium` (2 vCPU, 4 GiB RAM, 10 GiB disk), `large` (4 vCPU, 8 GiB RAM, 10 GiB disk). Default: `small`.
  - `snapshot`: string (optional), explicit Daytona snapshot name (advanced, overrides `size`)
  - `upload_files`: array (optional), `[{session_path, sandbox_path}]`
- **Naming**: Everruns appends a 6-character lowercase alphanumeric suffix before sending the sandbox name to Daytona, and retries once with a fresh suffix if Daytona reports a name conflict. This preserves the readable prefix while making concurrent creates statistically unique.
- **Returns**: `{ sandbox_id, name, requested_name, status, workspace_path }`
- **Resource mapping**: The `size` parameter maps to a pre-built Daytona snapshot with the appropriate resources. The Daytona REST API does not support per-sandbox resource overrides for snapshot-based creation (see [daytonaio/daytona#2296](https://github.com/daytonaio/daytona/issues/2296)), so we use tiered snapshots instead.

### daytona_exec

Executes a shell command in a sandbox with real-time output streaming.

- **Parameters**:
  - `sandbox_id`: string (required)
  - `command`: string (required), shell command
  - `cwd`: string (optional), working directory
  - `timeout`: integer (optional), timeout in ms (default: 300000)
- **Returns**: `{ stdout, stderr, exit_code, success, cwd?, sandbox_id, truncated?, total_lines?, hint?, full_output?, output_files? }`
- **Streaming**: Emits `tool.output.delta` events on the correct `stream` (`"stdout"` or `"stderr"`) as the command runs (polled every ~1s). The final tool result is the authoritative structured stdout/stderr snapshot.
- **Recovery**: If a command times out or the shared exec shell is detected as dead, Everruns resets the Daytona exec session before returning the error so the next command can recover cleanly.
- **Working directory and shell boundary**: When `cwd` is supplied, failure to enter it prevents the entire command, including later lines, from running. Shell syntax stays inside the per-call subshell; `exit` and trailing comments do not consume the persistent session shell.
- **Human representation**: Follows the shared exec-tool contract in `knowledge/execution/tool-execution.md`. Command text is primary; sandbox metadata is secondary.

### daytona_read_file

Read a file from sandbox filesystem.

- **Parameters**: `sandbox_id` (required), `path` (required)
- **Returns**: `{ path, content, encoding }`, `encoding` is `"text"` for UTF-8 text files or `"base64"` for binary files (auto-detected via null-byte heuristic)

### daytona_write_file

Write content to a file in sandbox.

- **Parameters**: `sandbox_id` (required), `path` (required), `content` (required)
- **Returns**: `{ path, success }`

### daytona_download_workspace

Downloads sandbox workspace to session file storage.

- **Parameters**:
  - `sandbox_id`: string (required)
  - `sandbox_path`: string (optional, default: workspace_path)
  - `session_path`: string (optional, default: `/workspace`)
- **Returns**: `{ files_downloaded, files_skipped, errors? }`

### daytona_list_snapshots

List available Daytona snapshots that can be used when creating sandboxes. Only returns active snapshots.

- **Parameters**: none
- **Returns**: `{ snapshots: [{name, state, cpu?, memory_gb?, disk_gb?, gpu?, size?, general?}], count }`
- **Usage**: Use the `name` field as the `snapshot` parameter in `daytona_create_sandbox`.

### daytona_list_sandboxes

Lists all sandboxes created in this session.

- **Parameters**: none
- **Returns**: `{ sandboxes: [{sandbox_id, started_at, workspace_path}], count }`

### daytona_manage_sandbox

Lifecycle management: stop or delete.

- **Parameters**:
  - `sandbox_id`: string (required)
  - `action`: `"stop" | "delete"` (required)
- **Returns**: `{ sandbox_id, action, success }`

### daytona_git_clone

Clone a git repository into a sandbox. Automatically uses the user's connected GitHub credentials for private repos.

- **Parameters**:
  - `sandbox_id`: string (required)
  - `repo_url`: string (required), supports `https://`, `git@`, or `user/repo` shorthand
  - `branch`: string (optional), branch to clone (defaults to default branch)
  - `path`: string (optional), destination inside sandbox (defaults to `/home/daytona/<owner>/<repo>`)
- **Returns**: `{ sandbox_id, repo_url, path, branch, commit, authenticated }`

**Implementation:** Runs `git clone` via the `exec` endpoint (`POST /process/execute`). For authenticated clones, the GitHub token is embedded in the HTTPS URL (`https://oauth2:<token>@<host>/...`) only when the URL host is on the trusted-host allowlist (see [GitHub Clone-Auth Host Allowlist](#github-clone-auth-host-allowlist)). Uses `--depth 1` for faster clones.

**Authentication flow:**
1. Lazily resolves GitHub token from user connections (`connection_resolver`)
2. Falls back to `GITHUB_TOKEN` session secret
3. If token found AND clone URL host is in the trusted-host allowlist: embeds `oauth2:<token>` in the clone URL
4. If token found but host not on the allowlist: clone proceeds without auth (no token leak to arbitrary hosts)
5. If no token: public repos only; private repos fail with hint to connect GitHub

### daytona_git_credentials

Configure git credentials in a sandbox so that all git operations (push, pull, fetch, rebase, etc.) work transparently via `daytona_exec`. Call once after creating a sandbox; call again to refresh if the token expires (~1 hour).

- **Parameters**:
  - `sandbox_id`: string (required)
- **Returns**: `{ sandbox_id, authenticated, provider, hint }`

**Implementation:** Writes a `git credential store` file (`/tmp/.git-credentials`) containing one `https://oauth2:<token>@<host>` entry per trusted host (see [GitHub Clone-Auth Host Allowlist](#github-clone-auth-host-allowlist)), then configures `git config --global credential.helper 'store --file=/tmp/.git-credentials'`. After this, any git command via `daytona_exec` authenticates automatically against every configured host.

**Authentication flow:** Same token resolution as `daytona_git_clone` (connection_resolver → GITHUB_TOKEN fallback). Fails with actionable error if no credentials found.

**Design:** Avoids per-verb tools (git_push, git_fetch, etc.). Instead, configures standard git credential store once, then agent uses `daytona_exec` for all git operations naturally. Token in `/tmp`, lost on sandbox stop, same trust boundary as sandbox exec access.

### daytona_api_call (opt-in)

Call any Daytona REST API endpoint directly. Enabled via capability config `enable_api_calling: true`.

- **Parameters**:
  - `method`: string (required), `GET`, `POST`, `PUT`, `PATCH`, or `DELETE`
  - `path`: string (required), API path. Management API: `/sandbox`, `/sandbox/{id}`, etc. Toolbox API: `/toolbox/{sandbox_id}/files`, `/toolbox/{sandbox_id}/process/execute`, etc.
  - `body`: object (optional), JSON request body for POST/PUT/PATCH
- **Returns**: Raw JSON response from the Daytona API
- **Headers**: Authentication (`Bearer <api_key>`) and `Content-Type` headers are injected automatically, callers do NOT specify headers.
- **Routing**: Paths starting with `/toolbox/{sandbox_id}/...` route to the Toolbox API proxy; all other paths route to the Management API.
- **Resource tracking**: `POST /sandbox` requests get `everruns.*` ownership labels auto-injected into the body (same labels as `daytona_create_sandbox`). Responses register sandbox state and leased-resource lease. `DELETE /sandbox/{id}` releases state and lease. Other endpoints do not track resources.
- **OpenAPI spec**: The Daytona OpenAPI spec is always mounted at `/daytona/openapi.yaml` in the session filesystem (regardless of `enable_api_calling`). The tool description references this path so agents can read it to discover endpoints.

**Opt-in mechanism:** The `daytona_api_call` tool is only included when the capability config JSON has `enable_api_calling: true`. This is set per-agent in the harness capability configuration. When enabled, the system prompt also adds a section about direct API access.

### GitHub Clone-Auth Host Allowlist

To prevent the GitHub token from leaking to arbitrary hosts that contain the substring `github`, both `daytona_git_clone` and `daytona_git_credentials` gate token injection through a strict trusted-host allowlist:

- **Default:** `["github.com"]`. Public-SaaS deployments require no configuration.
- **Operator extension:** Set `EVERRUNS_DAYTONA_GITHUB_TRUSTED_HOSTS` (comma-separated) to add Enterprise hosts. Examples:
  - `EVERRUNS_DAYTONA_GITHUB_TRUSTED_HOSTS=github.acme.com`
  - `EVERRUNS_DAYTONA_GITHUB_TRUSTED_HOSTS=github.acme.com,git.internal.corp`
- **Matching rules:**
  - Case-insensitive exact match against the URL host (with optional `:port` stripped).
  - **No** suffix or wildcard match. To allow `github.acme.com`, list it explicitly. `*.acme.com` patterns are deliberately not supported, they would re-introduce the lookalike-host attack class.
  - The default `github.com` is always present, even if the env var lists other hosts. A misconfigured env var cannot silently disable public-GitHub auth.
- **Validation:** Entries containing `/`, `@`, whitespace, or `..` are rejected with a `tracing::warn!` and the rest of the list is honored. This protects against operator misconfig embedding a credential, scheme, or path-traversal target into the env var.
- **Credentials helper:** `daytona_git_credentials` writes one `https://oauth2:<token>@<host>` entry per trusted host so all configured GitHub servers authenticate transparently.

The trust-boundary decision and rationale are documented at the top of `crates/integrations/src/daytona/tools.rs`. See `TM-DAYTONA-008` in `knowledge/security/threat-model.md` for the threat analysis.

## Security

- **API Key**: Stored in user connections (Settings > Connections), encrypted at rest (TM-DAYTONA-004)
- **Single auth token**: Both Management and Toolbox APIs use the same Bearer token
- **Sandbox Isolation**: Each sandbox is an isolated environment (TM-DAYTONA-005)
- **Multi-tenancy**: Sandboxes scoped to session via secret name prefixes
- **Git credentials**: Short-lived GitHub token written to `/tmp/.git-credentials`; lost on sandbox stop; same trust boundary as exec access (TM-DAYTONA-001)
- **Token expiry**: GitHub App installation tokens expire in ~1 hour; agent must call `daytona_git_credentials` again to refresh (TM-DAYTONA-002)
- **Clone-auth host allowlist**: GitHub token injected only into URLs whose host is on the operator-configured allowlist; default `["github.com"]`, extended via `EVERRUNS_DAYTONA_GITHUB_TRUSTED_HOSTS` (TM-DAYTONA-008)
- **Outbound network**: Daytona enforces the sandbox template's `containment.network` (server-written as `provider_config.network`) narrowed by the session network access list, through `networkBlockAll` / `domainAllowList` / `networkAllowList` on create and `updateNetworkSettings` on resume; tool-created and desktop sandboxes get the session list. Open rules send nothing, restricted rules fail closed. See `network.rs` (TM-DAYTONA-015)

See [threat-model.md](../../../../knowledge/security/threat-model.md#16-daytona-cloud-sandbox-tm-daytona) for full threat analysis.

## Error Handling

| Scenario | Result Type | Message |
|----------|-------------|---------|
| Missing required param | `ToolError` | "Missing required parameter: {name}" |
| Sandbox not found | `ToolError` | "Sandbox '{id}' not found. Create one first with daytona_create_sandbox." |
| API key not configured | `ToolError` | "Daytona API key not configured." |
| HTTP 4xx | `ToolError` | "Daytona API error ({status}): {body}" |
| No context | `ToolError` | "{tool_name} requires context." |

## Design Decisions

### Sandbox metadata labels (required)

All sandboxes **must** include Daytona `labels` at creation time for audit, dashboard visibility, and orphan cleanup. Labels are `Record<string, string>` key-value pairs stored on the Daytona side.

Required labels:

| Label key | Value | Source |
|-----------|-------|--------|
| `everruns` | `"true"` | Static, identifies Everruns-owned sandboxes |
| `everruns.session_id` | Session ID | `context.session_id` |
| `everruns.harness_id` | Harness ID | `session.harness_id` |
| `everruns.org_id` | Organization ID | `session.organization_id` |
| `everruns.agent_id` | Agent ID (if set) | `session.agent_id` |

This enables:
- Filtering sandboxes by org/agent/session in the Daytona dashboard
- Automated cleanup of orphaned sandboxes via label queries
- Audit trail linking sandboxes back to their Everruns origin

Any new sandbox integration (Daytona or otherwise) must attach equivalent ownership metadata.

### Streaming exec via background process + file polling

Daytona's `POST /process/execute` is synchronous (blocks until done). To provide real-time output, `daytona_exec` writes the user command to a temp script file (avoiding shell quoting issues), then runs it in a background shell process that writes stdout+stderr to a temp file. The client polls the output file at ~1s intervals via `tail -c +N`, emitting each new chunk as a `tool.output.delta` event. On completion (detected via a separate exit-code marker file), the full output is read and returned as the authoritative tool result. Temp files (script, output, exit marker) are cleaned up after each execution.

During exec, a background heartbeat task calls `touch_sandbox_lease` every 3 minutes (`LEASE_HEARTBEAT_INTERVAL`) to renew Everruns' leased-resource record for the sandbox. This prevents Everruns' leased-resource cleanup from reclaiming the sandbox during long-running commands (e.g. Rust compilation taking 20+ minutes). The heartbeat is cancelled when the exec completes.

### Shell profile sourcing in exec

Daytona sessions use a bare (non-login) shell. Unlike E2B, which spawns `bash -l -c` per command and gets automatic profile sourcing, Daytona's persistent session never sources login profiles. Tools installed mid-session (e.g. `rustup` writing `~/.cargo/env`, `nvm` writing `~/.nvm/nvm.sh`) aren't visible in `PATH` on subsequent commands.

Three fixes were considered:

1. **Source on session creation**: Only runs once; installs after session creation still broken. Rejected.
2. **Wrap every command with preamble**: Sources `~/.profile`, `~/.cargo/env`, `~/.nvm/nvm.sh` before each command. ~2ms overhead, handles mid-session installs. **Chosen.** Deliberately excludes `~/.bashrc`, most distros guard it with an interactive-mode check (`case $-`) that returns early in non-interactive exec contexts.
3. **Login shell for session**: Depends on Daytona API support; same limitation as (1) for mid-session installs. Rejected.

The preamble redirects both stdout and stderr to `/dev/null` on each source to suppress noise (motd, banners, etc.). The loop variable (`__f`) is `unset` after sourcing to avoid polluting the command's environment.

### Configurable auto-stop

`daytona_create_sandbox` accepts an optional `auto_stop_minutes` parameter (1–60, default: 5). Agents running long builds can request a longer inactivity window at sandbox creation time.

### Simpler state model

Daytona uses a single API key for both management and toolbox APIs. No per-sandbox pitcher/preview tokens needed. SandboxState only stores `sandbox_id`, `workspace_path`, and `started_at`.

### File operations via Toolbox API

Files are managed through the Toolbox API proxy (`proxy.app.daytona.io`). Upload uses multipart/form-data, download returns raw bytes.

### Git credentials via credential store file

Git credentials for push/pull/fetch are configured by writing a `git credential store` file (`/tmp/.git-credentials`) inside the sandbox. This is the same mechanism used by CI systems (GitHub Actions, etc.).

**Considered and dismissed: per-verb git tools.** Creating `daytona_git_push`, `daytona_git_fetch`, `daytona_git_pull`, etc. would duplicate `daytona_exec` with credential injection. Doesn't scale, every new git operation needs a new tool.

**Considered and dismissed: magic git detection in `daytona_exec`.** Auto-detecting git commands and injecting credentials transparently. Fragile heuristic, surprising behavior, hard to debug.

**Future improvement: API-proxied credential helper.** Instead of writing a token file, configure git in the sandbox to call back to an Everruns API endpoint (e.g. `GET /api/sessions/{id}/git-credential`) that mints a fresh token on each request. Benefits: no token on disk, always fresh (no expiry), multi-provider (GitHub/GitLab) via query param, per-session ACLs. Deferred because the credential store approach is simpler, works now, and the sandbox is already an isolated trust boundary.

### Opt-in direct API calling

The `daytona_api_call` tool is opt-in via capability config (`enable_api_calling: true`) rather than always-on. This keeps the default tool surface small and focused (dedicated tools handle 95% of use cases). Direct API access is a power-user escape hatch for endpoints not covered by dedicated tools (labels, ports, search, replace, git status).

**Why capability config (not a separate capability):** API calling reuses the same Daytona API key, client, and resource tracking. A separate capability would duplicate connection resolution and state management. `tools_with_config` is the established pattern (see `WebFetchCapability`).

**OpenAPI spec mount:** The spec is always mounted at `/daytona/openapi.yaml` (regardless of config) to avoid needing a `mounts_with_config` mechanism that doesn't exist yet. The spec file is inert documentation, mounting it has zero cost when the tool isn't enabled.

**No header control:** The tool does not accept a `headers` parameter. Authentication and content-type are controlled internally to prevent credential leakage or header injection.

**Label injection at create time:** `POST /sandbox` requests get `everruns.*` labels injected into the body before sending. Daytona's `PUT /sandbox/{id}/labels` API does not reliably update labels post-creation (verified against live API 2026-04), so create-time injection is the only reliable approach. This matches the labels set by `daytona_create_sandbox`.

## Crate Structure

`crates/integrations/src/daytona/` → `everruns-integrations`

External integration crate. It publishes plugin consts and is named in
`everruns-capabilities::integrations_catalog`.

**Catalog entry required**: `everruns-capabilities::integrations_catalog` must carry a `CatalogEntry` for
this crate, otherwise its capabilities and connectors never register.
`scripts/lib/check-integration-catalog.sh` enforces this. See
[architecture.md](../../../../knowledge/foundations/architecture.md#hosted-integration-composition).

| File | Purpose |
|------|---------|
| `src/lib.rs` | Plugin registration, constants, `DaytonaCapability` impl |
| `src/client.rs` | `DaytonaClient` HTTP client (management + toolbox APIs), URL encoding |
| `src/connection.rs` | `DaytonaConnectionProvider`, API-key connection plugin |
| `src/openapi_spec.rs` | Embedded Daytona OpenAPI spec (YAML) for session filesystem mount |
| `src/state.rs` | API types (`SandboxInfo`, `ExecResult`, `SandboxState`), session state helpers |
| `src/tools.rs` | 11 tool implementations (`DaytonaCreateSandboxTool`, `DaytonaApiCallTool`, etc.) |
| `tests/plugin_registration.rs` | Integration tests for the published plugin consts |
| `tests/tool_integration.rs` | Integration tests: tool execution + wiremock Daytona API |
| `tests/live_api_test.rs` | Live API integration tests (feature-gated: `daytona-live-tests`; fail-closed on missing `DAYTONA_API_KEY`, see `knowledge/integrations/integrations.md`) |

Change-scoped CI keeps Daytona live coverage off `pull_request`: `.github/workflows/ci.yml` runs this job only on pushes to `main` when `crates/integrations/src/daytona/**` changes. The weekly/on-demand backstop in `.github/workflows/integration-live-sweep.yml` reruns the same live test without path filters so shared regressions in crates, harness code, or dependencies still surface.

## Capability Registration

- **ID**: `daytona`
- **Name**: `Daytona`
- **Status**: Available
- **Icon**: `cloud`
- **Category**: `Execution`
- **Dependencies**: `["session_storage"]`

## Sandbox desktop

A Session Sandbox created with `target.options.desktop` uses Daytona's default
image (size and snapshot are rejected), and
`DaytonaSessionSandboxProvider::open_desktop` drives it for the
`sandbox_desktop` capability. See `computer.rs` and
`knowledge/execution/computer-use.md`.

- **Display**: sized at create time by `VNC_RESOLUTION`; started through
  `/computeruse/start` once the sandbox runs (create and resume), with
  `DISPLAY=:0` in the sandbox environment, so a GUI program the agent starts
  from the shell opens on it.
- **Actions**: one JSON request per input to `/computeruse/mouse/*` and
  `/computeruse/keyboard/*`; no `exec`, no shell.
- **Frames**: `/computeruse/screenshot`, PNG checked against the display size.

## Seeded Agent: Daytona Coder

A pre-configured seed agent (`Daytona Coder`) demonstrates the capability:
- **Capabilities**: `daytona`, `session_storage`, `session_file_system`
- **Dev-only**: false
