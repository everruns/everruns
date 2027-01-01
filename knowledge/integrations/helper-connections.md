---
type: Decision
title: "Helper connections"
description: "Whether an agent started by another agent acts through the starting agent's GitHub App, MCP sign-ins and Slack thread, or through its own."
tags:
  - everruns
  - integrations
  - connections
  - subagents
---

# Helper connections

A helper is an agent that another agent starts as a subagent or thread
(recorded as `parent_session_id`). Housekeeping starts Developer this way.
Approved by the owner on 2026-12-17; it generalises D9 of the
[GitHub Connection Model](github-model.md).

## Decisions

- **One setting per agent and kind.** `inherit` acts through the starting
  agent's connection, `own` through the helper's own. Kinds: `github` (the
  agent App), `mcp` (MCP servers the agent signed in to as itself) and
  `slack` (the starting agent's Slack conversation). Stored in
  `agent_helper_connections`; no row means the kind's default. The older
  `agent_github_settings` rows moved there as kind `github`.
- **Defaults.** `inherit` for `github` and `mcp`. `slack` defaults to `own`:
  the design proposed `inherit` for every kind, but with it every
  `send_message` of every helper started from Slack would post into the
  starter's thread, which no helper did before. Turning it on is one command.
- **One walk.** `lenders(session, kind)` walks up the starters while each
  agent on the way inherits that kind, within one org, at most
  `MAX_LENDING_HOPS` (4). Each kind reads its own setting, so a middle helper
  set to `own` for MCP still passes GitHub through.
- **Only an agent's own connections are lent.** Never a person's grant and
  never an org link. A lent connection is authorized as the lender's session
  and narrowed by the helper's own configuration: the GitHub token to the
  helper's declared needs, MCP to the servers attached to the helper.
- **Slack: one conversation, posts only.** A helper with no Slack session of
  its own gets the nearest starter's current thread (its trusted thread
  context). It may post without `reply_to` and upload files there, nothing
  else, and each post starts with the helper's name in bold. The helper
  never sees the bot token.
- **Health stays with the owner.** Grant and App health issues are raised for
  the agent that owns the connection; a helper that borrows one gets none.

## Where

- Settings and walk: `crates/server/src/domains/agents/helper_connections.rs`,
  commands `get_agent_helper_connections` / `set_agent_helper_connection`
  (`everruns agents helper-connections get|set`).
- GitHub: `lent_agent_app` in `crates/server/src/storage/connection_resolver/github.rs`, for the
  GitHub tools, checkouts and the GitHub MCP server alike.
- MCP: `lent_mcp_connection` in `crates/server/src/storage/connection_resolver/mod.rs`.
- Slack: `lent_context` in `crates/server/src/channels/slack/actions/mod.rs`.
- Threats: TM-GITHUB-010, TM-SLACK-017.

## Not yet

- The agent page shows only the GitHub row ("When another agent starts it"
  on the GitHub card); a section for every kind waits for an approved mockup.
- A lent GitHub App's missing-permission check counts only the lending
  agent's own needs, not those of helpers that borrow it.
