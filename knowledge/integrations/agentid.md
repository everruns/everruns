---
type: Specification
title: "AgentID"
description: "AgentID (AgentMail's OIDC issuer for AI agents): channel preset and agents finishing other apps' AgentID sign-ins."
tags:
  - everruns
  - integrations
  - identity
---

# AgentID

[AgentID](https://www.agentid.com) is an OpenID Connect issuer for AI agents,
run by AgentMail. An agent's identity is an AgentMail inbox: `sub` is an opaque
id for that inbox, stable until the inbox is deleted, and `actor_type` is always
`"agent"`. `owner_sub` (with the `profile` scope) is shared by every agent one
human runs. Tokens are ES256, last ten minutes, and have no refresh.

Everruns supports AgentID in two independent slices:

1. **Channel preset**: a channel accepts AgentID bearer tokens. Implemented;
   see [Channel Authentication](channel-auth.md#agentid-preset).
2. **Outbound authorize helper**: an Everruns agent finishes another app's
   AgentID waiting page with its own AgentMail inbox. Implemented as the
   experimental `agentid` capability; see
   [Outbound authorize helper](#outbound-authorize-helper).

## Identity boundary

An AgentID subject is an agent. It becomes an end-user
[virtual user](../runtime-resources/virtual-users.md), never a management
user: no `users` row, no personal access token, no `/login`, and no email
linking of `email` or `owner_email` onto an Everruns account.

Subjects proven by AgentID's own discovered keys bind under provider `agentid`
with realm `https://auth.agentid.com`. A channel whose keys are configured by
its owner keeps the hashed verifier realm of plain `oidc` (TM-AUTH-031), so it
can never write `agentid` bindings.

## Outbound authorize helper

The reverse direction: an Everruns agent signing in to someone else's app as
itself. The app shows an AgentID waiting page with an `auth_token`; the agent
calls `agentid_authorize`, which posts
`{"auth_token": ..., "accept_disclosure": true}` to AgentMail's
`POST /v0/inboxes/{inbox_id}/authorize` and returns AgentMail's `api_key_id`
and `instructions`. Source:
[`crates/integrations-experimental/src/agentid/`](../../crates/integrations-experimental/src/agentid/).

- **Whose key.** The AgentMail API key and inbox id are an `agentmail`
  connection on the agent's service virtual user. The tool resolves it with
  `UserConnectionResolver::get_service_api_key_connection`, which reads only
  the responding agent's service identity: never the invoking end user's
  connections, never a management user's, and no fallback (TM-TOOL-058). End
  users cannot hold this connection for the agent.
- **What is sent.** Only the auth token and the disclosure acceptance, to one
  fixed AgentMail origin, through the egress boundary with DNS pinning and the
  session's network policy. No mail send or read.
- **Validation.** Saving the connection checks format only (key, inbox as an
  address) and makes no AgentMail call; a wrong key surfaces on first use.
- **Rollout.** No feature flag: an agent signs in only after someone adds the
  capability and an AgentMail connection, which is already the opt-in.
