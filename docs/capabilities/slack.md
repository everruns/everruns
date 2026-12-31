---
title: Slack
description: Deploy an Everruns agent as a Slack bot through an Agent-owned channel, and let it react, update messages, upload files, and look up users with the slack capability.
appliesTo: [framework, platform]
---

## Framework

Enable the `slack-actions` Cargo feature and bind application-owned services with `.slack_actions(actions)`. See [Framework services](/framework/slack-services/) for credentials, persistence and a complete real-model example. The remaining setup sections describe the hosted Platform.


<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="52.0" height="52.0" aria-hidden="true" style="float: right; margin-left: 16px;"><path fill="currentColor" d="M5.042 15.165a2.528 2.528 0 0 1-2.52 2.523A2.528 2.528 0 0 1 0 15.165a2.527 2.527 0 0 1 2.522-2.52h2.52v2.52zM6.313 15.165a2.527 2.527 0 0 1 2.521-2.52 2.527 2.527 0 0 1 2.521 2.52v6.313A2.528 2.528 0 0 1 8.834 24a2.528 2.528 0 0 1-2.521-2.522v-6.313zM8.834 5.042a2.528 2.528 0 0 1-2.521-2.52A2.528 2.528 0 0 1 8.834 0a2.528 2.528 0 0 1 2.521 2.522v2.52H8.834zM8.834 6.313a2.528 2.528 0 0 1 2.521 2.521 2.528 2.528 0 0 1-2.521 2.521H2.522A2.528 2.528 0 0 1 0 8.834a2.528 2.528 0 0 1 2.522-2.521h6.312zM18.956 8.834a2.528 2.528 0 0 1 2.522-2.521A2.528 2.528 0 0 1 24 8.834a2.528 2.528 0 0 1-2.522 2.521h-2.522V8.834zM17.688 8.834a2.528 2.528 0 0 1-2.523 2.521 2.527 2.527 0 0 1-2.52-2.521V2.522A2.527 2.527 0 0 1 15.165 0a2.528 2.528 0 0 1 2.523 2.522v6.312zM15.165 18.956a2.528 2.528 0 0 1 2.523 2.522A2.528 2.528 0 0 1 15.165 24a2.527 2.527 0 0 1-2.52-2.522v-2.522h2.52zM15.165 17.688a2.527 2.527 0 0 1-2.52-2.523 2.526 2.526 0 0 1 2.52-2.52h6.313A2.527 2.527 0 0 1 24 15.165a2.528 2.528 0 0 1-2.522 2.523h-6.313z"/></svg>

Start with [Build Agents for Slack](/integrations/slack/) for examples, a walkthrough, and setup. This page covers configuration and the Slack actions reference.

Everruns connects an Agent to Slack in two parts:

- A **Slack channel** owned by the Agent receives Slack Events API requests, routes each conversation to a session, and posts the Agent's responses back to Slack. This is how users talk to the Agent in Slack.
- The **`slack` capability** lets the Agent act in that conversation beyond replying: reactions, message updates, file uploads, and user lookups. See [Slack actions](#slack-actions).

## What You Get

- **Conversational agents in Slack**: Users interact with the Agent in channels, threads, direct messages, or Slack's agent pane.
- **Session routing**: Conversations map to sessions by thread, channel, or user.
- **No public address needed**: with Socket Mode, Everruns connects out to Slack; with a Request URL, it verifies each request with Slack's signing secret.
- **Async responses**: Everruns acknowledges Slack immediately and posts the Agent's response when it is ready.
- **Per-channel Slack bots**: Each Slack channel has its own Slack app, credentials, identity, and lifecycle.

## Before You Start

- Create an active Agent.
- Decide how Slack reaches Everruns; see [Socket Mode or Request URL](#socket-mode-or-request-url).
- Ask a Slack workspace administrator for permission to install an app.
- An organization administrator connects your Slack workspace once; see [Connect a Slack Workspace](#connect-a-slack-workspace).

## Socket Mode or Request URL

Each Slack channel picks how Slack delivers messages, under **How Slack reaches Everruns** in the channel editor:

- **Socket Mode**: Everruns opens a connection out to Slack and receives messages over it. It needs no public address, so it works on your own computer behind a home router or a firewall. The channel needs an app-level token (`xapp-...`) in addition to the bot token. New channels default to Socket Mode when the Everruns page is not served over public HTTPS.
- **Request URL**: Slack sends each message to Everruns over HTTPS. Set `PUBLIC_APP_URL` to a public HTTPS origin and restart Everruns. On your own computer, `everruns docker up --tunnel tailscale` gives the instance a stable public address and sets `PUBLIC_APP_URL` for you; see [Give it a public address](/getting-started/run-locally/#give-it-a-public-address).

For networks that require an outbound proxy, configure `HTTPS_PROXY` and `NO_PROXY` on the Everruns server. Socket Mode uses those HTTP client settings for its connection to Slack.

Slack offers no API to create an app-level token, so Socket Mode always takes one paste per agent:

1. Open the channel's Slack app in [Slack API Apps](https://api.slack.com/apps). The channel editor links to it once the app exists.
2. Under **Basic Information** > **App-Level Tokens**, select **Generate Token and Scopes**, add the `connections:write` scope, and generate it.
3. Paste the token into the channel's **App-level token** field and save.

The channel shows **Connected** once Slack accepts the connection. Each API server keeps one connection per channel (Slack hands each message to one of them) and reconnects on its own after a restart or a network drop.

On a public HTTPS address, **Add to Slack** fills in the bot token through Slack's approval screen. Without one, Slack cannot send you back (it accepts only HTTPS redirect URLs, `http://localhost` included), so **Add to Slack** creates the app and the channel shows **Finish in Slack**:

1. Select **Install the app to your workspace**, approve it in Slack, and copy the **Bot User OAuth Token** (`xoxb-...`).
2. Generate the app-level token as above.
3. Select **Paste tokens**, paste both, and save.

## Connect a Slack Workspace

Every Agent you put in Slack gets its own Slack app, with its own name and its own entry in Slack's Agents menu. Everruns creates those apps for you in your workspace. To do that it needs a Slack configuration token for the workspace, which an organization administrator adds once:

1. Open **Settings** > **Slack workspaces**.
2. Select **Open api.slack.com/apps**, signed in to the workspace you want your Agents in.
3. Scroll to **Your App Configuration Tokens**, select **Generate Token**, and pick the workspace.
4. Copy the **Refresh Token** (it starts `xoxe-1-`) and paste it into Everruns. Do not copy the access token above it.

Everruns connects the workspace as soon as you paste the token, rotates it immediately, and stores only the encrypted replacement. You do not need to repeat this for each Agent.

The token can create and change any Slack app in that workspace, and your Slack workspace may require an administrator to generate it. An organization can connect more than one workspace.

If your deployment has a Slack manager app (see [Slack Manager App](/sre/environment-variables/#slack-manager-app)), **Settings** > **Slack workspaces** shows **Connect with Slack** instead: approve Everruns in Slack, pick the workspace, and nothing is copied or pasted. **Use a configuration token instead** keeps the steps above available. Each Agent's app still asks for its own Slack approval when you add it.

**Disconnecting a workspace** does not affect Agents already in it: each has its own Slack app and keeps working. Until you connect the workspace again, you cannot add Agents to it or update their Slack apps.

## Connect an Agent to Slack

### 1. Create a Slack Channel

1. Open the Agent.
2. Select **Channels and triggers**.
3. Select **Add channel**.
4. Select **Slack**.
5. If your organization has connected more than one Slack workspace, choose one.
6. Choose the session strategy. Leave the Slack credentials empty.
7. Select **Create channel**.

Everruns opens the channel editor after it saves the channel.

### 2. Publish the Channel

A channel starts as a draft, which answers nobody. **Add to Slack** publishes it for you once Slack's consent screen returns successfully, if you are allowed to publish channels. Otherwise, or when you configure the Slack app by hand, publish it yourself. Select **Publish** in the channel editor, or run `everruns agents channels publish`. Publishing makes only this channel live, and a channel someone turned off stays off.

When you create the Slack app by hand, publish first: the manifest contains the channel's Request URL, and Slack verifies that URL when it creates the app.

### 3. Add the Agent to Slack

Select **Add to Slack** in the channel editor. Everruns creates the Agent's Slack app in the chosen workspace and opens Slack's consent screen with that workspace selected. Approve it, and Everruns stores the app's signing secret, bot token, and workspace ID on this channel. The channel then shows **Live in Slack** with an **Open in Slack** link.

If your Slack workspace requires administrators to approve apps, Slack sends an approval request instead of installing straight away.

Deployments without `SECRETS_ENCRYPTION_KEY` do not create Slack apps. If Everruns reports that one-click setup is unavailable:

1. Return to the Agent's **Channels and triggers** tab.
2. Expand the live Slack channel.
3. Select **Create Slack app**.
4. Review Slack's pre-filled manifest and select **Create**.
5. Install the app to your workspace.
6. Copy the **Signing Secret** from **Basic Information**.
7. Copy the **Bot User OAuth Token** (`xoxb-...`) from **OAuth & Permissions**.
8. Select **Configure** on the channel, enter both values, and select **Save**.

The manifest already contains the bot scopes, event subscriptions, interactivity URL, and canonical channel Request URL:

```text
https://your-everruns-host/api/v1/channels/{channel_id}/slack/events
```

Do not replace `{channel_id}` with an Agent ID or an App ID.

### 4. Invite and Test

1. In Slack, enter `/invite @botname` in a channel. A private channel always needs this. When the channel is bound to one Slack channel (`channel_id`), **Settings > Health** reports **Slack bot is not in its channel** until the bot is a member.
2. Mention the bot or send it a direct message.
3. Return to the Agent's **Channels and triggers** tab and expand the Slack channel.
4. Confirm that the setup checklist records the first message.

## Configure a Slack App Manually

Use this flow only when you cannot use **Add to Slack** or **Create Slack app**.

1. Create and publish a Slack channel from the Agent's **Channels and triggers** tab.
2. Copy its Request URL from the expanded channel row.
3. In [Slack API Apps](https://api.slack.com/apps), select **Create New App** > **From scratch**.
4. Add these bot token scopes under **OAuth & Permissions**:
   - `chat:write`
   - `channels:history`
   - `groups:history`
   - `im:history`
   - `mpim:history`
   - `app_mentions:read`
   - `users:read`
5. Add these bot events under **Event Subscriptions**:
   - `message.channels`
   - `message.groups`
   - `message.im`
   - `message.mpim`
   - `app_mention`
6. Paste the channel Request URL into Slack's **Request URL** field.
7. Install the Slack app to your workspace.
8. Copy the signing secret and bot token into the channel's **Configure manually** fields.
   For Socket Mode, skip step 6: turn on **Socket Mode** under **Settings** instead, and copy an app-level token in place of the signing secret.
9. Save the channel.

## Existing Installs

Use the channel Request URL shown in Everruns, under `/v1/channels/{channel_id}/…`. The retired Apps ingress aliases have been removed; update older Slack Request URLs before upgrading. Existing channel IDs, signing secrets and bot tokens are preserved.

## Channel Configuration

| Field | Required | Description |
|-------|----------|-------------|
| `connection` | No | `request_url` by default, or `socket_mode`. See [Socket Mode or Request URL](#socket-mode-or-request-url). |
| `app_token` | For Socket Mode | App-level token (`xapp-...`) with the `connections:write` scope. Write-only: reads report `app_token_configured`. |
| `signing_secret` | Before use | For Request URL. Slack app signing secret for HMAC-SHA256 verification. It can be empty while you create the channel, but the channel rejects all Slack requests until it is set. |
| `bot_token` | Before use | Bot User OAuth Token (`xoxb-...`) for sending responses. It can be empty while you create the channel. |
| `channel_id` | No | Restrict the channel to one channel, such as `C0123456789`. |
| `team_id` | No | Slack workspace ID. |
| `session_strategy` | No | `coordinated` for new channels, `per_channel`, `per_thread`, or `per_user`. A stored channel that never set it reads as `per_thread`. |
| `response_policy` | No | `relevant_messages` for new channels, `mentions_only`, or `all_messages`. A stored channel that never set it reads as `all_messages`. |
| `agent_surface_enabled` | No | `false` by default. Also serve Slack's agent pane; see [Agent Surface](#agent-surface). |

## Agent Surface

Slack apps can also appear as an **agent**, a dedicated assistant pane separate from channel conversations. Enabling `agent_surface_enabled` adds this pane without changing channel replies.

The generated manifest adds:

- the `features.agent_view` block with an `agent_description` derived from the Agent;
- the `assistant:write` bot scope; and
- the `app_home_opened`, `app_context_changed`, `agent_session_stopped`, and `agent_session_title_changed` bot events.

Enabling the pane on an existing Slack app requires a reinstall because a configuration change cannot grant the new `assistant:write` OAuth scope. Generate a fresh manifest, update the Slack app, and reinstall it. Channel replies continue while you do this.

Session strategy in the pane is always `per_thread`. The configured strategy still applies to channel conversations.

### Streaming Replies

Replies in the agent pane render as the Agent produces them. Channel threads receive one finished message instead of token-by-token updates.

## How the Agent Replies

How the Agent talks in Slack is set on the Agent, not on the channel. See the
Agent's **Communication** setting and [Explicit communication](/features/explicit-communication/).

| Agent communication | What people see in Slack |
|---|---|
| **Direct** (default) | Every assistant response is published. Replies stream in the agent pane. |
| **Explicit** | The Agent posts only what it sends with `send_message`. Its other assistant text stays in Everruns as working notes. It can call `no_reply` to choose not to answer. |

With explicit communication, `send_message` posts into the thread that started
the turn, as this channel's bot, at most once per call. The Agent cannot choose
another channel. To answer an earlier message from a later turn, it passes that
message's `timestamp` (shown on each Slack message it reads) as `reply_to`, and
the post goes to that message's thread. Only a timestamp one of the session's
own Slack messages carried is accepted. If a message from another thread
arrives while a turn runs, a post without `reply_to` is refused with both
threads named, so the Agent picks the thread it is answering instead of
guessing. Messages can be up to 12,000 characters of Markdown.
To share files the Agent made, it lists their session paths in `send_message`'s
`files` (up to 10 files, 25 MiB combined). Slack shows them in the same thread,
right under the text. The bot needs the `files:write` scope.
Success means Slack accepted the post; the `conversation.message` event carries
`platform`, `channel` and `message_ref`. For Slack, `message_ref` is the message
timestamp: use it as `timestamp` with `slack_update_message` when the Slack
actions capability is enabled. If delivery is uncertain, the error says so;
the Agent should not resend blindly because the message may already be visible.

A turn with no Slack message of its own posts by what started it. A wake-up
after a thread or task finished, a continuation or a reaction carries on
earlier talk, so its `send_message` goes to the thread of the session's latest
Slack message. A session schedule (the Agent's `create_schedule`) or another
automatic input starts new talk: inline in a direct message, top-level in a
`per_channel` channel, and in the thread for a `per_thread` session. A session
that has never received a Slack message cannot post.

To start new talk at the top of the channel from any turn, for example a
daily report that comes due while the Agent is answering in a thread, the Agent
passes `reply_to: "channel"`. That works for a session bound to the whole
channel (`per_channel`, or a direct message); a `per_thread` session is refused,
because a new top-level message there would start a thread no session follows.

An agent started by another agent, as a subagent or thread, has no Slack
conversation of its own. If its starter came from Slack, it can post into the
starter's current thread instead, as the starter's bot, with its own name in
bold in front of the message, after you allow it:
`everruns agents helper-connections set --agent-id <helper> --kind slack --mode inherit`.
It can only post and share files there: no other channel, no reply to an
earlier message, no reactions. This is off by default, so a helper's messages
stay with its starter, which posts the result.

To run on a clock in a conversation from the start, before anyone has written,
give a schedule trigger a Slack target instead: see
[Run in a Slack conversation](/features/agent-triggers/#run-in-a-slack-conversation).

The agent pane shows a working status while the turn runs. Approval cards and
task progress appear independently of the Agent's messages. If a turn ends
without anything posted to the thread, or an explicit Agent's turn fails or is
cancelled, Everruns posts one short status line with a link to the session. An
explicit Agent that calls `no_reply` chose silence, so its thread gets no
status line.

### Formatting

Agents write standard Markdown, and Everruns posts it as Slack `markdown`
blocks, so headings, lists, tables, quotes, links and fenced code render as
written. Slack differs from GitHub Markdown in a few places:

| Markdown | In Slack |
|---|---|
| `<@U0123ABCD>` | Mentions that person. A plain `@name` is text and notifies no one. |
| `![alt](url)` | A link, not an image. Share images as files: `send_message` `files`, or `slack_upload_file`. |
| HTML, footnotes, math | Shown as raw text. |
| `#####` and deeper | Rendered as a level 4 heading. |
| `<!here>`, `<!channel>`, `<!everyone>` | Posted as plain `@here` text: an Agent never notifies a whole channel. |

If Slack rejects a reply's blocks, for example over a mention of a user group
that does not exist, Everruns posts the same reply once more as plain text so
it still arrives. Agents with the [Slack actions](#slack-actions) capability
get these rules in their instructions.

### Cards

A reply can carry one card: an `a2ui` code block that Everruns draws as
native Slack blocks, with lists of facts, tables, status badges and buttons.
A chart is shown as a table of its data. Every Agent with Slack gets a
`slack-cards` [skill](/features/skills/) that shows the shape, so reports,
counts and decisions arrive as cards without card rules in the Agent's own
instructions. Ask for it in plain words, for example "for any report, use
the slack-cards skill".

````markdown
**Weekly report · Dec 14-18**
Shipped 17, one blocked.

```a2ui
{"version":"1.0","createSurface":{"surfaceId":"report","components":[...]}}
```
````

## Session Strategies

| Strategy | Behavior | Tag Pattern |
|----------|----------|-------------|
| `coordinated` | One coordinator session serves the channel; work runs in threads. | `slack:channel:{channel}` (the coordinator) |
| `per_thread` | Each Slack thread is a separate session. | `slack:thread:{thread_ts}` |
| `per_channel` | One session serves the channel. | `slack:channel:{channel}` |
| `per_user` | One session serves each Slack user. | `slack:user:{user}` |

An agent with [Self-Setup](/capabilities/self-setup/), personal MCP servers or a
personal browser keeps a `per_user` person's direct messages apart from channels:
the direct message is their session, and each channel thread is one of its own. What
the agent reads for someone in private stays out of a channel.

New channels start with `coordinated`: one agent in the channel that hands real work to threads. Use `per_thread` when every thread is a separate request, such as a support queue.

### One agent, with threads

In a `coordinated` channel one coordinator session hears the whole Slack channel, the way `per_channel` does. When someone asks for real work, the coordinator starts a [thread](/capabilities/threads/) for it, and the thread answers the person in the Slack conversation where they asked. Later messages in that Slack thread go straight to the thread doing the work.

- **Routing.** A Slack conversation with no work in it goes to the coordinator. Once work has spoken there, the organization's decision model picks which thread a new message continues, or the coordinator when it starts something new or nobody is sure. One Slack thread can carry several pieces of work, and one piece of work can answer in several Slack threads.
- **Context.** A routed message carries the lines of its Slack conversation the receiving session did not see (up to 20), and names the other work in that conversation. Sessions share memory, not history.
- **Awareness.** Each message a thread takes leaves a one-line note for the coordinator, shown with its next message. Notes never start a turn.
- **Labels.** When more than one thread has spoken in a Slack conversation, each thread's post starts with `↳ <thread title>`.
- **Direct messages.** Each DM has its own coordinator, so work started in a DM stays with that person.
- **Schedules** run in the coordinator, as they do in a `per_channel` channel.

Choosing `coordinated` turns on the agent's Threads and Agent memory capabilities when they are missing. An agent without them still works; every message then goes to the coordinator.

## How It Works

### Architecture

![Slack Architecture](../images/integrations/slack-architecture.svg)

### Message Flow

![Slack Message Flow](../images/integrations/slack-message-flow.svg)

**Inbound path:**

1. Slack posts a message event to `/v1/channels/{channel_id}/slack/events`.
2. The channel verifies the signing secret and rejects duplicates.
3. Everruns acknowledges Slack within three seconds.
4. The channel finds or creates a session from the configured strategy.
5. Everruns creates a user message and starts an Agent turn.

**Outbound path:**

6. The Slack delivery dispatcher watches the turn.
7. For a Direct Agent, the TurnAgent emits completed output messages and the dispatcher posts them.
8. For an Explicit Agent, `send_message` posts messages directly and returns delivery receipts.
9. Automatic delivery retries transient failures with exponential backoff. `send_message` returns errors without retrying an uncertain send.
10. The dispatcher unregisters when the turn completes, fails, or is cancelled.

## Troubleshooting

### URL Verification Failed

- Confirm that the channel is published.
- Confirm that `PUBLIC_APP_URL` is a public HTTPS origin and that Everruns restarted after the value changed.
- Confirm that the Request URL contains `/v1/channels/{channel_id}/slack/events`.

### Bot Does Not Respond

- Confirm that the channel is published and enabled.
- Invite the bot to the channel with `/invite @botname`. **Settings > Health** says so when the bot is outside the Slack channel the Everruns channel is bound to.
- Confirm that the Slack app has the required bot events and the `chat:write` scope.
- Confirm that the channel has the correct signing secret and bot token.

### Request Verification Failed

- Confirm that the channel's signing secret matches the value under the Slack app's **Basic Information** page.
- Confirm that the Everruns server clock is accurate.

## Approvals

When an Agent pauses for approval, Slack renders **Approve** and **Decline** buttons in the thread. Only the person whose message the Agent is answering can use them.

Enable **Private approval cards** in the channel’s conversation settings to show
approval details only to the requester. This is opt-in; existing channels keep
thread-visible cards. Through the channel API, set `private_approvals` in the
Slack `channel_config`:

```json
{
  "private_approvals": true
}
```

Private cards use Slack ephemeral messages, which may disappear when the person
reconnects and are not guaranteed to be delivered while they are inactive.
If a card disappears or cannot be delivered, open the session in Everruns and
answer the pending request there. The pending request and single-use checks
remain in durable session storage across server restarts; disappearing cards
never grant approval. A stale or already-answered card cannot approve a new
request. Failed private delivery never falls back to posting the question in
the public thread.

This setting protects the approval card, not the entire conversation. Agent
replies, including the result after approval, still follow the channel’s normal
visibility. It does not change who can approve or grant access to the session in
Everruns.

The generated manifest already points Slack interactivity at this channel. A Slack app created before interactive approvals existed must save a fresh manifest once.

## Stuck Agents

An Agent that hands work to other Agents can lose one of them without anybody
noticing. Everruns posts a message in the Slack conversation where the work was
asked for when an Agent or one of its helpers:

- **waits for a permission.** The message says what is asked, mentions the
  person who can answer, and has **Allow once**, **Allow in this chat** and
  **Don't allow** buttons.
- **stopped on something only a person can fix**, such as a used-up budget or a
  provider account without credits. Fix it, then press **Continue**.
- **has done nothing for 30 minutes** although it says it is working. **Stop and
  try again** ends the step and starts the Agent again. This message mentions
  nobody.

Each problem gets one message. When the problem is over, the message shrinks to
what happened. To press a button, a person's Slack account must be linked to
their Everruns account, and they need the right to use the Agent's chats.

This works for every Agent with a Slack channel. To turn it off for a channel,
set `stuck_agent_notices` in the Slack `channel_config`:

```json
{
  "stuck_agent_notices": false
}
```

## Task Progress

When an Agent delegates work, Slack shows one **Tasks** message and updates it as workers finish. The message lists up to five tasks and summarizes larger groups by count.

## Reactions

Reactions work both ways on messages the conversation stored: the messages
people sent and the agent's replies.

- An emoji a person adds or removes in Slack is stored on that message as
  theirs, and reaches the agent as a short note, the same as a reaction in
  Chat.
- When the agent reacts with the **Reactions** capability's `react` tool,
  the emoji also appears on the Slack message.

### Acknowledging messages

With the **Reactions** capability, an agent reacts 👀 when it starts working
on a Slack message and ✅ once it has answered, so people in the thread can
see it got the message before the reply arrives. It applies to Slack messages
only; Everruns chat already shows live progress.

- An agent whose Communication is **Explicit** gets this without any prompt
  text: Everruns adds 👀 when the agent starts real work (a quick answer or a
  `no_reply` never shows it), takes it off when the turn ends, and adds ✅ once
  the agent has sent its answer. If the agent reacts on the message itself,
  its reaction replaces both. Explicit agents are also told to send one short
  line first when an answer will take real work.
- A **Direct** agent reacts because the capability's instructions ask it to.
  Its own instructions win, so write "Don't react to messages" or "Use 🫡
  instead of 👀" to change it.

Remove the Reactions capability to turn acknowledgements off for either kind.

Connecting an agent's first Slack channel turns the Reactions capability on,
recorded in the agent's history. Remove it in the agent's capabilities if you
do not want reactions; adding another Slack channel does not turn it back on.
Agent checks suggest it for an agent that answers Slack without it.

Hearing reactions needs the `reactions:read` scope and the `reaction_added`
and `reaction_removed` events, which the generated manifest includes. An app
installed before them keeps working without reactions: update its manifest
and reinstall the app to turn them on. Custom workspace emoji are stored as
`:name:`.

## Slack actions

| | |
|---|---|
| **ID** | `slack` |
| **Category** | Integrations |
| **Features** | `slack_actions` |
| **Dependencies** | None |

An agent published to a Slack channel can reply in its thread. The `slack` capability lets it do
the rest, as the same bot the workspace invited: react to a message, rewrite one it posted, share a
file, or resolve a user ID to a name.

No second credential. The tools resolve the channel's own bot token server-side, so there is
nothing extra to provision, scope, or rotate.

### Requirements

The tools only work in a session a Slack message created. An agent that has the capability enabled
but is running from the API, a schedule, or another channel has no Slack channel to act as, and
every tool returns an error saying so rather than acting as some other channel's bot.

Where an agent carries two Slack channels, each with its own bot, the tools act as the channel
that created the session.

Your Slack app needs the scope for each action you use: `reactions:write` for reactions,
`chat:write` for updates, `files:write` for uploads, and `users:read` for lookups. Slack answers a
missing scope with an error the agent sees.

### Tools

#### `slack_add_reaction`

Slack messages include their exact channel and timestamp in the agent's context.
The agent uses that reference to target a reaction; a message's date or rounded
timestamp cannot identify it.

If a bot was installed before reaction permission was included, reconnect the
Slack app and approve `reactions:write`. Deploying an updated manifest does not
add permissions to an existing bot token.

Add an emoji reaction to a message. The cheapest acknowledgement available — prefer it over posting
"working on it".

| Parameter | Type | Required | Description |
|---|---|---|---|
| `channel` | string | yes | Channel ID the message is in |
| `timestamp` | string | yes | The message's `ts` |
| `name` | string | yes | Emoji name without colons (e.g. `eyes`) |

Reacting with an emoji that is already there succeeds; the result says `already_reacted`.

#### `slack_update_message`

Rewrite a message this bot posted. Use it to turn a status message into its result instead of
posting a second message.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `channel` | string | yes | Channel ID the message is in |
| `timestamp` | string | yes | The `ts` of the bot message to rewrite |
| `text` | string | yes | Replacement text; Markdown is rendered |

Only messages this bot posted can be updated.

#### `slack_lookup_user`

Resolve a Slack user ID to that person's display name, real name, timezone, and whether they are a
bot.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `user_id` | string | yes | Slack user ID (the `<@U…>` mention form is accepted) |

Returns only those addressing fields. Email, phone, and title are not exposed to the agent.

#### `slack_upload_file`

Share inline text or an existing session file into the Slack thread this session is in. The
Agent does not name the channel or thread: Everruns uses the session's own conversation. The bot
needs the `files:write` scope. Reconnect an existing install to grant that scope.

An Agent with explicit communication should attach files to `send_message` instead, so they
arrive with its message. This tool is for Agents that reply directly.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `filename` | string | yes | Filename shown in Slack, including its extension |
| `content` | string | conditional | Inline text. Supply exactly one of `content` and `session_path`. |
| `session_path` | string | conditional | Existing text or binary file in the session workspace |
| `initial_comment` | string | no | Message posted alongside the file |

Content is capped at 25 MiB.

### Notes

- Posting to an arbitrary channel is deliberately not offered. The blast radius of "anywhere the bot
  is" is wider than "the thread that asked". The control plane verifies the channel and thread
  against trusted session metadata before sending an action to Slack.
- A retired or disabled channel stops acting immediately, even for a session it created earlier.
- Slack rate limits reach the agent with Slack's own retry advice rather than as a generic failure.
- The [Slack MCP server](/features/mcp/) stays supported for anything this does not cover. This
  removes the second credential for the common cases; it does not replace MCP.

## See also

- [Publish an Agent to Slack](/how-to/publish-to-slack/): a step-by-step guide.
- [Channels](/features/channels/): every channel type and the channel lifecycle.
- [Slack API Documentation](https://api.slack.com/docs) and the [Slack Events API](https://api.slack.com/events-api).
