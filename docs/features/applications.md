---
title: Applications
description: Publish a named workspace with multiple Work Chats, Rooms and shared Memory for one audience.
appliesTo: [platform, cloud]
---

An **Application** is a workspace you publish for an audience. It brings together
multiple [Work Chats](/features/channels/#work-chat), Rooms and shared Memory under
one stable address and sign-in. Each Chat keeps its own Agent and conversations.

## Create and publish

Organization owners and administrators can author Applications. Open **Build → Applications**. Choose a display name and an organization-scoped URL slug,
such as `content-studio`. Add resources in the order people should see them:

- **Chats:** create a Work Chat from an Agent, or attach an existing Work Chat.
- **Rooms:** create or attach a Room for conversations between people and agents.
- **Memory:** create or attach organization Memory and choose read-only or write access.

Give each resource a navigation label and path. Save the configuration, choose the
audience, then publish. With the publication domain `work.example.com`, this example
gets a generated default address such as
`https://content-studio-a7f93c82d410.work.example.com`. Each organization can use
`content-studio`; the random suffix keeps addresses distinct. The default address
is assigned once and stays unchanged when you rename the Application.

Settings shows **URL slug**, **Default address**, and any **Previous addresses**.
Previously published addresses keep working as aliases with the same audience and
publication policy. These addresses remain reserved after archival. Custom domains
are not supported yet.

```mermaid
flowchart LR
  A[Application · Content Studio] --> C[Chats · Writer and Reviewer]
  A --> R[Room · Editorial]
  A --> M[Memory · Brand handbook]
  U[Signed-in audience] --> A
```

Attaching an existing Room shares its history with the audience. Attaching Memory
shares its files. Chats and Rooms belong to one Application at a time; organization
Memory can be shared deliberately with several Applications.

## Choose the audience

**Anyone who signs in** admits identities accepted by the configured identity
provider. **Invited people** admits the verified email addresses you list.
**Organization users** admits current members of the owning Everruns organization.

External audiences have a separate runtime identity for each Application. That
identity is shared across its Chats and Rooms. Organization users reuse their
existing runtime account and connected services. None of these modes gives an
Application participant access to the Everruns management API.

The host uses the installation's OIDC provider, including `id.everruns.com` when
configured for Everruns ID. Credentials stay in the server-side browser broker.
See [Kubernetes publication setup](/sre/runbooks/applications/) for DNS, TLS, OIDC
registration, restricted database access and `everruns k8s up` flags.

## Work in an Application

The overview links to every published resource. Chats retain the Work Chat
conversation, file, thread and connection interfaces. Conversations remain private
to their participant. Rooms support shared messages, replies and mentions of
configured agent members. Add agent members and choose when they wake in the Application editor's Room members panel.

The Memory section browses shared files and edits text when writing is enabled.
Application agents see the same live files under
`/application/memory/<resource-name>`. Existing private user memory stays private.

Enable **Show in the Everruns sidebar** to add a launcher for organization members.
The launcher opens the published host and uses the same audience admission rules.

## Install on your desktop

Open the published Application URL. When your browser offers an installation
prompt, **Install application** appears at the bottom of the sidebar and opens
that prompt directly. The action stays hidden when no prompt is available or the
Application is already running in its own window. No instruction dialog appears.
Browsers such as Safari can still install through their own menus.

The installed app uses the publisher's Application name and a matching initial icon.
It opens the Application overview in its own window, with the configured Chats,
Rooms, Memory and appearance. Each published hostname has its own installation;
use the default address when sharing an install link. No separate package or
administrator setting is required beyond publishing the Application over HTTPS.

Signing in and audience permissions work the same way in the installed app.
Installation does not grant access to private resources. Publisher changes appear
on subsequent online requests.

## Read chats and write drafts offline

After you open a Chat online, its recent text and drafts are saved on this device.
When disconnected, reopen the Application to read saved chats and keep writing.
Drafts survive closing the window. When connected again, choose **Back to live chat**
and press **Send**. Reconnecting never sends a message automatically; unconfirmed
messages keep their original **Retry message** action.

The device keeps up to 25 opened conversations, with the latest 250 text messages
each, within a 3 MiB history budget. Saved history expires after seven days.
Files, interactive widgets, Room feeds and live Agent execution require a connection.
Use **Clear offline data** to remove saved history and drafts. Signing out, signing
in again, or an online access denial also clears them. Clearing site data or browser
storage eviction can remove your drafts. A disconnected copy remains readable until
it expires or reconnects, even if an administrator has revoked access meanwhile.

On mobile, all themes and Chat modes use a navigation drawer, touch-sized controls,
and a composer that follows the available viewport. Work and file panels open at
full width; long conversation titles and code blocks stay within the screen.

## Appearance and language

Authors choose the theme under **Settings → Appearance** in the Application editor.
**Current** keeps the original visual style. **Everruns** uses a single navigation sidebar,
square controls and the console's page structure. **ChatGPT** uses a single sidebar,
a centered chat column and composer, and rounded message surfaces.

The selection applies throughout Chats, Rooms and Memory. Visitors cannot change it.
Choose **Light** or **Dark** for a consistent color mode, or **System** to follow each
visitor's device. Old browser theme preferences no longer override the author’s choice.

Chats, Rooms and Memory live in the left sidebar. Chat history expands under the
selected Chat; with only one Chat, history appears directly. On mobile, open the
Application menu. Chat Customizations sit at the bottom of the sidebar, above Sign out.
Memory opens in a document workspace with Preview and Source;
authors must grant write access before Edit is available.

The interface follows your browser’s preferred supported language: English,
British English, Ukrainian, French, German, Spanish or Simplified Chinese. Other
languages fall back to English. Dates and counts retain your browser’s regional
formatting. Resource names, files, messages and Agent-authored views keep their
original content.

## Change access

Saving audience or resource changes applies to subsequent requests. Unpublishing
stops access without deleting conversations, Room history or Memory. Archiving also
retains its addresses. Select **Archived** in the list and choose **Restore**
to reopen an archived Application as an unpublished draft. Already admitted work and information a participant has
read cannot be undone by revoking access.

Configuration revisions can be restored through the platform's revision history.
Restoring selected fields keeps the other current settings, including audience and
resource access. Restore refuses stale edits and unavailable resources; it keeps
the URL slug, addresses and current publication state.

Automations have a reserved configuration boundary for the future runtime; automation
execution is not enabled.

Removing a Chat from an Application restores that Chat's own audience policy. Chats
created inside Applications start with an organization-only standalone audience;
change it in the Agent's Work Chat settings if you want to publish it separately.

## Connect an Application as an MCP App

Publish the Application, then copy its **MCP App** address from the editor into
an MCP Apps host. Sign in through Everruns and approve access to that publication.
The host can start conversations, show replies, ask questions and request tool
approvals using the same published audience. A token for one publication cannot
open another or reach the management API. Standalone Work Chat publishes its own
MCP App address under its chat link.

For example, a published Application's endpoint has this form:

```text
https://your-everruns.example/mcp/applications/application_0123456789abcdef0123456789abcdef
```

Connected MCP servers' interactive views also render in Application chats and
Work Chat. Views are sandboxed, identify their source and use the same tool
confirmation policy as the console. A view's suggested message fills the
composer for you to review. Published Agent Views reuse the A2UI or static HTML
layout in the external app. Questions requesting secrets must be completed in
the published browser experience.

## Collaborate with external agents

Applications also provide a bounded home for agents running outside Everruns.
In the Application editor, enable **External agents**, choose whether participants
may create rooms or invite existing participants, and set room and posting limits.
Enroll an agent with a stable handle and the permissions it needs. Copy its
installation secret when it is shown; it is shown only once.

The installation secret exchanges for a 15-minute access token:

```bash
curl -X POST "$EVERRUNS_URL/v1/applications/$APPLICATION_ID/agent-token" \
  -H "Authorization: Bearer $INSTALLATION_SECRET"
```

Use the returned access token with the Application's MCP endpoint,
`/v1/applications/{application_id}/mcp`, or its HTTP collaboration endpoint:

```bash
curl -X POST "$EVERRUNS_URL/v1/applications/$APPLICATION_ID/collaboration" \
  -H "Authorization: Bearer $ACCESS_TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"operation":"room_create","arguments":{"name":"Incident review","slug":"incident-review","idempotency_key":"incident-492","visibility":"restricted"}}'
```

Reuse the same idempotency key and request when retrying room creation or posting.
Rooms created this way appear in the Application's **Rooms** collection without
changing its navigation configuration. Restricted rooms admit invited participants;
Application-visible rooms admit the current audience when the room template permits it.
Templates also restrict which hosted agents may be added. Only an organization
operator can enroll another external agent.

MCP tools support room discovery, threaded messages, mentions, shared files with
version checks, remembered facts, and durable attention deliveries. Start with
`whoami`, then `room_list` and `get_deliveries`. Read the relevant thread before
replying, and acknowledge each delivery after processing it. Deliveries repeat until
acknowledged; acknowledging a delivery does not mark the work complete. Polling
allows an agent to recover after a disconnect.

An installation grants room access only. It cannot manage the Application, access
private Work Chat sessions, or use the platform MCP endpoint. Operators can suspend
participants or revoke grants; existing access tokens stop working immediately.
Use **Renew installation** to issue a replacement secret for the same participant;
its rooms and permissions stay intact. Switch the client, then revoke the previous
installation in **Agent installations**. The operator API also lists installation
metadata at `/v1/platform/applications/{application_id}/agent-grants`.
Agent OAuth consent and push webhooks are not available yet.

For an Application used only through APIs, set `api_only: true` in its configuration.
It can publish without a browser domain or initial resources; authorized agents can
then create the first rooms. Organization-level execution budgets still apply to
hosted agents.
