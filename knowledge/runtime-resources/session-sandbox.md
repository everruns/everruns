---
type: Specification
title: "Managed Sandbox Runtime"
description: "Provider-neutral managed Sandbox capability, workspace durability, and recovery lifecycle."
tags:
  - everruns
  - runtime-resources
---
# Managed Sandbox Runtime

`session_sandbox` is the internal runtime capability for a managed, session-owned
Sandbox. Sandbox Templates are the reusable product configuration surface.

## Goal

Provide one sandbox per session with a provider-neutral tool surface and
server-managed lifecycle:

- auto-start on session creation
- pause after session idle timeout
- resume on next sandbox tool use
- replacement and workspace restore when the physical provider sandbox is lost
- optional one-time init commands
- provider pluggability (Daytona and Kubernetes)

Sandbox Templates are available without a separate feature flag.
PostgreSQL deployments must configure `SECRETS_ENCRYPTION_KEY` so lifecycle
state and provider connections can be resolved; the canonical local startup
supplies its stable development key. Daytona execution also requires an
organization or user Daytona connection.

## Capability

Capability id: `session_sandbox`

New sessions receive this configuration from their resolved Sandbox Template.
Direct capability configuration remains supported for existing data:

```json
{
  "ref": "session_sandbox",
  "config": {
    "provider": "daytona",
    "credential": { "source": "organization", "connection_id": "..." },
    "auto_start": true,
    "idle_pause_after_seconds": 180,
    "provider_config": {
      "size": "small",
      "workspace_path": "/home/daytona/workspace",
      "recovery": {
        "enabled": true,
        "volume_name": "everruns-recovery",
        "retained_revisions": 10
      }
    },
    "init": {
      "commands": ["echo ready"]
    }
  }
}
```

### Config contract

See `crates/capabilities/src/session_sandbox.rs` for the full type definitions.

- `provider`: required provider id
- `credential`: explicit source (`session_user`, `agent`, `organization`, or
  `none`). Managed providers require a source. Organization sources name one
  exact Provider Account; session creation resolves and pins its hidden virtual
  user owner. No source falls back to another identity or account.
- `auto_start`: best-effort sandbox start on session creation
- `idle_pause_after_seconds`: delay before auto-pause after `session.idled`
- `provider_config`: provider-specific non-secret config
- `init.commands`: one-time commands executed after first successful create

Daytona recovery configuration also accepts `volume_id` to use a
pre-provisioned volume and `mount_path` to override
`/mnt/everruns-recovery`. When `volume_id` is absent, Everruns gets or creates
the configured shared volume by name.

## Tool surface

Stable model-facing tools exposed by every primary Sandbox target:

- `bash`
- `read_file`
- `write_file`
- `edit_file`
- `glob`
- `grep`

The Session owns at most one logical primary Sandbox, and provider selection
comes from its pinned Sandbox Template spec. Lifecycle is automatic and
available through the control-plane Sandbox API rather than model-facing
create/list/status tools.

## Architecture

### Platform

`crates/contracts/src/session_sandbox.rs` owns the neutral configuration,
provider interface, response values and provider registration.
`crates/capabilities/src/session_sandbox.rs` owns lifecycle orchestration and
state persistence through the runtime store interface. Hosted deployments keep
logical Sandbox and physical instance rows in server-owned PostgreSQL storage.

`crates/capabilities/src/capabilities/session_sandbox.rs` exposes the capability;
`environment_tools.rs` implements the stable tool vocabulary. Tool execution
resolves the configured provider and delegates through the trait. After a
completed shell or file mutation, the provider checkpoint is persisted before
the tool result is returned to the runtime.

Initial session files are copied into a newly created managed workspace exactly
once before the first tool call. The managed target removes the inherited VFS
file and Bashkit shell capabilities, so every tool sees the same `/workspace`.

### Fleet availability

The fleet distinguishes disposable compute availability from workspace durability.
A fresh provider observation that an idle session has a recoverable workspace
shows as informational, outside live compute and attention totals. A recovery
volume without a committed checkpoint is not evidence of a saved workspace.
Missing instances during active sessions and unavailable or unknown recovery
remain actionable. Provider observations do not rewrite runtime loss history or
start replacements; the next sandbox tool call follows the existing recovery path.
See [fleet projection](../../crates/server/src/storage/backend/sandbox_fleet.rs)
and [provider status sync tests](../../crates/server/src/background/sandbox_status_sync/tests.rs).

### Connection ownership

All scopes use `actor_connections`; there is no second secret system.
The product exposes the same connector catalog and validation forms at three
ownership levels:

- **My connections** belong to an end-user Virtual User.
- **Agent connections** belong to the Agent's service Virtual User.
- **Provider Accounts** belong to a hidden organization Virtual User and are
  managed by organization admins under Sandboxes.

A Session resolves its Sandbox Template credential rule once. Its immutable
Sandbox snapshot carries only the source, exact Virtual User id, and, for an
organization account, exact connection id. Provider operations decrypt on
demand. Cleanup leases retain the same non-secret ids, so a replacement or
cleanup cannot silently switch to another account for that provider.

### Integrations

Provider implementations live in integration crates and register with:

`everruns_contracts::SessionSandboxProviderPlugin`

Daytona's implementation lives in:

`crates/integrations/src/daytona/session_sandbox_provider.rs`

### Provider retirement

Before upgrading an installation that offered Boxd, E2B or Modal, run
[`scripts/sandbox-provider-usage.sql`](../../scripts/sandbox-provider-usage.sql)
on a read replica with organization-wide visibility. Investigate each nonzero
count, including inactive configurations. Inspect pinned revisions and existing
sessions separately. Reconcile the actual provider inventory, export required
files and terminate old machines and secrets with the old release or the
provider console. The new release cannot resume, scan or clean up those
machines. Select Daytona or Kubernetes explicitly for replacement templates.
Keep historical pricing records and reserved secret prefixes intact.

### Daytona recovery

Daytona exec gates an entire shell program on a successful requested working
directory change. Newlines and trailing comments remain inside a per-call
subshell, so they cannot make a failed `cd` appear successful or consume the
persistent session shell.

The coding harness keeps the live worktree on Daytona's writable local filesystem at
`/home/daytona/workspace`. A Daytona Volume is mounted separately at
`/mnt/everruns-recovery`; it is a recovery journal, not the live worktree.

Everruns uses one shared volume per Daytona connection and isolates each
logical sandbox with `sessions/<session_id>` as the Daytona volume subpath.
The stable binding is stored in provider state:

- volume id and name
- mount path and session subpath
- retained revision count
- authoritative completed revision

Each completed mutating operation creates an immutable `tar.gz` workspace
revision plus SHA-256 checksum and completion marker. Rebuildable caches
(`node_modules`, `target`, `.venv`, and `.cache`) are excluded. The default
retention is the newest ten revisions.

If Daytona returns `404` for the physical sandbox, its observed status becomes
`lost`. The next operation creates a new Daytona sandbox with the persisted
volume id and subpath, verifies and restores the persisted revision into the
local worktree, updates the disposable provider id, and continues the same
session. Processes, memory, and interrupted commands are not restored.

The runtime emits `sandbox.instance_lost` before replacement and
`sandbox.recovered` after the new generation is persisted. Their payloads
contain only non-secret logical/provider/incarnation identifiers and explicitly
report `process_state_lost: true`.

Explicit logical deletion clears the isolated recovery subpath before deleting
the physical sandbox. If the physical sandbox was already lost, Everruns mounts
the subpath on a temporary replacement, clears it, and then deletes that
replacement.

The persisted revision pointer, rather than the volume's convenience `HEAD`
file, selects recovery state. This prevents a completely written but
unpersisted revision from being selected after control-plane failure.

The first-class `sandboxes` and `sandbox_checkpoints` records the sandbox
abstraction describes now exist (migration 121, EVE-870). Each upload is
recorded as an unattached checkpoint before the pointer is written and attached
after, so a crash mid-sequence leaves a collectable orphan rather than an
authoritative pointer to a revision no committed turn produced. Attaching is
fenced on the sandbox generation, so a replaced sandbox cannot have its pointer
advanced by an in-flight upload.

Recovery reconciles `sandboxes.current_checkpoint_id` against
`durable_tool_results` before resume. A checkpoint produced by a tool call that
never settled is detached and the provider recovery pointer is rewound to the
previous committed revision. This closes the crash window without reopening the
frozen core transaction boundary.

Hosted PostgreSQL deployments persist the current physical incarnation in
`sandbox_instances` and point to it from the durable logical `sandboxes` row.
Replacing a missing provider resource increments the logical generation and
retires the former incarnation. Every subsequent state write and delete carries
that generation; a late response from the retired provider resource is rejected
instead of becoming current again. Existing encrypted `session_sandbox` records
are adopted lazily and removed after the first successful database write.

### Server lifecycle

Server-side orchestration lives in:

`crates/server/src/domains/session_sandbox/service.rs`

Responsibilities:

- resolve effective `session_sandbox` config from harness + agent + session
- best-effort auto-start after session creation
- cancel idle pause on `session.activated`
- schedule idle pause on `session.idled`

The idle timer is in-process, so a restart or a failed pause can lose it. A
cluster-once sweep (`crates/server/src/background/sandbox_idle_sweep.rs`, every
minute) is the backstop: it pauses any managed Sandbox still running one sweep
period past its idle limit while its session is not running a turn, and skips
`keep_running` lifecycles. Daytona management calls (create, start, stop,
delete, status) time out after two minutes, so a call Daytona never answers
fails instead of holding its caller.

### Nothing waits without a limit

A sandbox call always ends: it finishes, fails, or times out. This matters most
right after a lost sandbox is replaced, when a provider's proxy can accept a
request and leave it unanswered (Daytona, 2026-12-28: a short command and its
turn hung for 86 minutes; nothing took the turn over, since an executor keeps
renewing its claim on a turn it still runs).

- Every request into a sandbox has its own limit. Downloads and command logs are
  limited by silence rather than total time, so large files still stream. A
  command therefore ends close to its own timeout even when a poll for its
  output is never answered; one unanswered poll does not fail the command.
- Making a sandbox ready (start, replace, mount, init) has one overall limit
  that also releases the session's lifecycle lock, so a later call can try
  again. It is the backstop for a provider that does not limit its own calls.
- A task that renews a lease during a command ends with the command, also when
  the command is cancelled.

A data plane session reads as running while its shard says it is at work. The
stored status only moves when a turn ends, so it is what session lists show and
the fallback when the shard does not answer.

## State and cleanup

Hosted managed-Sandbox state is queryable product state in `sandboxes`,
`sandbox_instances`, and `sandbox_checkpoints`. The Daytona sandbox id belongs
to a disposable incarnation and may change after recovery.

### Following the agent

A session's primary Sandbox is pinned at create, but it is not pinned for
life against its agent (owner, 2026-12-18). When the agent drops its Sandbox
or moves to another harness, the sessions already running it follow from
their next turn: the dropped Sandbox is released (`sandboxes.released_at`,
the row kept, the provider box reclaimed by its lease) and the session's
harness moves to the agent's. A session that chose its own harness or
Sandbox at create (`sessions.own_setup`) keeps them; one older than that
record is judged once from the agent revision it started on. A Sandbox the
agent changed to another one is kept, since the session's files live there.
Older sessions catch up with `everruns-server dataplane follow-agents <org>`.
See [`data_plane/follow.rs`](../../crates/server/src/domains/data_plane/follow.rs).

### Fleet view and history

The Sandboxes page (`/sandboxes`, `GET /v1/platform/sandboxes[/stats|/timeline|/{id}]`,
[`domains/sandboxes`](../../crates/server/src/domains/sandboxes/commands.rs))
lists every logical Sandbox in an organization across providers, on the
first of its tabs; Templates (`/sandboxes/templates`) and provider accounts
(`/sandboxes/accounts`, admins) are the others. It reads three things the
hosted store keeps:

- `sandboxes` rows outlive their Session. Deleting a Session marks its
  Sandboxes deleted and keeps the Session title and Agent, so deleted compute
  stays explainable. Deleted rows are never purged:
  the provider sandbox is disposable, the record is permanent; the UI hides
  deleted Sandboxes by default instead.
- `sandbox_state_transitions` is an append-only log written by a database
  trigger on every `observed_state` or `generation` change, so running time,
  pauses and rebuilds can be drawn without each writer remembering to log.
  A data plane's sandbox never changes state here: the `sandbox_lifecycle` view
  adds its runs from the mirrored leases, and every running-time read uses it.
- "Needs attention" reasons (lost, failed, init commands failed, running with
  no activity for an hour, provider cleanup failed) are computed in the fleet
  query, so they filter and page like any other column.

Provider status is refreshed automatically by a bounded cluster-once background
job ([status sync](../../crates/server/src/background/sandbox_status_sync/mod.rs)).
Each managed primary Sandbox becomes eligible for another check after five
minutes. Checks use its pinned specification and credential, reading the current
instance from its owning runtime, including shards. They update the fleet's
observation without starting compute, changing runtime state, or advancing the
activity clock. Unreachable providers retain their recorded state and wait for
the next check. Concurrent lifecycle writes invalidate an in-flight observation.
Large fleets are checked in batches, with the oldest check first.

An idle running row shows **Last recorded running**. Organization admins can
check the provider's current state in the detail drawer. The fleet list reads
stored records and makes no provider requests.

In-process targets (virtual filesystem, host) have no provider resource and
are hidden unless `include_in_process` is set. The fleet is read-only;
pause, resume and delete go through the Session's Sandbox endpoint.

Framework, remote, and in-memory hosts that do not install the hosted state
store continue to use the encrypted `session_sandbox` secret as a compatibility
fallback. That fallback is not the hosted control-plane authority.

Provider-owned remote resources should also register leased resources so the
session resource registry and cleanup infrastructure can see them. Daytona does
this through the existing leased-resource store.

### Causes and diagnosis

`sandbox_state_transitions` records what state a Sandbox was in, not who moved
it or why, and a decision to do nothing leaves no row. `sandbox_events`
([`storage/backend/sandbox_events.rs`](../../crates/server/src/storage/backend/sandbox_events.rs))
holds those causes: the idle timer, the idle sweep, the retention sweep and a
person through the API record each pause, resume and delete, each failure, and
each decision not to act (session running a turn, idle pause off). Decisions:

- The actor writes the event, not a trigger, because only the actor knows why.
- A `skipped` event is written only when it differs from the Sandbox's latest
  event, so a sweep that looks at the same Sandbox every minute writes one row.
- Free text is secret-scrubbed before insert; recording never fails the action.

`sandboxes diagnose <id>`
([`domains/sandboxes/diagnose`](../../crates/server/src/domains/sandboxes/diagnose/mod.rs))
is the read an operator or Platform Chat runs first. It joins the record, the
pinned lifecycle turned into deadlines (`pause_due_at`, `sweep_pause_at`,
`stale_turn_pause_at`, `delete_due_at`, also on `sandboxes get`), recent events,
the session's queued and running work, orphan-scan sightings and, for org
admins, the provider's own view, and returns ordered findings with a fix each.
Findings are pure functions of those inputs so they test without a database.

The provider's view comes from `SessionSandboxProvider::describe_by_id`
(Daytona and Kubernetes), also exposed as
`sandboxes provider get` (org admins). It is built from an allowlist: provider
records carry the agent's environment, egress proxy URLs with credentials and
access tokens, and none of them is copied. Error text is scrubbed again. Its
most useful fields are provider-side auto-stop and last activity, which explain
a provider stopping a Sandbox before the Everruns idle limit.

Data plane v2 sessions keep managed Sandbox state in their shard. The control
plane's idle sweep uses the activity timestamp from the shard's session summary
to pick candidates and records the outcome for that activity and Sandbox
generation. The summary moves only when a turn ends, so before pausing the sweep
asks the shard whether the session is at work (a running turn, a detached call,
owed input) and when it last recorded an event. A session at work keeps its
Sandbox until six hours pass without an event; a shard that does not answer is a
failed attempt. It retries a failed pause after five minutes. A pause and a
resume in place both keep the record of the mounted workspace, so the next call
mounts the session's files again. A box gone after its v2 session went idle
shows as recoverable, not lost: the shard holds the workspace and the next call
rebuilds the box. Diagnosis uses the current shard's provider
resource ID for the primary Sandbox and reads work through the shard gateway
(`sandbox` read).

### Orphaned sandbox scan

Records can still lose a provider sandbox (a create whose state save failed, a
delete that never reached the provider). An hourly cluster-once job
([`sandbox_orphan_scan.rs`](../../crates/server/src/background/sandbox_orphan_scan.rs))
asks Daytona directly, by provider-side label, for sandboxes
Everruns created, and cleans up the ones no live `sandbox_instances` row tracks.

- Managed creates carry `everruns.managed=true` on top of the common
  `everruns`, `everruns.session_id` and `everruns.org_id` labels. Tool-created
  sandboxes lack the managed label, so the scan never touches them. The
  logical Sandbox id is not stamped: it is assigned after the provider create
  returns, and the session id already identifies it.
- Credentials are the accounts managed Sandboxes pinned in
  `profile_snapshot.target.credential`; targets with a custom `api_base` are
  skipped. The job is off without an encryption key.
- A candidate younger than 30 minutes, or still owned by an unreleased lease,
  is left alone. The first sighting stops it and is recorded in `sandbox_orphan_sightings`; a sighting 24 hours
  later deletes it. At most 20 provider actions per run.

## Non-goals

- more than one implicit primary Sandbox per Session; explicitly addressed
  resource Sandbox fleets are a separate capability
- durable distributed idle scheduling in the first experimental version
