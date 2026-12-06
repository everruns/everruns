---
type: Decision
title: "Slack Agent Actions"
description: "Why approvals, task progress, and the second-identity problem are one missing capability, and how the existing pause-and-consent machinery supplies the approval half."
tags:
  - everruns
  - integrations
  - slack
  - messaging
  - capabilities
---

# Slack Agent Actions

## Abstract

Three limits were recorded against the Slack integration after the agent surface
landed: an agent cannot ask for approval with a button, task progress is not
rendered into Slack, and reaching the Slack API at all requires attaching an MCP
server with a second bot token.

They are one problem. **An agent cannot act on its own Slack channel using that
channel's identity.** Everything else follows from that, and the approval half
needs no new protocol — Everruns already has a pause-and-consent mechanism used
twice, and Slack is simply a third client for it.

This concept records that framing and the resulting shape. It supersedes the
"Future: Platform Tools" note in
[Messaging Integrations](messaging-integrations.md), which recorded the gap
without a design.

## The three limits, restated

| Recorded as | Actually |
|---|---|
| No approval buttons | Slack cannot render a pause-and-consent card, and no endpoint receives the click |
| Progress is per-turn, not per-task | Task state is already reachable; nothing renders or updates it in Slack |
| Two identities | No native capability resolves the channel's own bot token, so MCP is the only route |

## Decisions

**A native `slack` capability, resolving the channel's bot token.** A session
created by a Slack channel carries a structural channel binding. The capability
resolves the bot through that binding and the session's organization, never
through mutable tags. Two Slack channels on the same Agent can therefore use
different bots. It acts as the bot the user already invited —
no second token, no second set of scopes to rotate, and the agent's Slack
identity matches the one answering in the thread.

Standalone Framework hosts can also authorize a conversation explicitly through
[`SlackActions`](../../crates/everruns/src/slack.rs). The model instructions must
describe this host binding as well as Slack-created sessions; otherwise the model
can refuse a valid bound action before calling a tool. User-supplied identifiers
never grant access, and the invoker still checks the bound channel and thread.

**Exact message references are part of the model view.** Slack actions address
messages by their platform timestamp, including its fractional digits. A received
message's wall-clock time cannot reconstruct that identifier. The Slack capability
renders the ingress channel and message reference alongside the message in the
prompt, without changing stored text or exposing unrelated metadata. See the
[model-view provider](../../crates/capabilities/src/capabilities/slack/model_view.rs).
Slack argument and permission failures remain actionable tool errors so the agent
can correct its request rather than receiving a generic internal failure.
Generated installs request reaction permission; existing installations require
renewed Slack consent before their bot token can use it.

**File delivery uses the session filesystem.** The upload tool can send an
existing file's bytes without putting them in model arguments. Both inline
text and stored files use the same size cap, bot identity, and trusted
originating-thread check. The model sees the thread root separately from the
timestamp of an individual reply. Installations need the bot's file-write
scope to deliver files.

**Files ride on `send_message`; the upload tool names no destination.** An
explicit agent lists session paths in `send_message`'s `files`, so text and
files are one call and every surface gets them: Slack uploads them into the
same thread right after the text (the text goes first because its timestamp is
the editable message reference), web chat renders them from the
`conversation.message` event. A file failure after the text is reported as
partial delivery so the agent does not resend the text. `slack_upload_file`
stays for direct agents, which have no `send_message`, and no longer takes
`channel` or `thread_ts`: the model only ever copied back values the control
plane then had to verify, so the host fills them from trusted ingress instead.

This is the first real use of `Capability::tools()` by a channel adapter, which
the parity requirements anticipated and no adapter had exercised.

Rejected: keeping the Slack MCP server as the supported answer. It works, and it
should keep working for anything exotic, but it makes the common cases
(acknowledge with a reaction, update a status message) cost a credential the
operator must provision, scope, and rotate separately from the one they already
gave us.

**Approvals reuse the existing pause-and-consent machinery, and do not invent a
protocol.** `setup_connection` and `url_elicitation`
([Client Hints](../runtime-resources/client-hints.md)) already establish the
shape: a client declares a hint, a tool that needs a human emits a synthetic
tool call, the session moves to a waiting state, the client renders the
interaction and posts the decision back, and the turn resumes.

Slack becomes a third client of that pattern. The Slack channel declares the
hint when it creates a session; the delivery adapter renders the request as Block
Kit; the click arrives at a new interactivity endpoint and posts the decision.

The degradation path is already designed and is exactly today's behaviour: a
channel that does not declare the hint gets no pause, the tool result carries the
reason, and the model asks in prose. The client-hints concept states the reason
to keep it that way — "pausing a turn on a card nobody draws just burns the
tool-result timeout."

**Progress is rendered by the delivery adapter, not narrated by the model.**
`session_task_registry` is already on `ToolContext`, so task state is reachable
today; the gap is that nothing turns it into a Slack message. Having the model
narrate its own task list is unreliable and costs tokens on every turn. The
adapter posts one status message and `chat.update`s it as tasks settle, using
the correlation metadata already stamped on posted messages.

## Who may approve

The interactivity endpoint is unauthenticated in the same sense the events
endpoint is: Slack signs it, nothing else does. That makes authorization a
design decision rather than a detail.

A click must be bound to **both** the specific pending tool call and an
identified Slack user. Binding only to the tool call means anyone who can see
the channel can approve consequential work — the "capability follows the channel"
posture that external analyses of comparable products have flagged as the weak
point. The approving user's identity is recorded on the decision regardless of
policy, so an approval is always attributable after the fact.

Whether approval is restricted to the requester, to an allowlist, or open to any
channel member is per-channel configuration. The default should be the
requester, because that is the only choice that is never surprising.

## Generative UI buttons

An Agent with the A2UI capability can answer in Slack with a card: Everruns turns
its `a2ui` surface into Channelkit's rich message, which Slack draws as Block Kit
(headers, field rows, a native table, buttons). A button whose A2UI event carries a
`userMessage` posts that message back into the conversation **as the person who
clicked**, exactly as if they had typed it. It grants nothing a channel member
could not already do by typing, so it needs no separate approval policy, and it is
not a way to answer a pending tool approval.

Three rules keep it that way. The button value names the session it was posted
for, and the click is refused unless that session belongs to the org and is bound
to the same Slack channel endpoint. Slack shows the exact message in a
confirmation whenever it differs from the button's label, so nobody sends text
they did not read. After a click the buttons are replaced with a note naming who
sent what, so a decision is not taken twice. Link buttons only accept `https`
URLs. A reply whose surface does not parse, or a tree with nothing drawable, falls
back to the plain Markdown reply.

## Shape

```
Agent needs a decision
  └─ request_approval tool → synthetic tool call, session waits
       └─ Slack delivery adapter renders Block Kit buttons in the thread
            └─ human clicks
                 └─ POST /v1/channels/{channel_id}/slack/interactivity   (Slack-signed)
                      └─ resolve to the pending call + the clicking user
                           └─ authorize, record who decided
                                └─ post the decision → turn resumes
```

The endpoint mirrors the events endpoint: same signing secret, same unscoped app
lookup, same generic 404 for anything not published.

## Sequencing

The capability is the foundation; both other items need it to reach Slack as the
bot.

1. Native `slack` capability with the channel's bot token. **Landed (EVE-1024).**
2. Interactivity endpoint, manifest `settings.interactivity.request_url`, and
   the approval hint — the approval path end to end. **Landed (EVE-1025).**
3. Task progress rendering in the delivery adapter. **Landed (EVE-1026).**

## What landed for step 1

One decision the abstract above did not anticipate: **the action crosses the
process boundary, not the token.**

The agent loop runs in the worker; `bot_token` lives in the endpoint row the
control plane owns. Handing the worker the token would put a long-lived
workspace credential in the process that also evaluates model-chosen tool
arguments, and would need a second Slack HTTP path beside the one
`channels::slack::delivery` maintains. So `SlackActionInvoker` is a seam: the capability
names an action, the control plane resolves the endpoint and performs the call,
and only the outcome comes back. The token never leaves the control plane in
either deployment — in-process it is read directly, remote it is used behind the
`InvokeSlackAction` RPC.

An invoker is **bound to one org and one session at construction**, the way
`platform_store(org_id, session_id)` is. A capability holds only the handle it
was given, so there is no argument it could vary to reach another session's
endpoint. Org scoping is then structural rather than a check: the session read
is `get_session(org_id, session_id)` and the channel read is scoped to the same
organization.

Resolution requires `sessions.channel_id`. The structural FK is authoritative;
mutable routing tags cannot grant bot actions. The channel must be
`ChannelType::Slack` and live, so a session that came through another channel
never falls through to a sibling Slack channel — the wrong-bot bug that
channel-bound resolution prevents.

Mutating actions are also bound to the conversation recorded by trusted Slack
ingress metadata. Model-selected alternate channels, channel-level uploads, and
configured endpoint/channel mismatches fail before any Slack API request.

Errors cross as a closed enum, not a message string. The capability renders "this
session did not come from Slack" as a tool error the model should act on and a
transient fault as an internal error, and telling those apart must not depend on
parsing prose. An unrecognised kind — a control plane newer than the worker —
reads as transient, so a worker never tells a model something false about its
session.

The channel-neutral posting tool now reaches the same action service and binds
to the conversation of the triggering input. It lets the agent compose messages
without granting arbitrary-channel posting. The action returns Slack acceptance
and an editable message reference; credentials still stay in the control plane.
See [Messaging Integrations](messaging-integrations.md).

### Degradation

An adapter with no route to the control plane provides no invoker, and the tools
fail closed with the same reason a non-Slack session gets. That is the designed
answer rather than a gap: a capability that cannot resolve an endpoint must not
act as any other endpoint's bot.

## What landed for step 2

The abstract above assumed approvals would reuse the *synthetic tool call*
variant of pause-and-consent that `setup_connection` and `url_elicitation` use.
They do not need to, because `soft_approval` does not work that way.

`request_approval` is a real tool the model calls, and the model **ends its turn
on it**. The pause is answered by the user's next message, not by a client
posting a decision into a waiting turn. There is no turn to hold open, so there
is no synthetic call to emit and no `waiting_for_*` state to enter.

That makes the Slack half smaller than the shape above implies, and better:

- The delivery adapter turns a waiting `request_approval` into Block Kit buttons
  when the session declares the `slack_approval` hint.
- A click posts an ordinary user message on that session. The turn resumes
  through the path that already exists.

The verified interaction records one org audit row for the consumed card after
the decision message is admitted. It names the Slack workspace and user in the
row's details; that external identity is not a management-user UUID. The
session message also keeps its `ExternalActor` for the conversation. Tool-call
audit rows remain separate from the provider click record.

### Authorization

The binding rides in the button's `value`: session, requester, turn, and the
action as it was worded on the card. Slack echoes it back unchanged and covers
it with the same signature as the rest of the request, so a viewer cannot edit
another person's button and a forged POST does not verify. The requester is
stamped at render time, so the click-time check is an equality test rather than
a lookup that could race the session.

Three refusals, all fail-closed:

- a clicker who is not the requester (the default policy; the refusal is
  ephemeral and visible, and nothing is recorded),
- a card whose binding names a session in another org, or a session belonging to
  a *different Slack endpoint on the same app* — one agent can carry two, and a
  click on one must not answer a pause raised through the other,
- a card with no requester to bind to, which nobody may answer rather than
  everybody.

### Double clicks and stale cards

Answering rewrites the card in place and drops its buttons, so a second click
has nothing to hit. That is bookkeeping avoided rather than bookkeeping added.

### Degradation, again

A session without the hint gets no card: the ask is posted as prose and answered
in prose, which is exactly today's behaviour. So is a card whose binding will not
fit in Slack's 2000-byte action value — a card whose click could not be
authorized is not drawn at all.

## Files

- `crates/contracts/src/runtime/capabilities/` — capability registration
- `crates/contracts/src/runtime/tool_context.rs` — `session_store`, `session_task_registry`, the services a Slack capability needs
- `crates/server/src/channels/slack/events/` — webhook, manifest, and the future interactivity endpoint
- `crates/server/src/channels/slack/delivery/mod.rs` — delivery adapter and progress rendering
- [Client Hints](../runtime-resources/client-hints.md) — the pause-and-consent mechanism this reuses
- [Slack Integration Modernization](slack-modernization.md) — where these three limits were recorded

## What landed for step 3

The summary is **derived, never narrated**. `task.created` and `task.updated`
already carry real task state, so the delivery adapter folds them into a
per-turn accumulator and renders it. The model is never asked to report its own
progress: it forgets, it invents, and it costs tokens on every turn to put a
machine-checkable fact behind a probabilistic step.

**One message, updated in place, on a shared rhythm.** Events fold in and set a
dirty flag; the delivery loop's existing 500 ms flush tick decides when to push.
That is the same cadence the streaming work established (EVE-974) rather than a
second one, which is also the answer to the ordering question the abstract
raised: a task summary and an open reply stream are two writers on one thread,
and one rhythm keeps them predictable. Update volume is bounded by time, not by
fan-out, so twenty workers settling at once cost one `chat.update`.

An update that does not change the rendered text does not mark the summary
dirty, so a task reporting only a `state_detail` change costs no Slack call at
all. That is why the accumulator takes the three rendered fields rather than the
whole `SessionTask`, whose spec, artifacts and heartbeats churn constantly.

**Nothing rendered when nothing is delegated.** An agent that simply answers
never populates the accumulator, so no status message is ever created.

**A turn can end with tasks still running** — a background task outlives the
turn that spawned it. The final push says so explicitly rather than leaving a
message that reads as live forever.

Naming is the useful part of a small fan-out and noise in a large one, so tasks
are named up to five and reported as counts beyond that, with the exceptions
(failed, canceled, awaiting input) ordered first because that is what a reader
is scanning for.

## Private approval delivery

Channels may opt into requester-only ephemeral cards with `private_approvals`.
Visibility is recorded in the signed card binding, so a later configuration
change cannot cause the click handler to publish private contents. Private cards
carry the original channel/thread destination because an ephemeral message
identifier is not a public thread root. Missing recipients, oversized bindings,
and delivery failures fail closed rather than posting the question publicly.
The existing tenant, requester, turn and single-use checks remain authoritative.

Slack does not persist ephemeral cards across reconnects and `chat.update` cannot
edit them. Resolution uses the signed interaction’s short-lived Slack callback,
without storing the callback URL or following redirects. Missing/expired callbacks
leave a cosmetically stale card, not reusable consent. A user with session access
can answer the durable pending request in Everruns if the card disappears; a
restart does not promise to recreate an ephemeral card. This is card visibility,
not end-to-end private conversation delivery: subsequent agent output follows the
existing channel policy.
