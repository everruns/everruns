---
type: Decision
title: "Channel conversations: one agent, with threads"
description: "The coordinated session binding: one coordinator session per channel, work in threads that answer in the platform conversations they took on, and per-message routing between them."
tags:
  - everruns
  - integrations
  - slack
  - threads
---

# Channel conversations: one agent, with threads

Status: accepted (2026-12-19). Slack implements it; it is the default binding
for new Slack channels.

## Problem

A `per_channel` session (Housekeeping) hears the whole channel in one
history: two people asking for two things in two Slack threads share one
turn, the agent answers under the wrong question, and long work blocks the
channel. A `per_thread` session isolates each Slack thread but loses the
"one teammate in the room" the channel wants. People also start new work
inside an existing Slack thread, and one piece of work may need to answer in
several Slack threads, so a Slack thread is not a unit of work.

## Decision

`SessionBinding::Coordinated` (`coordinated`):

- **Coordinator.** One session per platform channel, keyed like `per_channel`
  (`slack:channel:{id}`), so switching a channel keeps its session and its
  schedules. Each Slack DM is its own channel, so DM work stays with that
  person.
- **Work threads.** Real work runs in threads (`start_thread`, child sessions
  of the same agent). A thread speaks in Slack through the coordinator's
  channel after the same tenant, agent and channel checks
  (THREAT[TM-SLACK-005]); it may only answer in conversations the coordinator
  heard.
- **Conversation record.** Per platform conversation (`{platform}:conv:{channel}[:{thread}]`),
  `channel_conversations` keeps linked work (newest first, 8), an owner (the
  work that spoke last), the last 20 lines and what each session saw. Rewritten
  whole, last writer wins; a race loses a line of context, never a message.
- **Routing.** After admission and the duplicate check, the host routes each
  message: no linked work goes to the coordinator without a model call; with
  linked work, the driver's router (a Choice decision on the org's decision
  model, Jev by default) picks a thread or the coordinator. Unsure (low
  confidence, no decision model, timeout) goes to the coordinator, which can
  forward with `message_thread`. A router can only pick linked work.
- **Linking.** A thread's post links it to that conversation and makes it the
  owner. A coordinator's post never changes ownership, so relaying a result
  does not take the conversation back. A closed (unlinked) thread stops
  taking messages.
- **Context, not history.** A routed message carries the conversation lines its
  receiver did not see and the other work there, rendered into the model view
  only (stored text stays what the person wrote). Threads share memory (Agent
  memory) rather than history.
- **Quiet inbox.** A message routed to a thread leaves a one-line notice for
  the coordinator, delivered with its next routed input. It never wakes it.
- **Labels.** Once more than one thread spoke in a conversation, a thread's
  posts start with `↳ <thread title>`.
- **Capabilities.** Choosing `coordinated` adds Threads and Agent memory to
  the agent when missing (an `update_agent` in its history, like Reactions on
  the first Slack channel). Without them the channel still works: every
  message goes to the coordinator.
- **Default.** New Slack channels are created `coordinated`. Stored channels
  keep their binding; Housekeeping is switched by hand.

## Simplified for now

- Schedules, triggers and webhooks run in the coordinator; they do not pass
  through the router.
- The router is a second decision next to the relevance check, not merged with
  it.
- DM privacy for memory is prompt guidance (the rendered context says so), not
  a store filter.
- Threads do not start threads (depth 1, as `threads` already enforces).
- Discord, email and Work Chat do not offer the binding yet.

## Where

- Record, routing and rendering: `crates/contracts/src/runtime/channel_conversation.rs`.
- Host routing: `crates/core/src/channel_runtime/host/coordinated.rs`.
- Router: `crates/server/src/services/relevance/route.rs`.
- Thread posting and linking: `crates/server/src/channels/slack/actions/conversations.rs`.
- Capabilities on channel save: `crates/server/src/domains/agent_channels/slack_coordinated.rs`.
