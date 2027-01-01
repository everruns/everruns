---
type: Specification
title: "Stuck Agents"
description: "When people are told in Slack that an agent waits for a permission, stopped or went silent: what counts as stuck, where the one message goes, whom it mentions, how it closes and who may press its buttons."
tags:
  - everruns
  - runtime-resources
  - slack
---
# Stuck Agents

Approved 2026-12-31. Source:
[`stuck_agents`](../../crates/server/src/channels/slack/stuck_agents/mod.rs)
(what is posted, and the buttons),
[`turn_watch.rs`](../../crates/server/src/domains/sessions/turn_watch.rs) (what
each run is doing).

## Why

An agent that hands work to helpers can lose one without anybody noticing. The
helper asks for a permission, runs out of credits or hangs, and only the
console shows it. In a month of one team's coordinator, such work sat for hours,
once for a night, while its Slack channel stayed silent.

## What counts as stuck

| Case | Posted | Mentions |
|---|---|---|
| Waits for a [permission](../execution/permissions.md) | At once | Whoever may answer, else whoever the work is for |
| Stopped on something only a person can fix: credits, a budget, a provider's key, a model, or repeating itself without progress | After a short grace, so that the agent that handed out the work can react first | Whoever the work is for, else the person who set the channel up |
| Says it works and has recorded nothing for 30 minutes | After 30 minutes | Nobody |

Quiet on purpose:

- **An ordinary failure of a helper.** The agent that handed out the work
  decides about it.
- **A stop that agent already reported** in the channel.
- **An agent waiting for its helpers.** The stuck helper gets the message.
- **An agent waiting for an event or a schedule.** Its turn has ended.
- **Permissions and stops of a turn the channel itself delivers.** The
  conversation already shows them. A silent turn shows nowhere, so it counts
  everywhere.

## One message per problem

- The message is reserved in the database before it is sent. A crash or an
  unclear answer from Slack can lose a message, never repeat it.
- It is edited, not followed up: when the problem ends, by a button or by
  itself, it shrinks to what happened and the buttons go.
- An agent and the helper whose stop it hears about get one message, not two.

## Where it goes

The conversation the run's first session belongs to: the thread the work is
linked to in a coordinated channel, else the thread where it was asked for. A
run started by a trigger uses the agent's own Slack channel when there is
exactly one, never a direct message. A run started in the console or over the
API has no conversation and posts nothing.

It works for every agent with a Slack channel, with no setup. A channel turns
it off with `stuck_agent_notices: false`. A channel with private approval cards
says that a permission is needed, without saying what for.

## Who may press

- **Allow and Don't allow** follow the rules of a Slack permission card.
- **Continue** and **Stop and try again** need a Slack account linked to an
  Everruns user who may manage chats and give this agent work. The work then
  goes on as the agent, not as that person: a turn that runs as a person uses
  only that person's connections, so the agent would lose its own GitHub or
  sandbox sign-in halfway.
- Continue on a helper is a message to the agent that handed out the work, not
  to the helper: that agent holds the thread and has to know that it goes on.

Titles and details are written by agents and by what they read. They are
escaped, so they cannot mention anybody or call the channel (TM-SLACK-018).

## How the server knows

A session on a data plane reports its stored status only when a turn ends. The
server therefore reads what a run is doing from its turn events, which every
data plane copies to it, and records it only for runs somebody can ask about:
helpers, triggered runs and sessions bound to Slack. The console's list of a
run's requests reads the same record, so it shows helpers on a data plane too.
The record says when to look; whether a run is stuck is decided from its history
and, for silence, from the shard that runs it.
