---
type: Specification
title: "ACP Support"
description: "Agent Client Protocol server in the Framework, shared with Yolop: the host traits, what belongs to whom, and the rules that keep turns and prompts correct."
tags:
  - everruns
  - framework
  - integrations
---
# ACP Support

## Status

Implemented behind the Framework's `acp` feature (`everruns::acp`): protocol
version 1, over stdio or any pair of byte streams. `acp-v2` adds the draft
version 2. The platform server has no ACP endpoint. The remote transports the
protocol is drafting and a listing in the ACP registry are out of scope.

## Why

The [Agent Client Protocol](https://agentclientprotocol.com) is how Zed and other
applications run an agent they did not write. Yolop had the only implementation,
in its own code, so a Framework agent could not be used there. One implementation
serves both, so a protocol change or a fix is made once.

## Shape

- `AcpServer` serves a Framework `Agent` built for each session the client opens.
- `acp::host` has the traits `AcpHost` and `AcpSession` for an application that
  owns its sessions. `AcpServer` is one implementation of them, Yolop another.
- The official Rust SDK owns framing, typed dispatch and version negotiation. It is
  re-exported, so a host never depends on it directly and cannot end up on a second
  version of it.

| The protocol code owns | The host owns |
|---|---|
| Sessions of a connection, prompts, queueing, cancel, close | How a session is built, stored, listed and deleted |
| Translating runtime events, for a live turn and for a replay | Wording of the text a person reads, such as sign-in help |
| Files, terminals, diffs and usage of version 2 | Commands, modes and settings |
| Questions as forms and permission requests | Whether it asks at all: Yolop asks in chat only |

## Decisions

- **The host traits use the runtime's own types.** Yolop keeps an event log of
  `everruns_core` events. Converting them to the facade's events would lose data, so
  the traits are documented as able to change in a patch release. `AcpServer` is not.
- **Version 2 is a layer over the version 1 session code**, never a second turn loop.
- **No answer refuses.** A client that disconnects, errors, or returns an option it
  was not offered has not allowed the call.
- **The `builtins` catalog is not implied.** A host such as Yolop registers its own
  versions of those capabilities, and the catalog refuses a second one under the same
  ID. Without `builtins` there is no `AcpApprover`.
- **A turn is recognised by its input message.** Events carry the message that started
  their turn. This tells a prompt's turn from a background one in the same session,
  also for a session read back from storage.
- **The log settles a turn.** The live feed may drop events, so the turn's persisted
  events are read once it ends and what was missed is sent then. Duplicates are
  dropped by event ID.
- **One continuation after a broken provider connection**, per prompt. Settled tool
  calls are not repeated. Errors about credentials, quota or malformed data end the turn.
- **Keyed prompts use the runtime's admission receipt** (`IdempotencyKey`). Receipts
  for host commands live in the connection, and a full table refuses new keys instead
  of forgetting old ones.
- **The official SDK turns on `serde_json/preserve_order`.** Cargo unifies features, so
  in a build with `acp` every JSON object keeps insertion order and `Value` is larger.
  Removing a key also moves the last one into its place. A digest that is stored or
  compared later must call `sort_all_objects` first, so that it is the same in every
  build and a session written with `acp` continues in one without it.
- **Diffs compare file snapshots**, not tool arguments. Only files inside the session's
  folders are read.

Hosts opt into editor activity, child sessions and history separately. The shared
server owns negotiation, cursors, replay and turn serialization. Hosts own
checkpoint restoration, conversation seeding and cancellation of linked tasks.
Only announced checkpoints on live sessions are rewind targets. Child sessions
are visible and cancellable through their parent and cannot accept prompts.

## Security

The client is trusted like the person who started it: it picks the working folder and
may add local MCP servers, which are commands the agent's process starts.
`AcpServer::client_mcp_servers(false)` refuses them. Errors from building an agent
reach the client, so hosts keep secrets out of them.

## Related

- [Serve ACP](../../docs/framework/acp.md), the public guide
- [AG-UI Channel](ag-ui.md), for an agent inside a web application
