---
type: Specification
title: "Slack Bot Integration"
description: "Slack channel: per-agent Slack app, webhook flow, session routing, delivery, and security review."
tags:
  - everruns
  - integrations
  - slack
  - messaging
---
# Slack Bot Integration

## Abstract

Slack integration allows deploying agents as Slack bots. Each enabled Slack channel connects one Slack App with its own identity, name, and avatar. The owning Agent selects the harness. The channel binds a Slack workspace with signing secret verification and configurable session strategies. Setup is streamlined via per-channel manifest generation.

Slack is the reference implementation for the [messaging integrations](messaging-integrations.md) channel abstraction layer. It uses `InboundChannelEvent` for platform-agnostic message parsing, `build_session_routing_tag()` for session routing, `ThreadContext` for participant tracking, and `SlackDeliveryAdapter` implementing the `ChannelDeliveryAdapter` trait.

## Architecture

```
Per-channel manifest (recommended):
  Publish the channel        -->  webhook endpoint goes live (required first)
                              |
  UI "Create Slack App"  -->  GET /v1/channels/{channel_id}/slack/manifest  (returns YAML + create URL)
                              |
  Opens Slack "Create from manifest" with pre-filled scopes + bot user
  + event_subscriptions (Slack verifies request_url on save)
                              |
  User copies signing_secret + bot_token back to Everruns

Slack Events API         -->  POST /v1/channels/{channel_id}/slack/events  (uses channel secret)
                              |
                              +-- Verify HMAC-SHA256 signing secret, ack within 3s
                              +-- Channel host (in the background):
                                  +-- Dedup on the message ts (channel_seen)
                                  +-- Find or bind the conversation's session
                                      (channel_bindings, per session_strategy)
                                  +-- Relevance policy, thread backfill on a new session
                                  +-- Create user message (starts the turn)
                                  +-- Deliver the turn's events to Slack, resumable
                                      after a restart (channel_pending_deliveries)
```

Slack runs on the shared channel host ([Channels](channels.md), "Server on the host"). The route only resolves the channel row, verifies the signature and acknowledges; `channels::slack::host` is the Slack driver and per-turn planner.

## Design Decisions

- **One Slack App per enabled Slack channel**: Each channel has its own credentials and endpoint identity. Multiple Slack channels can share the owning Agent's harness.
- **Per-channel manifest generation**: The manifest endpoint generates a YAML with correct scopes, bot user, and `event_subscriptions`. The webhook URL is fully determined by the channel's public ID before the Slack app exists, so it can be declared up front; the real constraint is ordering, since Slack verifies `request_url` when the manifest is saved. That is why the endpoint serves published channels only — publish, then create the Slack app. (An earlier revision of this spec claimed `event_subscriptions` "requires a live webhook URL, must be configured after publishing" and therefore omitted it. The live-URL part is right, the conclusion was not: the fix is ordering, not manual setup.)
- **Agent surface is one boolean, resolved per event**: `SlackChannelConfig.agent_surface_enabled` adds Slack's agent pane *alongside* the channel bot rather than replacing it, so it is not a third `reply_mode` or a separate channel type. One app serves both surfaces and the event says which: a DM (`channel_type: "im"`) is the pane, an `app_mention` is a channel thread. Recovery has no event and falls back to the channel id, since Slack DM ids start with `D` — both paths go through `classify_surface` so they cannot disagree. Pane sessions force `per_thread` (a pane conversation is a thread); rejecting `per_channel`/`per_user` at config time would be wrong because the same app still serves channels. Enabling it needs a manifest update *and* a workspace reinstall, because `assistant:write` is a new scope. New apps use `features.agent_view`; `assistant_view` is the legacy spelling Slack is deprecating.
- **Streaming is a pane behaviour, probed not required**: `ChannelDeliveryAdapter::streaming()` returns `Some` only where the platform supports progressive delivery, and the dispatcher streams only for `SlackSurface::Pane` — token-by-token into a shared channel is not wanted. A stream is per output message (`chat.startStream`/`appendStream`/`stopStream`), so a turn with three messages is three streams. Every terminal state, cancellation included, closes any stream still open. `sent` is claimed under the delivery lock before the network call so two concurrent flushes cannot transmit the same text twice — found against a real workspace, where the 500ms flush tick overlapped an event-driven flush. `chat.startStream` needs only `chat:write`, but requires `recipient_user_id`/`recipient_team_id` when streaming into a channel.
- **Endpoint-scoped route**: Slack is keyed by channel ID at `POST /v1/channels/{channel_id}/slack/events`. The Agent selects the harness. The channel defines the signing secret and session strategy.
- **Unauthenticated**: Webhook and manifest requests come from Slack or the browser. Security is via Slack signing secret verification (HMAC-SHA256), not API key auth.
- **Ingress lookup**: the channel resolver finds the owning organization from the channel public ID, then verifies that channel’s signature before accepting webhook data.
- **Session binding**: A conversation is one row in `channel_bindings` under the key `slack:thread:{ts}`, `slack:channel:{id}` or `slack:user:{id}` depending on the session strategy (the pane is always a thread). The first writer wins, so two first messages of one thread cannot start two sessions. The keys are the routing tags sessions carried before the host; migration 217 bound every existing conversation under them.
- **Response delivery**: The webhook acks Slack immediately (<3s) and hands the event to the channel host, which follows the session's events (live, with replay from the input message) and delivers each turn through one `TurnDelivery`, with no fixed deadline. Posts are retried with exponential backoff (3 attempts) on transient failures; non-retryable errors (invalid token, channel not found) fail immediately. What a turn looks like (stream and status in the pane, approval cards for the requester, the session link) is the Slack planner's per-turn choice.
- **Agent-surface status and title** (EVE-975): in the pane, `turn.started` sets a generic thinking status, `tool.started` replaces it with whatever `everruns_platform::exposure::public_tool_activity_text` allows for the channel's `tool_visibility` (`None` narrates nothing, `Generic`/`Narrated` show the configured safe text — never a tool name), and any terminal turn event clears it. Running tools are counted, so one of two finishing does not clear the line early. `session.title.updated` pushes the agent's title to the thread; an inbound `agent_session_title_changed` writes the user's rename back to the session, scoped like the stop button and suppressed when it matches the stored title so the two directions cannot echo. Both calls go through the `ChannelAgentSurface` capability probe and are advisory — a failure is logged, never fatal to the turn.
- **Recovery**: A turn's owed delivery is a leased row in `channel_pending_deliveries`. The host's recovery loop claims expired leases, resolves the channel row again (a deleted or disabled channel drops it) and resumes the turn from the last event it delivered, so several server instances resume each delivery once.
- **Where an explicit post lands** (2026-12-18): `send_message` without `reply_to` answers in the thread of the input its turn started from. When a newer signed Slack input from another thread reached the session, the post is refused with both threads named and the agent passes `reply_to`; it no longer guesses the newest thread, which put one person's answer under another person's question. A turn that carries on earlier talk (thread result, continuation, reaction, platform notice) answers in the newest Slack thread whatever the binding; schedules, triggers and webhooks start new talk and post top-level in channel-bound sessions. `reply_to: "channel"` lets any turn start new talk at the top of a channel-bound conversation (a daily report that came due in a turn a threaded message started had landed in that thread); a per-thread session refuses it, since a new top-level message there starts a thread no session follows. See `resolve_post_context` in `crates/server/src/channels/slack/actions/post_message.rs`.
- **User message edits**: Channelkit's authenticated `Updated` event is admitted as a new user input in the original conversation. The input explicitly says it replaces the earlier message text; persisted history is append-only, so completed actions are not undone. Each edit uses its Slack event ID for retry deduplication while keeping the original message timestamp for routing and reactions. Edits follow the same response policy as new messages, steer a running turn through normal intake, and start a new turn when idle. Bot edits, deletions, and display-only changes (such as link unfurls with unchanged text/files) do not prompt the agent. HTTP and Socket Mode use the same rule.
- **Slack event dedup**: Slack sends both `app_mention` and `message` events for @mentions, and resends on a slow ack. The host records each message ts per channel (`channel_seen`) and drops a second sighting before any session work.
- **Thread context injection**: When the bot is first mentioned mid-thread (`PerThread` strategy, new session, `thread_ts` present), prior messages are fetched via Slack's `conversations.replies` API and injected as `input.message` events (without triggering agent workflows). This gives the agent full conversational context. Bot messages become assistant-role; human messages get user-role with `ExternalActor` attribution. Failures are non-fatal, the agent proceeds without history. Required scopes (`channels:history`, `groups:history`, `im:history`, `mpim:history`) are already in the manifest. Fetching follows `response_metadata.next_cursor` to the end of the thread rather than reading one 100-message page, and injects at most `THREAD_BACKFILL_MAX_MESSAGES` (500), keeping the newest. When the cap or a mid-thread API failure truncates the history, a `System` message stating so is injected ahead of it, so the agent never reads a window as the whole thread. `PerChannel` and `PerUser` sessions are deliberately not backfilled: they outlive any single thread and accumulate their own history, so backfill would re-inject a thread they already hold context for.
- **Stop button**: `agent_session_stopped` cancels the turn running in the pane thread. This is the first inbound *control* signal from Slack rather than a message, so its blast radius is deliberately fixed: it can cancel the resolved session's turn and nothing else — no resume, retry, or mutation. Authorization is the lookup: bindings are per channel row, so a thread owned by another channel resolves nothing and the stop is dropped. Cancellation goes through the same `cancel_session_turn_for` the app API endpoint uses, which reads the session's terminal state first — so a stop for an already-finished turn is a no-op rather than an error, and a completed turn is never race-flipped to cancelled. The in-thread confirmation is the `turn.cancelled` terminal notice (see Terminal-state notice), not a separate post.
- **Thread context**: Each session carries a persisted `ThreadContext` (session KV key `channel:thread_context`) holding the thread's participants and, when the pane reports it, the channel the user is currently viewing. Participants accumulate across messages and survive a restart; the `channel_context` capability renders both as the leading *conversation context* of each turn, not as system prompt, because participant names and the platform's view report are external user-controlled strings. `app_context_changed` updates the record rather than emitting an event per change — the pane reports a new context on every navigation. The view line names the channel id and states plainly that the agent has not been granted access to it, because the platform reports where the *user* is, which the agent may have no tool to read; the id is deliberately left unresolved for the same reason. The key is reserved from the agent-facing `kv_store` tool, so a session actor cannot forge its own participants or view.
- **Cards skill** (2026-12-18): the Slack capability (and its model-view twin) contributes a read-only `slack-cards` skill and depends on `skills`, so every Slack agent can load how to write a report, count, summary or decision as one `a2ui` card (List, Table, Badge, Button; Chart shows as a table) instead of carrying that guidance in its own instructions. The skill text lives in `crates/capabilities/src/capabilities/slack/cards.md`; an integrations test renders its example through `channelkit_ui::rich_message` so the taught shape cannot drift into one that falls back to plain text.
- **Message rendering**: Replies post as Slack `markdown` blocks, not as raw `text`. Agent output is Markdown; Slack's `text` field is `mrkdwn`, a different and much smaller language in which tables, headings, nested lists and fenced code with language hints all degrade. `text` stays populated as the notification fallback (capped at `SLACK_TEXT_FALLBACK_LIMIT`, since it is never rendered when `blocks` are present). A reply past Slack's 12,000-character block limit is split across blocks on line boundaries, and a split landing inside a fenced code block closes the fence and reopens it with a bounded copy of its info string, so both halves still render as code without allowing attacker-sized continuation prefixes. Outbound source text is capped at one full 50-block Slack message; only content beyond that high-water mark is truncated, bounding payload construction before any network await. Fence continuation markers can make the final blocks spill into a second API call. Markdown that Slack's renderer still will not honour (deeply nested structures, inline images) is passed through unmodified rather than rewritten: any normalization we apply is a lossy guess against a renderer that keeps improving, and the raw Markdown is what a user pasting it elsewhere expects. Two exceptions, both in the shared builder `everruns-integrations` `slack_channel/markdown.rs` that the server and Framework drivers (and file comments, updates and streams) all use: broadcast tokens (`<!here>`, `<!channel>`, `<!everyone>`) become plain text, because model output may be steered by untrusted input (TM-SLACK-015), and the channel runtime holds back an unclosed trailing `<...` between stream appends so a token split across deltas is still seen whole; and a post Slack rejects as `invalid_blocks` (one unknown user-group mention fails the whole block) is resent once as plain `text`, so the reply degrades instead of disappearing. Hand-built Block Kit is never retried that way. The Slack capability prompt states what the `markdown` block drops or changes (mentions as `<@ID>`, images as links, no HTML/footnotes/math, headings to level 4), measured against Slack in 2026-11.
- **Message correlation**: Every posted reply carries `chat.postMessage` `metadata` with `event_type: everruns_agent_reply` and an `event_payload` naming the session and input message. This is a durable key from a Slack message back to the run that produced it, replacing tag-string heuristics, and makes `message_metadata_posted` available later.
- **Suggested prompts come from conversation starters** (EVE-978): the manifest's `features.agent_view.suggested_prompts` is filled from the exposure's resolved starters — the agent's when it has any, otherwise the harness's — via `everruns_platform::exposure::resolve_starters`. The source question had five candidates and this one wins because the field already exists and is already authored: `agents.starters` and `harnesses.starters` were added for Platform Chat, so the usual objection to an explicit field ("one more thing to fill in, and it will be left blank") does not apply — anything configured for Platform Chat reaches Slack for free, and the two surfaces cannot drift because they share one resolution rule. The rejected alternatives: the agent card is written for operators rather than end users and is usually empty; the harness alone says nothing about *this* agent (it survives only as the fallback); generating prompts from configuration is unpredictable exactly where a bad first impression is most expensive. **Nothing authored emits no `suggested_prompts` key at all** — Slack renders an empty pane, which is deliberate: a generic prompt nobody wrote is worse than no prompt. Slack renders at most four (`SLACK_SUGGESTED_PROMPT_MAX`) while Platform Chat allows eight, so the list is capped rather than the starter limit lowered. A starter carries one `text`, which becomes the prompt's `message` verbatim — that is what Slack inserts into the composer — while `title`, the tappable chip, is truncated to `SLACK_SUGGESTED_PROMPT_TITLE_MAX` for legibility. This is the manifest half only; the runtime `assistant.threads.setSuggestedPrompts` call is not wired, because a manifest-declared list needs no per-thread API call. When endpoints land (EVE-1003) an endpoint-level override is strictly additive on top of this resolution order.
- **Replies follow the agent's Communication setting, not the endpoint**: the per-endpoint `reply_mode` (`all_messages` / `tool_only`) and its `channel_post_message` tool were removed in favor of [Explicit Communication](explicit-communication.md). For a `direct` agent the dispatcher forwards completed, non-commentary assistant messages. For an `explicit` agent it ignores assistant output; `send_message(message)` resolves the trusted input conversation through the endpoint action service, posts as the endpoint bot, and returns a delivery receipt with the Slack timestamp, which the dispatcher observes without posting again. Task progress, approvals, and pane status are unchanged. Posting is an at-most-once side effect under durable Act; ambiguous network failures are not blindly retried. There is no automatic `On it.` acknowledgement: the agent decides what to say. Migration `204_agent_communication.sql` moved endpoints that used tool-only mode onto their agent as `communication = explicit`, and stored `channel_post_message` calls still read as sent messages.

## Channel Config

See `crates/server/src/domains/agent_channels/record/slack_channel.rs` for `SlackChannelConfig` struct.

Key fields:
- `signing_secret`: Slack app signing secret for HMAC-SHA256 verification
- `bot_token`: Slack Bot OAuth token (`xoxb-...`) for sending responses
- `channel_id`: Optional channel to listen on
- `team_id`: Slack workspace ID
- `session_strategy`: `per_thread` (default), `per_channel`, `per_user`
- `stuck_agent_notices`: on unless `false`; see [Stuck Agents](../runtime-resources/stuck-agents.md)

## Session Strategies

| Strategy | Tag Pattern | Behavior |
|----------|-------------|----------|
| `per_thread` | `slack:thread:{thread_ts}` | Each Slack thread = separate session |
| `per_channel` | `slack:channel:{channel}` | One session per channel |
| `per_user` | `slack:user:{user}` | One session per user. For an agent with things of the person's own (`person_bound`), direct messages only: each channel thread gets a session of its own, so what it read in private is not repeated in a channel (TM-AUTHZ-031) |

## Replies

| Agent `communication` | Slack-visible behavior |
|------|------------------------|
| `direct` (default) | Every completed, non-commentary assistant message is posted back to Slack |
| `explicit` | Only messages the agent sends with `send_message`; a turn that ends with nothing posted gets one short status notice |

## API

| Method | Path | Auth | Description |
|--------|------|------|-------------|
| POST | `/v1/channels/{channel_id}/slack/events` | Slack signing secret | Slack Events API webhook |
| GET | `/v1/channels/{channel_id}/slack/manifest` | None | Returns Slack App manifest YAML + create URL |

Channel management uses the authenticated Agent channel API.

## UI

Agent Integrations provides channel creation, Slack installation, manual credentials,
webhook URLs and publish/unpublish controls.

## Message Attachments

Slack messages can include file uploads (`files[]`) and legacy attachments (`attachments[]`, link unfurls, Canvas, Workflows, etc.). Both are processed into `InputContentPart` items appended after the text content:

- **Image files** (png, jpeg, gif, webp) with a `url_private` → `InputContentPart::Image(url)` (requires `files:read` scope)
- **Non-image files** (pdf, video, text snippets, etc.) → text description: `[Attached file: name (type)]`
- **Legacy attachments with `image_url`** → `InputContentPart::Image(url)`
- **Legacy attachments without image** → text summary from title/text/service_name/fallback fields
- **Empty attachments** (no usable fields) → skipped

Messages with only attachments (no text) are not dropped.

Future: a Slack file fetch tool could let agents pull file content on demand via `url_private` + bot token auth.

## User Identity

Slack user identity is carried via the channel-agnostic `ExternalActor` struct (see `crates/contracts/src/runtime/message.rs`). The Slack handler:

1. Resolves Slack user ID → display name via `users.info` API (requires `users:read` scope)
2. Populates `ExternalActor { actor_id, actor_name, source: "slack", metadata }` on the message
3. The `ReasonAtom` generically prefixes user messages with `[Name (slack:U0123)]` (`ExternalActor::speaker_label`) so the LLM knows who is speaking. The platform sender ID is included because display names are sender-chosen: an agent that acts only for one person (an owner approving an allow-list entry) checks the ID, never the name. Brackets and line breaks are stripped from the name so it cannot forge a second label.

Display name resolution uses an in-memory cache with:
- Successful lookups cached permanently (per instance lifetime)
- Permanent API errors (`missing_scope`, `invalid_auth`, etc.) cached as `None` to avoid repeated calls
- Transient network errors not cached (allow retry)

The API `Message` response includes `external_actor` (optional) so clients can display user identity for externally-originated messages.

This is channel-agnostic, any future channel adapter (Discord, Teams) populates the same `ExternalActor` struct and gets the same LLM prefix behavior.

## Manager workspace consent

Workspace consent is bound to the initiating browser and organization, with a
shared, single-use authorization transaction. Separate tabs keep independent
transactions. A wrong browser does not invalidate the original consent. The
server consumes a matching transaction before contacting Slack, including when
consent is declined or the exchange fails; retry by starting fresh. An API
restart does not reset pending or consumed state. Both the browser and the
server expire abandoned consent after thirty minutes.

The browser binding uses a host-only cookie with Secure, HttpOnly and Lax
SameSite semantics so Slack's top-level redirect can return it. Serve the
manager flow over HTTPS. See [manager consent](../../crates/server/src/channels/slack/provisioning/manager_app.rs),
[callback](../../crates/server/src/channels/slack/manager_connect.rs), and
[router regression coverage](../../crates/server/tests/domain/slack_install_integration_test.rs).

## Testing

Integration tests in `crates/server/tests/slack_integration_test.rs`:

- **Webhook tests** (always run): URL verification, signature rejection, session creation/reuse, bot message filtering, session strategies, manifest endpoint, replay attack prevention
- **Real Slack API tests** (require credentials): `chat.postMessage` (plain and `markdown`-block payloads, the latter read back via `conversations.history` to confirm Slack stored the block and the metadata), `users.info`, full webhook→session flow with real signing secret

CI runs all tests via `doppler run` in the `integration-test` job (PostgreSQL required). `real_slack_credentials()` always panics if any `TEST_SLACK_*` env var is missing, real-API tests never silently skip.

Doppler vars: `TEST_SLACK_BOT_TOKEN`, `TEST_SLACK_SIGNING_SECRET`, `TEST_SLACK_TEST_CHANNEL`.

## Files

- `crates/contracts/src/runtime/channel.rs` - Channel abstractions: `InboundChannelEvent`, `ChannelDeliveryAdapter`, `SessionRoutingStrategy`, `ThreadContext`, `build_session_routing_tag()`
- `crates/server/src/domains/agent_channels/record/slack_channel.rs` - `SlackChannelConfig`, `SessionStrategy` (converts to/from `SessionRoutingStrategy`)
- `crates/contracts/src/runtime/message.rs` - `ExternalActor` struct
- `crates/capabilities/src/channel_message_sender.rs` - Channel-neutral posting tool, sender contract, mode instructions and stored-tag normalization
- `crates/server/src/api/messages.rs` - API `Message` response includes `external_actor`
- `crates/server/src/channels/slack/events/` - Webhook endpoint, `parse_slack_inbound_event()`, manifest generation, signing verification, session routing via `build_session_routing_tag()`, user name resolution
- `crates/server/src/channels/slack/delivery/mod.rs` - `SlackDeliveryAdapter` (implements `ChannelDeliveryAdapter`) with retry
- `crates/server/src/channels/slack/host.rs` - Slack driver and per-turn planner on the channel host
- `crates/server/src/domains/agent_channels/ingress.rs` - Native channel resolution and publication checks
- `apps/ui/src/hooks/use-agent-channels.ts` - React Query hooks
- `docs/how-to/publish-to-slack.md` - User-facing setup guide
