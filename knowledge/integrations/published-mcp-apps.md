---
type: Interface Contract
title: Published MCP Apps
description: Applications and Work Chat expose publication-scoped MCP App experiences while preserving their existing consumer audience and session boundaries.
tags: [mcp, applications, channels, identity, ui]
---

# Published MCP Apps

An [Application](applications.md) or standalone [Work Chat](work-chat.md) is the
publication. MCP is another consumer transport for it, not a new aggregate,
management identity or parallel permission system. Its editor shows the canonical
MCP address once published. The workspace `/mcp` endpoint remains independent.
The transport is stateless: POST carries JSON-RPC, unauthenticated GET discovers
OAuth, and an authorized GET returns method-not-allowed rather than reopening
authorization for an unavailable SSE stream.

## Authority

A publication has its own canonical OAuth resource. Codes, consent and refresh
families retain that resource. A refresh may omit the resource or repeat the
original; it cannot widen to the workspace or move to another publication.
Existing persisted OAuth scope carries this authorization context; the public
scope remains `mcp`. A connected-client grant revokes the client's connections
collectively, while each token retains its exact resource audience.

The external host signs in through the deployment's Everruns OAuth provider.
The server validates an MCP access token for exactly this publication, reloads
the user, exchanges the verified identity for a short-lived consumer credential,
and uses that credential only inside the server. It never puts credentials in
widget HTML, tool results or postMessage traffic. Publication, admission and
resource-binding checks run again on every operation. Bound chats cannot bypass
their Application through the standalone Work Chat MCP address.

Application organization-member identity deliberately reuses the member's
runtime account. External Application audiences and standalone Work Chat MCP
identities have publication-specific realms. A host cannot select an organization,
Agent, channel, management path or another consumer's conversation.

The finite operation catalog in [the transport](../../crates/server/src/api/published_mcp/mod.rs)
dispatches through the existing consumer routes. There is no management dispatcher.
Only status reads are annotated read-only and closed-world; starting or changing
a conversation can run the published Agent's external actions.
Question and approval answers use the existing single-claim resolvers. Secrets
cannot pass through the external host: stop that conversation and start a private
one in the published browser experience. Standalone Work Chat and Application external audiences have separate MCP
and browser consumer identities. The browser link does not transfer the MCP
credential or promise to resume its conversation. Tools retain readable results when a
client cannot render MCP Apps. Directory listing, installation in a third-party
host and that host's own approval policy are separate from publication.

## Presentation

The versioned MCP resource supplies chat selection, messages, question
cards and approval decisions. Visible controls use Chat/Chats, matching the
platform and published browser; protocol event names remain unchanged. Polling changes the transcript independently of
pending-question forms so it does not erase draft choices. The host bridge checks
message source, times out requests and tears down pending work when closed.

[Published Agent Views](../ui/published-agent-views.md) reuse the existing A2UI and
static HTML renderer in a presentation-only frame. That page installs neither
auth/onboarding providers nor the management MCP bridge. Only declared frontend
origins may be framed. A per-document nonce authenticates a transferred
MessagePort, so opaque nested frames work without broadcasting view data or
sending it to a later navigation. Bridge actions use script buttons rather than
native form submission, since hosts may disallow forms. Ordinary console routes
remain unframeable in cloud.

## Connected widgets inside a publication

Work Chat and Application chats also host [connected MCP Apps](mcp-apps-host.md).
Their consumer event projection copies the typed app payload, not arbitrary tool
results or details. Each view/action is addressed by a completed tool event in
the authenticated consumer's own session; the browser cannot choose its server.
The authenticated view read loads initial input from the same session and turn's
matching tool-start event, rather than publishing ordinary tool arguments in
the event stream. The existing MCP invoker retains that session's credential resolution and tool
visibility/confirmation policy. Turning interactive views off rejects reads and
actions, including a previously mounted widget's requests.

An authenticated BFF serves a widget as a separate sandbox document. An HTTP CSP
sandbox also applies when someone opens that URL directly. This avoids inheriting
the Work Chat page's CSP, while keeping the widget opaque even on direct navigation.
The shared frame still checks source, bounds message rate and height, and turns
`ui/message` into a composer draft. It never submits that draft automatically.

Work Chat sessions and consumer input messages advertise the `ask_user` pause
hint because their browser and MCP clients can render the questions. Per-message
hints cover existing conversations created before this support shipped. Headless API channels retain their existing
hint behavior.

## Qualification

[Work Chat domain tests](../../crates/server/tests/domain/work_chat_mcp_test.rs)
cover publication, cross-consumer access, event projection, exact token audiences,
OAuth consent tampering and refresh-resource substitution. The consumer browser
test in [chat.spec.ts](../../apps/chat-ui/e2e/chat.spec.ts) covers sandboxed rendering,
confirmed mutations and draft-only messages. The console retains its shared host
regressions. Production demo evidence belongs to the private deployment repository.
