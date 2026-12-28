---
title: Agent Triggers
description: Run an agent proactively on a recurring schedule, choose session reuse, test it immediately, and inspect recent outcomes.
appliesTo: [platform]
---

Agent triggers let an Agent start work without a user message. A trigger belongs to one Agent, runs on that Agent's Harness, and sends a configured message when it fires.

| `trigger_type` | Fires when | Set up |
|---|---|---|
| `schedule` | A cron expression matches | This page |
| `webhook` | An external system calls the trigger's token-authenticated URL | **Add trigger** → **Webhook**, or API (`token`, optional `filter`, `rate_limit_per_minute`) |
| `github` | A GitHub event reaches the Agent's GitHub App, such as a pull request | [Summarize GitHub pull requests](/how-to/summarize-github-pull-requests/) |
| `mcp_event` | One of the Agent's MCP servers emits a subscribed event | [MCP Events](/features/mcp/) |

The rest of this page covers schedule triggers.

## Create a trigger in the UI

1. Open the agent.
2. Select the **Channels and triggers** tab.
3. Select **Add trigger**.
4. Choose a preset or enter a 5-field cron expression (or a 7-field expression whose year is `*`), then enter an IANA timezone. In 5-field cron, weekdays count 0-6 from Sunday (7 is also Sunday), so `0 9 * * 1-5` runs Monday through Friday. A 7-field expression counts weekdays 1-7 from Sunday, so its Monday through Friday is `2-6` (or `MON-FRI`). The editor shows the schedule in human-readable form and previews the next eight runs. The default timezone is `UTC`.
5. Choose a session mode:
   - **Shared session** reuses one durable session for this trigger. Use it when later runs should see the trigger's previous conversation.
   - **New session per run** creates a fresh session every time. Use it when each run should be isolated.
6. Enter the message that starts the run. Messages may use `{{...}}` template values from the agent, trigger, and invocation context.
7. Leave **Enabled** on to activate the schedule, then select **Create trigger**.

The **Triggers** table lists every trigger with its schedule in human-readable form, whether it is on, and when it last ran. Select a row to open the trigger's page, `/agents/{agent_id}/triggers/{trigger_id}`, with its settings, setup and recent run outcomes. API, CLI and MCP responses for a trigger include that page as `view_url`.

## Operate and test a trigger

From a trigger's row menu on the **Channels and triggers** tab you can select **Run now**, **Turn off** or **Turn on**, and **Delete**. On the trigger's page you can also edit its schedule, timezone, session mode and message, and see its most recent durable execution outcomes.

**Pause agent** in the Agent's **⋯** menu stops every trigger and schedule of the Agent, along with its channels, until you resume it. A scheduled run while paused is recorded as failed with `Agent is paused`.

**Run now** uses the same execution path as a scheduled run. The trigger must be enabled.

### Fire a trigger with an event

To test a webhook, GitHub or MCP event trigger, or to run one again on an event it already saw, fire it with an `event`. The event takes the trigger's real path: its filter, message, session routing and delivery log apply as they would to a real delivery, and the delivery is recorded with source `manual`.

```bash
# A GitHub trigger, on an existing pull request: the server reads it through the
# agent's GitHub connection and the run continues that pull request's session.
everruns agents triggers trigger --agent-id agent_01h9 --trigger-id trg_01h9 \
  --event '{"repository":"acme/api","pull_request":12}' --reason 'Review this pull request'

# A webhook trigger, with the body and headers a sender would post.
everruns agents triggers trigger --agent-id agent_01h9 --trigger-id trg_01h9 \
  --event '{"payload":{"ticket":7},"headers":{"x-source":"test"}}' --reason 'Test the ticket message'
```

An `event` holds:

| Field | Applies to | Meaning |
|---|---|---|
| `payload` | all | The event as its source sends it: a webhook body, a GitHub event payload, an MCP event's `data`, or extra context a schedule message reads as `{{payload.*}}` |
| `name` | GitHub, MCP event | The GitHub event (`pull_request`, `issue_comment`); for MCP, the trigger's event |
| `headers` | webhook | Request headers, seen as `{{webhook.headers.*}}` |
| `repository`, `pull_request`, `action` | GitHub | A pull request to build the `pull_request` event from, instead of a `payload` |
| `id` | all | Idempotency key. Leave it out to always run; repeat an id to test deduplication |

The response's `status` is `dispatched`, `filtered` (with the `reason`: the condition the event missed) or `duplicate`. A manual fire is never held by the [limits on event triggers](#limits-on-event-triggers). An event the trigger does not listen to, or a field that does not apply to its type, is refused with an explanation.

## Limits on event triggers

Webhook, GitHub and MCP event triggers run without a person watching, so each event passes a few limits before it starts a run. Firing a trigger by hand skips them.

| Limit | What happens |
|---|---|
| One CI result per branch every 10 minutes | A GitHub CI result (`check_suite`, `check_run`, `workflow_run`, `status`) for a branch and workflow that already started a run in the last 10 minutes is recorded as `coalesced`. Reruns and checks finishing one after another become one run. Pushes, comments and other events are never coalesced. |
| 12 runs an hour | Past 12 runs in the last hour, events are recorded as `skipped` and a **Trigger hit its hourly limit** item appears in Health. |
| 36 events an hour | The trigger turns itself off. Something upstream is probably looping, such as the agent's own pushes firing its trigger again. Turn it back on once the cause is fixed. |
| $2 a day per trigger | On its first event a trigger gets a daily budget that counts its sessions and every subagent or thread they start. When it is spent, events are `skipped` until the next day. Raise or lower it on the trigger's budget. |
| Agent and organization budgets | An event is also `skipped` while the agent's budget or the organization's daily limit on unattended work is spent. |

Held events start nothing and are not queued for later. The trigger's delivery history shows each one with the reason.

## Only GitHub people you trust

Anyone who can comment on a public repository can send a GitHub event. Every GitHub event carries `github.sender` (the login), `github.sender_id` and `github.author_association`: how the sender relates to the repository (`OWNER`, `MEMBER`, `COLLABORATOR`, `CONTRIBUTOR`, `FIRST_TIME_CONTRIBUTOR`, `FIRST_TIMER` or `NONE`). The association comes from what the sender wrote, their comment, review, issue or pull request; it is empty when they wrote nothing in the event, such as adding a label. A filter condition keeps strangers out:

```json
{
  "filter": {
    "conditions": [
      {
        "path": "github.author_association",
        "any_of": [
          "OWNER",
          "MEMBER",
          "COLLABORATOR"
        ]
      }
    ]
  }
}
```

Each delivery also records the sender as a person of your organization, so you can see who caused a run.

## API

Agent triggers are managed below `/v1/platform/agents/{agent_id}/triggers`:

| Method | Path | Purpose |
|---|---|---|
| `GET` | `/v1/platform/agents/{agent_id}/triggers` | List triggers |
| `POST` | `/v1/platform/agents/{agent_id}/triggers` | Create a schedule trigger |
| `GET` | `/v1/platform/agents/{agent_id}/triggers/{trigger_id}` | Get one trigger |
| `PATCH` | `/v1/platform/agents/{agent_id}/triggers/{trigger_id}` | Update provided fields |
| `DELETE` | `/v1/platform/agents/{agent_id}/triggers/{trigger_id}` | Delete a trigger |
| `POST` | `/v1/platform/agents/{agent_id}/triggers/{trigger_id}/trigger` | Run it now, optionally on an `event` |
| `GET` | `/v1/platform/agents/{agent_id}/triggers/{trigger_id}/runs` | List recent outcomes |

Schedule create requests accept `trigger_type: "schedule"`, `cron_expression`, `timezone`, `session_mode`, `message`, and `enabled`. `GET /v1/platform/agents/{agent_id}/triggers/{trigger_id}/deliveries` lists recent deliveries, including ones that were filtered out or deduplicated. See the [API reference](/api/) for current request and response schemas.

## Run a saved script

A schedule, webhook or GitHub trigger can run one of the Agent's
[saved scripts](/capabilities/shell-code-mode/#saved-scripts) instead of asking
the model. Set `script` on the trigger:

```json
{
  "trigger_type": "schedule",
  "cron_expression": "0 9 * * 1-5",
  "message": "Daily triage",
  "script": { "script": "triage-prs", "input": { "repo": "acme/web" } }
}
```

- When the trigger fires, its message is recorded in the session as usual, and
  the turn runs `tools scripts triage-prs` with the input on stdin. No model
  call is made.
- The run appears in the session as one `bash` tool call, with its result.
- The Agent needs [Shell Code Mode](/capabilities/shell-code-mode/). The script
  must exist when the trigger is saved.
- No one is there to answer an approval. A call that needs approval stops the
  script, and the stop is recorded in the result.
- With `"wake_agent_on_failure": true`, a run that fails or stops hands its
  result to the Agent's model, which answers in the same turn. Without it, the
  run only records the result.
- With `"wake_agent_on_output": true`, a run that finishes cleanly and prints
  something hands its output to the Agent's model. A run that prints nothing
  ends without a model call. This makes a script a cheap sensor: a GitHub
  trigger on `check_run.completed` can scan every CI log and wake the Agent
  only when the scan prints a finding.
- On a trigger that runs in a channel conversation the script is a
  [check](#wake-the-agent-only-when-it-matters) before the conversation, so it
  needs `wake_agent_on_output`, `wake_agent_on_failure` or a `wake_if` question.
- Input strings are templates over the event, like the message. A string that
  is only one placeholder passes that value as is, so on a webhook trigger
  `{"pr": "{{payload.pull_request}}"}` gives the script the request's
  `pull_request` object; any other string, such as `"#{{payload.number}}"`, is
  rendered as text. A missing value becomes `null`.
- To make the trigger ask the model again, update it with `"script": {"script": ""}`.

## Wake the agent only when it matters

An event can match a trigger and still not be worth an agent turn: most
comments are chatter, most log scans are clean. Put a yes/no question in
`wake_if`, and the organization's [decision model](/providers/)
answers it before the agent's model is called:

```json
{
  "trigger_type": "github",
  "message": "New comment on {{github.repository}}#{{github.number}}:\n{{payload.comment.body}}",
  "wake_if": {
    "question": "Does this comment ask the maintainers to do something?",
    "threshold": 0.6
  }
}
```

The steps run from cheapest to most expensive, and each can end the event:

| Step | Cost | Ends the event when |
|---|---|---|
| `filter` | none | a condition does not match |
| `script` | no model call | it prints nothing, with `wake_agent_on_output` |
| `wake_if` | one short decision call | the probability of yes is under `threshold` (default `0.5`) |
| Agent | a full turn | |

- The decision model reads the question, the trigger's rendered message and
  what the script printed. It can only wake the agent or not: it approves
  nothing and picks no tools.
- **A check that breaks wakes the agent.** A failed script, a missing decision
  model or a timeout never hides an event.
- A checked event starts a session and counts as a run toward the
  [limits on event triggers](#limits-on-event-triggers).
- Each delivery shows the result as `wake_check`: `outcome` (`skipped`, `woke`
  or `failed`), the reason, the question, the score and the threshold. To run a
  skipped event again, [fire the trigger with the event](#fire-a-trigger-with-an-event).
- Schedule, webhook, GitHub and MCP event triggers take `wake_if`. Remove it by
  updating the trigger with `"wake_if": {"question": ""}`.
- Do not use a question for events that must never be missed, such as security
  alerts or a red main branch. A model can answer wrong; a `filter` or a script
  cannot.

```bash
everruns agents triggers update --agent-id agent_01h9 --trigger-id trg_01h9 \
  --wake-if '{"question":"Does this comment ask the maintainers to do something?"}' \
  --reason 'Skip comments that need no answer'
```

On a trigger that [runs in a Slack conversation](#run-in-a-slack-conversation),
the check runs in a small session of its own. Only an event that passes, or
whose check broke, is posted into the conversation, with what the script
printed. Skipped events leave no trace there.

## Run in a Slack conversation

A schedule trigger can run in a conversation of one of the Agent's own
[Slack](/capabilities/slack/) channels instead of a session of its own, such as
a 07:00 briefing in the direct message where a person already talks to the
Agent. Set `target_channel_id` and `target_binding_key` on create or update:

```json
{
  "trigger_type": "schedule",
  "cron_expression": "0 7 * * *",
  "timezone": "America/Chicago",
  "message": "Morning briefing",
  "target_channel_id": "appchan_01933b5a000070008000000000000001",
  "target_binding_key": "slack:user:U0123ABCD"
}
```

- The binding key names the conversation the way the channel keys its
  sessions: `slack:user:{user_id}` on a `per_user` channel (a direct message
  with that person) or `slack:channel:{channel_id}` on a `per_channel` channel
  (a top-level post).
- Each run lands in the session a Slack message from that conversation would,
  so the run and the conversation share one history. The first run creates and
  binds it, even before the person has written, and opens the direct message.
- The run posts its replies there like an answer to a Slack message, and the
  Agent's `send_message` reaches the same conversation. Posts are top-level,
  never in a thread.
- Only the Agent's own Slack channel can be targeted, by someone who can manage
  the Agent. If the channel is disabled, retired or no longer keys sessions
  that way, the run fails and its delivery records why. It never falls back to
  a session of its own.
- `session_mode` does not apply. A `script` or `wake_if` decides
  [before the conversation](#wake-the-agent-only-when-it-matters) hears of the
  event. Update with `"target_channel_id": ""` to remove the target.

A GitHub trigger can run in a conversation the same way. Point it, the Agent's
schedules and the channel itself at one conversation and the Agent has a single
session for everything, an inbox: an event that arrives while the Agent is busy
is its next message there, not a parallel session that cannot see the first. A
coordinator that hands work to other agents should run this way, so two events
about the same problem never start two pieces of work.

```bash
everruns agents triggers update --agent-id agent_01h9 --trigger-id trg_01h9 \
  --target-channel-id appchan_01h9 --target-binding-key slack:channel:C0123456789 \
  --reason 'CI failures go to the #ops conversation'
```

## Migrated App Schedules

The retired App model allowed `schedule` channels. Everruns migrated Agent-bound schedules to Agent triggers and preserved their cron expression, timezone, session mode, message, execution identity, and history.

Agent triggers, webhook triggers, and session schedules solve different problems:

- use an **agent trigger** when an agent should wake itself on a recurring schedule;
- use a **webhook trigger** when an external HTTP request should invoke an Agent; and
- use a **session schedule** when the current conversation should continue later.

## Completion check

A trigger or schedule session has nobody watching it, so a turn that ends on
"Submitting the review now" without making the call would be lost. By default
(`completion_check: "unattended"`), when such a turn used tools and is about to
finish, the agent's own model reviews whether the request was done. If the work
is still in progress, an automatic continuation is added to the same turn and
the agent carries on. A turn that stops with no final answer at all (it ran
tools and then said nothing, or hit its output limit) continues the same way,
without a review. It is labeled as automatic, never as the person's words,
and is bounded per input in turns, tokens and time.

Set it on the agent:

```json
{ "completion_check": "always" }
```

`always` checks chat sessions too, and also reviews a final answer that used
no tools, so "Running the tests now" with no call made continues as well. `off`
never checks. Each review records a
[`turn.completion_checked`](/event-reference/#turncompletion_checked) event.

## See also

- [Slack Integration](/capabilities/slack/), publish an Agent to an inbound messaging endpoint.
- [Session participants](/features/session-participants/), understand the host agent used by a trigger-created session.
- [API reference](/api/), exact trigger schemas and responses.

### Schedule retry behavior

Platform scheduled agent triggers use the durable task ID as their dispatch
identity. Retrying that task returns its committed session and input rather than
starting another invocation. An interrupted dispatch rolls back its local records
and can retry. A later scheduled occurrence and a manual fire remain new
invocations.

Activity scheduling persists the queued task, execution record and next-trigger
time atomically. These guarantees concern dispatch, not exactly-once side effects
inside tools or external services; tools still need their own idempotency keys.
Server and worker must both be upgraded with the associated database migration.

## Investigate a trigger

Use `everruns agents triggers runs list` with `--agent-id`, `--trigger-id`,
`--from`, `--to`, `--limit` and the previous page's last ID as `--before`.
Delivery history uses `everruns agents triggers deliveries list` with the same
filters. Histories identify authenticated manual requesters and resulting sessions
when recorded; input-message links locate the specific turn in a shared session.
Delivery records are retained for 90 days. Earlier pruned history and unrecorded
actors remain unavailable.

Platform Chat can use these same reads. It can also read a session's follow-up
schedules with `everruns sessions schedules list --session-id <id>` and inspect
one with `everruns sessions schedules get --session-id <id> --schedule-id <id>`.

Disabling a trigger tears down its durable execution history. Use delivery
history to investigate retained events across disabling and re-enabling. Older
`schedule` delivery labels that could also have been manual fires are reported
as `unknown`.
