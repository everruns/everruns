---
type: Specification
title: agentd namespaces and the public controller API
description: "agentd as a runtime with one boundary, the namespace; what a controller pushes and pulls, and what stays out of agentd."
tags:
  - execution
  - data-plane-v2
  - standalone
  - agentd
---

# agentd namespaces and the public controller API

agentd runs agents the way PostgreSQL runs queries: it keeps no users, plans
or money. It has one boundary, the **namespace**, like a database inside one
PostgreSQL server. A controller (the Everruns control plane, or anyone's own
app) drives it through the public HTTP API only (`docs/agentd/api.md`).

## Why

The control plane used to drive the data plane through a private protocol
(`cp-dp-protocol.md`: org config pushes, org sessions, session commands and a
push feed). Nobody else could build on agentd the same way, and agentd grew a
second front door beside the install API. One public API means the hosted
service is an ordinary controller, and what Everruns needs is what any
controller can have.

## The model

- A namespace owns its agents, providers, secrets, settings and sessions. Names are unique
  inside it. A session uses and calls only its own namespace's agents and
  secrets (key order: session, agent, namespace; no install-wide fallback).
- A namespace's generic properties: `open` (closed: no new turn, schedule or
  task starts) and `max_running_turns` (per shard). Its own data key seals its
  secrets. Dropping it is final; the name is not reused.
- Labels are tags inside a namespace, for listing and stream filters. There is
  no second level of boundary.
- Money, plans and product settings stay out. agentd meters every turn and
  reports `Usage` on the stream; the controller bills, and closes a namespace
  when it should stop. Per-session caps stay on sessions.
- Settings are namespace values (`/v1/namespaces/{ns}/settings/{key}`; `runtime`
  is the runtime policy) rather than agent definitions: a person's own
  approval rules (`tool_approval_personal:{owner}`) and live changes must reach
  running sessions, which an agent definition pinned at create cannot.
- Tokens: an admin JWT is a controller; a JWT without `admin` is a namespace
  token (its `org` claim names the namespace) that drives only that
  namespace's sessions, for browsers and edges.
- The namespace is stored as the directory shard's org record
  (`control::OrgConfig`), so the hosted service keeps one namespace per
  organization under the same id and its sessions and keys need no copy.

## Talking to a controller

- **Pushes**: idempotent `PUT`s (namespace, agents, secrets, settings).
- **Sessions**: created by the controller or, with a namespace token, by an
  edge; controller-only commands and reads sit under
  `/v1/namespaces/{ns}/sessions/{id}/commands/{command}` and `/reads/{read}`.
- **Stream**: pulled, never pushed. `GET /v1/stream?shard=N` lets a controller
  with many instances give each shard one reader at a time (a lease per shard
  with a cursor compare-and-set on the controller's side), so the stream
  scales with shards and instances come and go. A page is the shard's archive
  and then the records its leader has yet to archive.
- LLM deltas are unchanged: executor to the stream node, gateway SSE, edge.
- The edge is a client like any other (2026-12-26): it calls a node's
  session API over HTTP with the caller's namespace token, and no longer
  embeds agentd's gateway.
- MCP OAuth refresh stays in agentd (decided 2026-12-26, reversing the
  November plan to move it to the control plane): a namespace's own
  connection token set is renewed by the executor that needs it, under the
  directory shard's lease, and stored as the secret's next revision
  (`mcp.rs`). That works under any controller, which agentd must. Tokens
  that act as the turn's person still come from the controller per use.

## Model providers (2026-12-29)

- A provider is an object of its own between an agent and a secret
  ([`install/providers.rs`](../../../crates/agentd/src/install/providers.rs)):
  the agent names the provider, the provider names a driver and a secret. Keys
  rotate and endpoints change without a new agent revision.
- An agent or session may override the key and nothing else, so a narrower key
  never has to repeat the endpoint it is for.
- An agent may be pushed before its provider. That push warns instead of
  failing, since controllers create the two in either order.
- One driver can accept several kinds of credential, so a secret's value is a
  string or an object of strings, checked by the driver when it is used.
- [Model listing](../../../crates/agentd/src/execution/model_listing.rs) runs on
  an executor, the only role that opens secrets. Executors take no incoming
  calls, so the directory shard's leader holds the request until one picks it
  up.
- `bind` on a secret is deprecated and writes the same record. The control
  plane still pushes its connections that way.

## Schedule triggers (2026-12-27)

- A pushed definition's `triggers.<name>` of type `schedule` run in agentd
  itself (`triggers.rs`), so an agent with a daily run needs no controller.
  The directory shard's leader fires them: it holds every namespace's
  agents, and a tick costs per trigger, not per session, so it holds in the
  cell design. Fired sessions are placed like any other.
- Exactly once per scheduled time: the mark (last scheduled time, and the
  cron and timezone it belongs to) is replicated group state, committed
  after the fire, and the fire is idempotent (session id per scheduled time,
  or one fixed session plus a message id per time). A new or changed
  trigger is armed at push time, not fired for the past; an outage or a
  closed namespace fires the latest missed time once.
- Marks are protocol 6, so triggers start once the directory shard
  finalizes it.
- Webhook, GitHub and MCP event triggers stay with a controller (they need
  ingress). The Everruns control plane never puts `triggers` in the
  definitions it pushes (`agent_definitions::compile`), so its own trigger
  system and agentd never both fire one schedule.
- `agentd push` takes package folders (`agent.toml`); each `team/` member is
  pushed as its own agent. A parent starting a member by name with its
  threads tool still needs a catalog card naming that member, which only a
  controller writes today.

## The control plane as a controller

- Config: the outbox (`dp_config_items`) is unchanged; a delivery turns the
  changed items into namespace calls (`namespace_sync.rs`). The namespace is
  created with the org's data key as its own key, so what agentd seals for
  the controller (a refreshed token on the stream) still opens on the
  control plane. Secrets travel as values over the internal link; a
  connection rides on its token secret's `PUT`.
- Stream: every server runs a reader supervisor (`stream_pull.rs`) that
  lists `/v1/stream/shards` per data plane and reads each shard it holds a
  lease for (`dp_stream_leases`, 45 s, renewed every page). Pages become the
  same feed batches the pushed feed made, keyed by the same source cursor,
  so the reader starts exactly where the pushed feed stopped and a batch
  stored twice is stored once. Events stay pointers (`events=pointers`);
  history is read per session.
- Spend: a zero balance closes the namespace (`spend_gate.rs`, 15 s pass,
  `dp_orgs.spend_closed`); a suspended org closes it too. Turns already
  running finish, so spend can overshoot by them.
- Nodes serve the install API themselves (`agentd node --install`): no new
  pods, the control plane keeps its link token and address, and a node's
  own feed goes to its own listener.

## Where it stands

The namespace API shipped first, beside the private protocol. Then the control
plane moved to it and the hosted nodes serve the install API; then the private
`/dp/v1` org routes are deleted. The install keeps its internal link to its
own nodes (feed intake, allowances), which never leaves the install: since
2026-12-31 those routes are `/install/v1/...`, the server serves none of
them, and a node takes `AGENTD_CONTROL_PLANE` only with `AGENTD_INSTALL`. Moves,
reconcile and operator commands still use the old admin routes until then.
