---
type: Specification
title: "Domain Modules"
description: "Domain modules: Command trait, feature-oriented structure, MCP catalog generation."
tags:
  - everruns
  - foundations
---
# Domain Modules

## Purpose

Domain modules own user-facing operations, validation, authorization policy,
business rules, and shared persistence helpers for one feature. HTTP, MCP,
gRPC, and platform callers converge on the same command path so behavior and
policy cannot drift by protocol.

Before this pattern, one operation was often split across an HTTP handler,
service, MCP catalog entry, and bespoke dispatcher. Domain commands make the
operation the unit of reuse and registration.

## Sources of truth

- [`crates/server/src/domains/common/mod.rs`](../../crates/server/src/domains/common/mod.rs)
  owns command traits, metadata, context, errors, policy enforcement,
  instrumentation, schema helpers, and generic dispatch.
- [`crates/server/src/domains/`](../../crates/server/src/domains) contains the
  current domain inventory and concrete command patterns.
- [`crates/server/src/api/dispatch.rs`](../../crates/server/src/api/dispatch.rs)
  owns the HTTP adapter chokepoint.
- [`crates/server/src/services/command_catalog/catalog.rs`](../../crates/server/src/services/command_catalog/catalog.rs)
  owns scripted-tool schema adaptation and safe dispatch error formatting.
- [`crates/server/src/worker_link/platform_command_surface.rs`](../../crates/server/src/worker_link/platform_command_surface.rs)
  owns transport-neutral catalog discovery and bounded `query`/`execute`
  behavior shared by MCP and the built-in `platform` capability.
- [`crates/internal-protocol/proto/`](../../crates/internal-protocol/proto) owns
  exact gRPC messages.
- [`crates/server/tests/domain/command_policy_enforcement_test.rs`](../../crates/server/tests/domain/command_policy_enforcement_test.rs)
  verifies policy coverage from command inventory.

Do not copy the command trait, context fields, error enum, registry descriptor,
or current domain list into this spec. Their definitions and exhaustive tests
are more reliable than a second inventory.

## Module ownership

A user-facing domain normally separates:

- commands: public operations, validation, policy, and orchestration;
- queries: reusable persistence helpers without caller policy;
- types: request, response, and domain-owned storage shapes;
- optional service or runner modules for substantial internal orchestration
  shared by several commands.

This is a responsibility boundary, not a mandatory file template. A small
domain may use fewer files. Internal-only orchestration can live under the
owning domain without manufacturing a public command.

Code belongs in a global `services` module only when no single domain naturally
owns it and it is genuinely cross-cutting infrastructure, registry behavior, or
an external integration boundary. A command reaching into an unrelated global
service for feature logic is a design smell.

Event listeners follow the same rule: one a domain owns lives with it, and the
crate-root `listeners` module holds only those reacting across domains.

Dependencies point down: `domains`, `storage`, `services`, `records`, and
`listeners` never import the HTTP layer (`api`). A shape both sides need, such
as a request DTO a domain service consumes, the error body, or pagination, is
defined in the lower layer and re-exported from the `api` module, so OpenAPI
schema names, wire shapes, and downstream `everruns_server::api::*` paths do not
change.
`scripts/lib/check-server-api-layering.sh` enforces this in pre-push and CI.

The server's module tree is its folder tree: a module with children is a folder
with `mod.rs` (never `foo.rs` beside `foo/`), and no module uses a path attribute,
so tests are a `tests.rs` child rather than a `foo_tests.rs` sibling.
`scripts/lib/check-server-module-layout.sh` enforces this in pre-push and CI.

## Command contract

A command defines:

- serializable input and output;
- stable catalog metadata;
- input and output schema discovery;
- whether it is read-only;
- optional positional shorthand for scripted MCP use;
- the permission policy;
- execution against shared caller context.

The exact methods and defaults live on `Command` and `CommandSchema` in
`domains/common/mod.rs`.

### One enforcement point

`Command::run` is the public entry point. It evaluates policy using the active
permission resolver, adds protocol-independent tracing and metrics, and then
executes the operation.

HTTP adapters, generated MCP dispatch, gRPC command transport, and platform
capabilities must call `run` or a helper that calls it. They must not call
`execute` directly. Direct execution is reserved for composition inside an
already-authorized command, where re-running policy would be redundant and the
caller remains within the same operation boundary.

Every non-read-only mutation declares policy. Inventory-based tests enforce
coverage. A new caller that appears to require bypassing `run` should become a
separate explicitly authorized command instead.

### Context

Command context carries authenticated caller/organization identity, the active
permission resolver, storage, feature flags, and cross-cutting facilities
needed by domain orchestration. The exact dependency set changes as domains
evolve and is intentionally not listed here.

Context construction is centralized. REST modules share one `ApiState`
([`api/state.rs`](../../crates/server/src/api/state.rs)) built once at startup
from the same services the MCP endpoint uses, so a command sees the same
context whichever transport calls it. Modules still on their own state are
being moved onto it. Tests use the supported minimal test constructor rather
than assembling partial production context.

Domain-specific algorithms remain in their domain; adding every helper as a
context field would recreate the old service layer.

### Metadata and schema

Static metadata drives MCP and gRPC discovery and contributes protocol
instrumentation. The registered command name is the stable operation identity.
HTTP method and path metadata describe the corresponding adapter but do not
replace the OpenAPI handler annotation.

Input schema is derived from the command type. Commands should declare useful
output schema and shape when callers need to script the result. Generic
discovery must always return a valid schema, even while a domain is being
migrated.

The source registry is authoritative for current commands. Do not maintain a
parallel catalog.

The `/mcp` endpoint and `platform` capability are adapters over the same command
surface. MCP may accept an organization selector because it is a stateless
external protocol. The capability must not: its organization and caller are
re-established from the active session by the server.

## Errors

Domain errors are protocol-independent and may include a stable code, allowed
recovery actions, and retry guidance. The exact error variants and exhaustive
lower-snake-case kind mapping live in `domains/common/mod.rs`.

HTTP maps errors to RFC 9457 Problem Details and carries safe extensions. MCP
currently emits a stable textual kind plus message for bashkit compatibility.
Internal errors are logged with diagnostic detail but must be redacted before
an untrusted transport response.

Adding an error kind requires updating every exhaustive transport and metric
mapping plus their tests. A copied variant table in this spec would hide that
compiler-enforced work, so it is deliberately omitted.

Classify caller mistakes with typed domain errors. String-pattern
decision exists only for older paths and should not grow when a typed
boundary is available.

## Inventory and dispatch

Commands self-register through inventory. Registration provides metadata,
schemas, and a generic dispatch function. This single registry feeds:

- MCP `discover`, read-only query, and mutation execution;
- generic runtime dispatch;
- internal gRPC command discovery and execution;
- policy-coverage tests.

Duplicate names are invalid. Registration and lookup behavior are tested in the
common domain and transport-specific tests.

### Scripted MCP arguments

The MCP catalog adapts array and object parameters into JSON text for bashkit's
flag parser, then coerces them back before command deserialization. This
translation is generic; individual commands must not add ad hoc parsing for the
same limitation.

A command may opt into one positional argument only when it has one obvious
required identity-like parameter. Read-only exposure defaults from operation
semantics but can be overridden for safe search or preview commands.

MCP failures retain a stable kind prefix. The exact labels and formatting
function live in the catalog source and common error mapping.

## HTTP adapters

New and migrated commands are declared with `#[command(...)]`
([`crates/server-macros`](../../crates/server-macros/src/lib.rs)) on their
`impl Command` block. One declaration carries the metadata, policy, CLI route
and inventory registration. With `http = <mode>` it also serves the command
over REST: a generic handler
([`api/command_http/mod.rs`](../../crates/server/src/api/command_http/mod.rs)) merges
path parameters, query string and JSON body into the command's params,
coerces textual scalars against its param schema, and runs it through the HTTP
dispatcher; the generated OpenAPI operation is added to the document at
runtime. The REST path is therefore written once, in `CommandMeta::path`, and
path parameters are named after command fields.

Hand-written handlers remain for real transport work: multipart upload,
streaming, custom headers. They own extractors, OpenAPI annotations, status
and headers, URL decoration, and response serialization, convert validated
transport input into a domain command, and run it through the HTTP
dispatcher. A handler must not reimplement command validation or
authorization.

Every command with a `/v1/` path must appear in the OpenAPI document.
`openapi_coverage_test` enforces it with a shrink-only list of commands that
predate the macro.

Exact request and response bodies belong to handler types and the generated
OpenAPI export, not this spec.

## gRPC command transport

Internal workers execute registered management operations through the generic
command RPC instead of bespoke messages per CRUD operation. The request carries
an operation name, API version, serialized parameters, and organization scope.
Responses preserve typed domain failure decision.

Workers can discover the command catalog and schema hash. A
non-backward-compatible command contract requires an explicit API-version
decision; changing copied protobuf text in a Markdown file is never sufficient.

Exact messages and size limits belong to the protocol source.

### Internal worker commands

Worker operations that are neither hot nor streaming are domain commands too,
so the gRPC worker and the in-process worker share one implementation instead
of a bespoke RPC handler plus a direct adapter each. A command whose path
starts with `INTERNAL_COMMAND_PATH_PREFIX` (`/internal/`) is internal worker
plumbing:

- no REST route or OpenAPI entry, and no MCP discover, query, or execute,
  `/v1/platform/commands`, or command-tree spelling;
- `Command::run` refuses it to any caller that is not `Caller::internal`, so a
  worker request acting for a user cannot reach it;
- it still declares a policy and its change-history entry like any command.

The runtime-facing store over such commands lives once in
`everruns_server::worker_runtime::internal_commands`, written against an
`InternalCommandTransport`; the control plane's in-process `dispatch` is its
one transport now that the gRPC worker is retired. Event emission, turn context, durable task claims and
heartbeats, and other hot or streaming operations keep dedicated RPCs.

Moved so far, each with its RPCs removed outright (as the session-database and
file RPCs were before them), so a worker and control plane from either side of
a move must be deployed together:

- session schedules (`worker_*_session_schedule(s)`);
- the session resource registry (`worker_*_session_resource(s)`). Its RPCs
  carried no org; the worker now builds the registry for the turn's org, and
  each command first checks that the session belongs to it;
- the tool-side leased resource store (`worker_*_leased_resource(s)`: upsert,
  release, list), likewise built per org and checked per session. The cleanup
  sweeper's claim and settle RPCs stay: it works across every org by resource
  id, outside any one org's turn, so there is no org to run a command as;
- session key/value storage (`worker_*_session_storage_value`,
  `worker_list_session_storage_keys`), the value half of `SessionStorageStore`,
  checked per session like the rest. Unlike the public storage commands they
  do not hide internal keys, which the runtime owns. With values on commands
  there is no cross-org storage store any more: the leased-resource cleanup
  sweeper and the session-task reaper read each item's org from their claim or
  orphan scan and use that org's store;
- session secrets (`worker_*_session_secret(s)`: set, get, delete, list), the
  secret half of the same store, encrypted and decrypted on the control plane
  with the deployment key. The value travels only in the request (set) or the
  answer (get); `Command::run` logs neither, the set/delete entries are
  history-`Exempt`, and the set command's `Debug` is redacted;
- connection credentials (`worker_get_connection_token`, `worker_get_github_token`,
  `worker_get_sandbox_connection_token`, `worker_get_service_api_key_connection`,
  `worker_get_connection_user`, `worker_get_actor_connection_token`,
  `worker_get_connection_token_for_connection`) in `user_connections`, and
  the MCP grant pair (`worker_get_mcp_connection_token`,
  `worker_invalidate_mcp_connection`) in `mcp_servers`. They call the same
  `UserConnectionResolver` the RPCs did, carried on `Ctx`, so GitHub App
  minting and OAuth refresh behave as before. The RPCs found the org from the
  session; the commands run as the worker's org, and a foreign session or
  virtual user is `NotFound`. The MCP pair first re-resolves the attachment
  the worker names (the resolution `GetMcpServerByPrefix` serves, shared in
  `mcp_servers::worker_lookup`) and refuses a provider or `acts_as` that does
  not match it. The worker builds its resolver per org; the cleanup sweeper,
  which runs across orgs, builds one per claim from the claim's org;
- the session task registry (`worker_*_session_task(s)`,
  `worker_*_session_task_message(s)`: create, update, get, list, cancel,
  record and list messages), built per org and checked per session; a task id
  is only looked up within that session. Their registry is the worker's, not
  the public API's: it emits `task.*` events, wakes the session per
  `wake_policy`, and delivers task webhooks where the context has egress (the
  in-process worker). Tasks cross as the core structs' JSON with `spec`
  unredacted, which replaced the native-proto payloads of EVE-642. The
  reaper's orphan scan and retention prune stay RPCs, since they run across
  every org; the reaper reconciles each orphan through its own org's registry.

Two credential reads stay RPCs: `GetDefaultProviderCredentials` runs on
every reason step and returns deployment-level provider keys (and environment
fallbacks), which are not org-owned command data; `GetMcpServerByPrefix` runs
on every MCP tool call.

Image and file bytes never ride inside gRPC messages. `GetImageArtifact`,
`ResolveImage(s)` and `ResolveFiles` stay RPCs that answer with metadata and a
short-lived signed path; the worker GETs that path as plain HTTP on the same
worker endpoint (`api/internal_blobs.rs`), so bytes stream without base64 or
the message cap. Generated images go up the same way: the worker POSTs a JSON
head line and the raw bytes (`internal-protocol` `blob_wire`), and the
`CreateImageArtifact` RPC that carried them was removed. The metadata-only `GetImageArtifactInfo` had no caller in
the runtime and was removed with `ImageArtifactStore::get_image_info`, rather
than converted.

## Query helpers and command composition

Queries are policy-free building blocks for commands and trusted internal
orchestration. They accept explicit organization scope where the data is
org-owned. Exposing a query directly to an external adapter bypasses the domain
contract and is prohibited.

One command may compose another command's execution only after the outer
command has authorized the complete operation. If the inner operation has a
distinct permission or audit meaning, call its public command path instead.

## Cross-cutting behavior

`Command::run` is the protocol-independent chokepoint for:

- permission evaluation;
- command tracing;
- low-cardinality success/failure metrics;
- structured failure logging.

The HTTP dispatcher is the HTTP-only chokepoint. Transport-specific concerns
do not belong in `Command::run`, while policy and business validation do not
belong only in HTTP.

See [`permissions.md`](../security/permissions.md),
[`observability.md`](../operations/observability.md), and
[`prometheus-metrics.md`](../operations/prometheus-metrics.md).

## Adding or migrating a domain

1. Identify the feature owner and keep helpers beneath it.
2. Move canonical request/response types to the domain or adapter that owns
   their contract.
3. Extract reusable persistence helpers without policy.
4. Implement each public operation as a `#[command]` with metadata, schema, and
   policy.
5. Serve it with `http = <mode>` (or a hand-written handler that calls `run`
   through the HTTP dispatcher) and mount it with `.command::<C>()`.
6. Add focused domain tests and rely on inventory tests for cross-transport
   coverage.
7. Remove old service/catalog/dispatcher copies after all callers converge.

Migration status is visible from `crates/server/src/domains/` and inventory;
this spec intentionally does not freeze directory counts or "current" lists.

## Cross-org resolver exception

`domains/org_resolver.rs` is an inventory-backed resolver registry, not a
command domain. It supports membership-gated direct-link fallback while
ordinary entity APIs remain strictly org-scoped. Its contract and registration
requirements live in [`multitenancy.md`](../security/multitenancy.md).
