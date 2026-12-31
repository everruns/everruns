---
type: Specification
title: "Wake Checks"
description: "Why and how a trigger or schedule decides, before the agent's model runs, whether an event is worth a turn: script or built-in condition, then one yes/no decision question."
tags:
  - everruns
  - runtime-resources
---
# Wake Checks

## Why

A coordinating agent spent most of its model cost waking for events and polls
that needed nothing. A full turn reads the instructions, tools and history to
reach "nothing to do". A script or one decision call reaches the same answer
for a fraction of the cost.

## Model

A [trigger](agent-triggers.md) or a session schedule may carry a check. The
steps run from cheapest to most expensive and each can end the event:
`filter` (triggers, before a session exists), a
[saved script](agent-scripts.md) or a built-in condition, one yes/no question
to the organization's decision model, then the agent.

- **A check only wakes or skips.** It approves nothing, picks no tools and
  changes no instructions. Hostile text in an event can move one number.
- **A broken check wakes the agent.** Silence must never be the result of a
  fault. Not for events that must never be missed: those use a filter or a
  script, because a model can answer wrong.
- **The author writes the question.** It is fixed configuration; event text
  arrives beside it as state, cut to a size limit.

## Where it runs

The check travels on the message under a reserved metadata key that clients
lose, and the reason step runs it before the agent's model
(`crates/core/src/engine/execution/reason/wake_check.rs`). Every host therefore
behaves alike: platform workers, agentd shards and embedded hosts. The script or
condition is an ordinary tool call with its approval gate and events. The step
reads its progress from history, so a turn resumed elsewhere goes on where it
stopped. A message that joined a running turn is not checked.

Schedules on the same minute fire together and share one turn. Each message's
own check runs then, and the turn ends quietly only when all of them skip; when
one passes, the model is told which of the others did not. If a message without
a check, such as a person's, is among them, the agent answers without checks.

The check reads its tool call's full result, so that result is exempt from the
shortened view large tool results get. A shortened list of CI checks reads as a
broken check, and a broken check wakes the agent.

`wake.checked` records the outcome. A skip also leaves one working note, or the
next wake-up of the session would find an unanswered message and act on it.

## Triggers

`wake_if` is accepted by schedule, webhook, GitHub and MCP event triggers. A
trigger with only a script and no conversation keeps the plain script run
([D9](../execution/shell-code-mode.md)).

A checked event is `dispatched`: its session ran, so dedupe, the cooldown and
the hourly ceilings count it. The result is kept apart from the delivery, keyed
by the input message, and joined into delivery history. Skipped turns do not
count as runs that go nowhere.

**Channel conversations.** A trigger that speaks in a conversation is checked
in a session of its own, so skipped events never enter the conversation's
history or cost. The rendered message waits on its delivery. The session
scheduler, which owns the channel host, posts it once the check passed or broke,
with what the script printed. The input id is derived from the delivery, so a
retried post is one message. A check that never reports is posted after a fixed
patience: a stopped check session must not hide an event.

## Schedules

`create_schedule` takes a script, a built-in condition, a question, or one of
the first two with a question. The built-in conditions cover the two waits
agents poll for most: a thread finished (or went silent) and a pull request's
checks finished. They are single tool calls read by code, not by a model. A
skipped fire counts toward `max_runs`, so [background limits](../operations/background-limits.md)
hold unchanged.

## Not covered

Console fields for checks; they need their own design.
