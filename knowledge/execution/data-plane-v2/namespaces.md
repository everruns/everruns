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

- A namespace owns its agents, secrets, settings and sessions. Names are unique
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
  scales with shards and instances come and go.
- LLM deltas are unchanged: executor to the stream node, gateway SSE, edge.

## Where it stands

The namespace API ships first, beside the private protocol. Then the control
plane moves to it and the hosted fleet runs as an install; then the private
`/dp/v1` org routes are deleted. The install keeps its internal link to its
own nodes (feed intake, allowances), which never leaves the install.
