---
type: Specification
title: "Agent Triggers"
description: "Agent triggers (agent wakes itself on a schedule; reuses the durable scheduler)."
tags:
  - everruns
  - runtime-resources
---
# Agent Triggers

## Abstract

An **agent trigger** lets an Agent act **proactively**: it wakes itself on a
schedule and runs unattended, without an App in front of it. Triggers are owned
by the agent domain and reuse the existing durable scheduler; they move
*ownership* of scheduled invocation onto the agent, not the machinery.

This is the concrete payoff of the agent-first foundation: because the agent
already owns its harness (P1) and supplies the session host (P2 participants), a
trigger needs no execution decision beyond routing, it renders a message and
starts (or reuses) a session on the agent's own harness, as the agent's own
identity.

Field shapes, SQL, and route handlers live in code, see
`crates/server/src/domains/agent_triggers/record.rs` (`AgentTrigger`, `AgentTriggerType`,
`ScheduleTriggerConfig`), migration `104_agent_triggers.sql`, the
`crates/server/src/domains/agent_triggers/` domain, and the
`/v1/platform/agents/{agent_id}/triggers` API.

## Model

An agent trigger is an org-scoped row owned by one agent:

- **trigger_type**: `schedule`, `webhook`, `github` or `mcp_event`; each event
  source plugs into the same event pipeline (below).
- **config** (JSONB), per-type configuration. For `schedule`
  (`ScheduleTriggerConfig`): `cron_expression`, `timezone` (IANA, default
  `UTC`), `session_mode`, and `message` (also the `{{…}}` template body).
- **session_mode**: reuses `SessionBinding`: `shared_session`
  (one durable session the agent returns to) or `session_per_invocation` (a
  fresh session each fire).
- **enabled**: whether the trigger's durable schedule is active.
- **durable_schedule_id**: the backing `durable_schedules` row (nullable;
  managed by the domain, never exposed in the API).
- standard `status` lifecycle (`active`/`archived`/`deleted`) + timestamps.

Ids use the `trg_` prefix (`knowledge/foundations/id-schema.md`).

## Scheduling and limits

The cron expression is normalized to the durable 7-field form and validated to
respect a **minimum interval** and a **per-org enabled-trigger cap**, mirroring
the limits the App schedule channel used (`SCHEDULE_CHANNEL_*`, whose names
outlived it). These bound how often an
agent can wake itself and how many active triggers an org can accumulate.

## Durable binding

Creating, enabling, disabling, or deleting a trigger keeps a backing durable
schedule in sync, the same lifecycle the App schedule channel had
(`sync_schedule_binding_for_channel`), re-homed on the trigger:

- an enabled schedule trigger creates/updates a `durable_schedules` row with
  `target_type = Activity`, `target_name = invoke_agent_trigger`, and
  `target_input = { org_id, agent_id, trigger_id }`;
- disabling or deleting the trigger tears the binding down;
- the durable schedule id is stored back on the trigger row and never surfaced
  through the API.

The durable scheduler (`crates/durable/src/scheduler`) fires the schedule and
enqueues the `invoke_agent_trigger` activity, the identical path App schedule
channels use, so catch-up, concurrency, and reliability behavior are shared.

## Execution

When a schedule fires (or a caller hits the manual
`…/triggers/{id}/trigger` endpoint), `invoke_agent_trigger`:

1. resolves the trigger and its agent, and parses the schedule config;
2. renders the `message` template (`{{agent.…}}`, `{{trigger.…}}`,
   `{{invocation.…}}`);
3. creates or reuses a session per `session_mode`, tagged
   `agent_trigger:{trigger_id}`, `shared_session` looks up the existing tagged
   session for the agent's owner, `session_per_invocation` always starts fresh;
4. runs the session on the **agent's own harness** (P1), with the agent as the
   session's `agent_id` **host** participant (P2);
5. **owns the session by a stable owner principal** so budgets, audit, and
   provenance are attributed to a real owner rather than to `system`;
6. dispatches the rendered message and records an audit event.

The manual endpoint fires exactly one invocation for testing without exposing
the durable schedule id.

A schedule or webhook trigger with a `script` runs that
[saved script](agent-scripts.md) instead of asking the model: the message is
dispatched with a reserved script-run marker, and that turn makes one `bash`
call and no model call ([tools in shell D9](../execution/shell-code-mode.md)).

A trigger with a `wake_if` question, or with a script in front of a channel
conversation, checks the event before the agent's model runs; see
[wake checks](wake-checks.md).

## Event pipeline

Every trigger fire is an event, and every event takes one path, owned by
`crates/server/src/domains/agent_triggers/events.rs`. Sources only
authenticate and normalize: the durable scheduler, webhook ingress, and later
GitHub App deliveries and MCP events each hand the pipeline an event with an
optional **event id**, **type** and **subject**, plus the template context. The
pipeline then, for every source alike:

1. **filters** on the trigger's conditions (a dotted path into the context must
   equal one of a set of values) and, with `changes_only`, on whether the value
   at a path differs from the last one recorded for the same subject; a miss
   starts nothing. The first value for a subject only records, an event with
   no value there is ignored, and a failed run puts the previous value back so
   a retry still reads as a change ([D2](proactive-agents.md));
2. **deduplicates** on the event id, so a redelivery is logged instead of run
   twice;
3. **routes** to a session: `shared_session`, `session_per_invocation`, or
   `per_thread`, which on a trigger means one session per event subject (one
   per pull request, ticket or thread). `per_thread` is only accepted when the
   trigger can produce a subject;
4. **dispatches** the rendered message as described below and records the
   outcome.

Each event is recorded as a delivery (`dispatched`, `filtered`, `duplicate`,
`failed`, with the reason and session), readable at
`/v1/platform/agents/{agent_id}/triggers/{trigger_id}/deliveries`, so a user can see why
an event did or did not run. History is bounded per trigger.

V1 and nonchannel schedule ticks dispatch in one durable-task transaction.
A failed attempt rolls back its session and delivery writes, then records a
`failed` delivery after the rollback. The trigger's runs (`.../runs`) report the
task's outcome (`queued`, `running`, `retrying`, `failed` with its error), rather
than only that the tick queued it.

V2 channel-targeted ticks first retain their rendered input and credential-free
target under the durable task's stable input identity. Conversation creation and
binding commit before independent input sealing and data-plane admission, so the
immutable proof can reference a committed tenant-owned session without waiting
on the task's transaction. An uncertain or failed admission retains this owned
preparation; retries reuse the first input and canonical ciphertext rather than
rerendering templates or opening a new turn. Current trigger target, channel
authority and binding must still match; preparation never grants authority to
rebind. Older readers fail closed on preparation instead of acknowledging it as
completed work.

Successful task receipt, delivery audit and pending host reply commit together.
A stale retry cannot reopen a completed reply or append a failure after this
handoff. Steered or nonreply admission also commits its terminal receipt and
audit. Delivery retention remains best-effort and age-based after successful
handoff. These guarantees concern host reply delivery; an injected tool can post
during its admitted data-plane turn before host reply custody and keeps its
separate execution fences. See [channel delivery](../integrations/channels.md#scheduled-delivery-handoff),
[channel preparation](../../crates/server/src/domains/agent_triggers/scheduled_channel/mod.rs)
and its [failure tests](../../crates/server/src/domains/agent_triggers/scheduled_channel/tests.rs).

A failed delivery's reason is readable by the org's members, so an internal
error is recorded as `Internal error (ref <id>)` and its details go only to the
server log under that id; errors the caller can act on (disabled trigger,
paused agent, missing agent) are recorded as they are.

Webhook triggers expose the pipeline's knobs as optional templates
(`event_id_template`, `subject_template`) and a `filter`, rendered against the
same context as the message (for example `{{webhook.headers.x-github-delivery}}`
and `{{payload.repository.full_name}}#{{payload.number}}`). Filtered and
duplicate requests still get `202`, so senders do not retry them. Threats are
tracked as TM-TRIGGER in `knowledge/security/threat-model.md`.

**GitHub triggers** (`trigger_type: github`) need no token or template. The
agent's identity must have its own GitHub App connected (see
`knowledge/integrations/github-apps.md`); that App's signed webhook is the only
ingress, so one App serves every GitHub trigger on agents sharing the identity.
A trigger subscribes to events (`pull_request` or `pull_request.opened`,
defaulting to pull requests opened, reopened, pushed to or marked ready), may be
scoped to repositories, and gets the GitHub delivery id as event id and
`owner/repo#number` as subject, so `per_thread` means one session per pull
request or issue. Unsubscribed events are not recorded; a repository outside
the scope is a recorded filter miss. Events the App itself caused are dropped so
an agent commenting on a pull request does not wake itself.
CI results (`workflow_run.completed`, `check_suite.completed`) are events too:
they carry a normalized `github.ci` context (workflow, branch, outcome `success`
or `failure`, run URL) and the subject `owner/repo@branch:workflow`, so
`per_thread` means one session per workflow on a branch. A conclusion that says
nothing about health (cancelled, skipped, neutral) has no outcome, so a filter
on `github.ci.outcome` drops it. See
[proactive-agents.md](proactive-agents.md) for why CI arrives as an event rather
than by polling.

**MCP event triggers** (`trigger_type: mcp_event`) subscribe to an event on one
of the agent's MCP servers through MCP Events (`events/subscribe`), using the
attachment's own credential, and keep that subscription in step with the
trigger: subscribed on create and enable, re-subscribed when server, event or
arguments change and before it expires, unsubscribed on disable and delete.
Each signed delivery is an event whose id is the delivery's `webhook-id`;
`subject_template` can make one, for `per_thread`. MCP Events are built in.
See `knowledge/integrations/mcp-events.md`.

## Manual fire

`POST /v1/platform/agents/{agent_id}/triggers/{trigger_id}/trigger` (CLI
`everruns agents triggers trigger`, the same command over MCP) runs a trigger
now. Without a body it runs a schedule trigger as a tick would. With an
`event` it runs any trigger type on that event, and the event takes the
trigger's real path: the source's own normalization (webhook request, GitHub
event, MCP event, or a schedule `payload`), then the event pipeline above, so
it meets the same filter, message, `per_thread` routing and delivery log.
Owned by `crates/server/src/domains/agent_triggers/manual.rs`.

Decisions:

- **Recorded, not disguised.** The delivery source and `invocation.source`
  are `manual`. The event id is fresh unless the caller names one (or a
  webhook trigger's `event_id_template` renders one), so a test fire runs, and
  repeating a real id tests deduplication.
- **Source authentication is skipped, not faked.** The caller holds
  `agent.manage`, the right that edits the trigger's message and filter. The
  GitHub own-bot drop does not apply: the person asked for the event.
- **Explicit over silent.** An event a GitHub trigger does not subscribe to,
  or a field the trigger type has no use for, is refused with the reason. A
  filter miss returns `status: filtered` with the condition it missed;
  `duplicate` likewise. Webhook, GitHub and MCP event triggers refuse a fire
  without an event, since they have nothing to run on.
- **Raw or by reference.** An event is given raw, as the source sends it
  (`payload`, plus `name` for the GitHub event or MCP event and `headers` for a
  webhook), or by a reference the trigger type resolves. GitHub resolves
  `{repository, pull_request}` by reading the pull request through the agent's
  own GitHub connection (pull requests read, that repository only) and building
  the `pull_request` event GitHub would send, with the first pull request
  action the trigger listens to. A manual review therefore lands in the pull
  request's own session, next to the ones real deliveries open.
- **No stored payloads.** Delivery rows keep no event bodies (they carry
  third-party content), so replaying a past delivery means sending its event
  again; a reference is the short way to do that for pull requests.

## Ownership and provenance

Trigger sessions are owned by the **agent's own `agent_identity` principal**, so
each agent acts as itself on unattended runs. The identity is created lazily on
the agent's first fire (`ensure_identity_for_agent`): an `agent_identities` row
is created, its principal is ensured via
`PrincipalService::default_owner_principal(internal_caller, Some(identity_id))`
, parented to the organization principal, so the effective owner/budget stays the organization,
as before, and the agent row is linked through `agents.agent_identity_id` with
a guarded write that only sets the link when it is still NULL. An
explicitly-linked identity is never overridden, and subsequent fires reuse the
same identity. That identity principal is the stable key the `shared_session`
reuse lookup matches on. See `knowledge/runtime-resources/agent-identities.md` for the identity model.

## Channel conversation targets

A schedule trigger may carry a target: one of the agent's own Slack channels
and a binding key on it (`slack:user:{U}` or `slack:channel:{C}`). Such a run
skips the tag-keyed session above and goes through the channel host
(`ChannelHost::send_in_conversation`): the session is the one a message from
that conversation binds, created and bound on the first run, and the turn's
replies are delivered and recovered like an inbound message's. The session is
owned and attributed as the channel's, not the agent identity's, because it is
the channel's conversation.

Why the host and not a trigger-side lookup: a person who talks to the agent in
a Slack DM and gets a 07:00 briefing must see one history, and only the
channel's binding table can say which session that is. Rejected alternative: a
trigger that keeps its own session and posts into Slack, which splits the
conversation and cannot see what the person said.

Who may target what is checked on write (only the agent's own live Slack
channel, a key the channel's binding produces, `agent:manage`) and again on
every run. A run whose channel can no longer post fails and records a
`failed` delivery; it never falls back to a tag session, so a retired channel
is visible instead of silently moving the conversation elsewhere. Design
record: the "Schedules that run in a Slack conversation" decision (D2/D3),
with D1 in `channels/slack/actions/post_message.rs` (`scheduled_target`).
Source: `crates/server/src/domains/agent_triggers/channel_target/`,
`crates/server/src/channels/slack/scheduled.rs`.

## Relationship to App schedule channels

Agent triggers are now the only home for proactive cron execution. Migration
`106_migrate_app_schedules_to_agent_triggers.sql` converts legacy App schedule
channels 1:1, retaining active durable schedule identities and execution history
while retargeting them to `invoke_agent_trigger`. New App schedule channels are
rejected. `SessionSchedule` ("continue this conversation later") and App
**webhook** channels are orthogonal and unchanged.

The Agent detail Triggers UI supports list/create/edit, enable/disable, delete,
manual run, human-readable cron/timezone display, and recent durable execution outcomes.

## Investigating past fires

Run and delivery reads accept time windows and stable cursors. Runs expose the
observed task attempt count, resulting session and authenticated manual requester
when known. Deliveries link to the input message that started a turn, so shared
sessions do not collapse several fires into one unexplained session. Channel
routes and old receipts can lack this link; absence is reported rather than inferred.

Default manual schedule fires use the same manual event pipeline as explicit event
fires. Requester attribution comes from authenticated ingress, never event payloads.
Manual and scheduled run evidence records the observed trigger revision and a safe
snapshot of its schedule settings, so later edits do not rewrite that history. Delivery
retention is age-based, 90 days, independent of the bounded page size; previously
pruned records cannot be recovered. Stored delivery outcomes describe dispatch,
not whether the agent completed useful work; read the resulting session trace.
See [history reads](../../crates/server/src/domains/agent_triggers/commands/runs.rs)
and [delivery commands](../../crates/server/src/domains/agent_triggers/deliveries.rs).

Durable execution history follows the current schedule binding and is removed
when that binding is torn down. Retained delivery history remains available
across disabling and re-enabling a trigger. Legacy `schedule` delivery labels
could include default manual fires, so the public read calls their source unknown
unless the corrected ingress writer recorded it.
