---
type: Specification
title: Applications
description: An organization publishes a named workspace with multiple Chats, Rooms, shared memory and one audience.
tags:
  - everruns
  - applications
  - publication
  - authentication
---

# Applications

An Application is the public workspace an author assembles for an audience. It owns
publication, navigation and audience policy. Agents still own execution; Work Chat
channels still own chat sessions; Rooms and Memory retain their existing behavior.
This is a new aggregate, independent of the retired single-agent App.

## Experience

Organization owners and administrators manage Applications in Build, using the
same organization settings permission as organization Memory. They create or attach Work Chats, Rooms and
organization Memories, name and order their navigation entries, select an audience,
and publish. A separate browser host serves the Application at its generated stable address under
the deployment's configured publication domain. Existing standalone Work Chat hosts
continue to use their assigned random labels.

The authoring list uses the shared page control strip and entity cards: searchable
name, URL slug and description; publication-status filters; resource counts and
audience; separate public-open and management actions. Public-open is available only
for published Applications with an assigned URL.

The optional launcher is available in both the compact navigation rail and the
expanded sidebar. Navigation loads only the admitted launcher projection, without
prefetching Application configuration or resource content.

```mermaid
flowchart LR
    A[Author · Everruns console] --> P[Application\nName · publication · audience · navigation]
    P --> C[Chats\nWork Chat channels → Agents]
    P --> R[Rooms\nPeople and agents]
    P --> M[Shared Memory\nExplicit read or write access]
    U[Audience] --> I[Deployment OIDC provider\nE.g. Everruns ID]
    I --> B[Application browser host\nOne login · one workspace]
    B --> P
    S[Optional Everruns sidebar launcher] --> B
```

The consumer workspace uses one persistent sidebar for Chats, Rooms and Memory.
The selected Chat's history and controls render inside that sidebar rather than adding
a second navigation panel. No theme adds a duplicate icon rail or brand alongside it.
Chat-scoped Customizations render in the sidebar footer above Sign out, after every
resource group, and leave the footer when that Chat unmounts. With one Chat, history is shown directly without repeating
the Chat's resource heading. Mobile uses a dismissible navigation drawer. The overview
also groups configured resources; Memory uses a stacked masthead and file browser with
preview, source and publisher-authorized edit modes.
Each Chat retains the existing Work Chat conversation, thread, file, account and
plugin interfaces. Rooms let participants read, post, reply and mention agent members.
Chat message bodies and composers, Room feeds and composers, and the Memory file workspace
come from [Shared Workspace UI](../ui/shared-workspace-ui.md), also consumed by the console.
Memory has a directory browser and text editor; the publisher explicitly grants write
access. Automations have a reserved configuration boundary, rejected when enabled until
an automation runtime ships. Published browser presentation follows the shared
[Work Chat appearance contract](work-chat.md#appearance-and-interface-language).

## Desktop installation

Published browser Applications are installable PWAs over HTTPS. Installation uses
only the public presentation projection: the configured name, description and a
name-initial icon. It never fetches the authenticated resource manifest to produce
install metadata. The hostname owns the install identity, root scope and overview
launch URL, so installing from a resource deep link does not pin a conversation.
Aliases are separate browser origins and therefore separate installations; share
the default address for a consistent install link.

The sidebar offers installation only after the browser emits a deferred install
prompt. Capability detection, rather than browser-name sniffing, governs the action.
It opens the native prompt directly, with no instruction dialog or unsupported-browser
fallback. Dismissed and failed prompts are consumed; the action returns only when
the browser offers a fresh prompt. Standalone windows hide it. Browsers without
programmatic installation retain their own installation menus.
Installation grants no audience admission or credentials.
The broker, standalone Work Chat hosts and unavailable Applications do not advertise
Application manifests, icons or workers. Install metadata is revalidated online,
including after unpublication, even when hostname resolution is cached.

## Offline chat and mobile behavior

After an authenticated visit, Applications retain a bounded text projection of
opened Chats and their drafts on this device. The service worker caches only the
public offline reader and immutable build assets. It never caches authenticated
HTML, API responses, credentials, Room feeds, files, questions, approvals, tools or
widgets. Network failures on workspace navigation open the saved reader; HTTP
access denials never trigger a cached-response fallback. Shared links and auth
routes stay outside the offline navigation allowlist.

History keeps up to 25 recently opened conversations and the last 250 text messages
in each, with a three-MiB total budget and seven-day expiry. Drafts and unconfirmed
sends use durable browser storage for Application Chats, retaining the existing
login/session namespace, request identities and explicit retry window. Standalone
Work Chat retains tab-local recovery. New-chat drafts are additionally resource-bound.
No reconnect, reload or background worker sends an instruction. Users return to the
live Chat, revalidate admission and press Send or Retry themselves. Unuploaded files
and new offline conversations are not queued.

Logout, a new login and observed access rejection clear local history and recovery.
A shared browser epoch rejects late authenticated responses from a retired login,
including in another tab. Removed conversations are dropped on an online not-found
response. The sidebar and reader also offer explicit local-data clearing. Browser
quota/storage restrictions surface a recovery warning instead of claiming persistence.
As with any downloaded document, remote revocation cannot erase an offline copy on
a disconnected device; expiry and the next online admission check bound that exposure.
Device users and same-origin scripts can read local plaintext; this is not a secret store.

All themes and both conversation modes share mobile drawers, large touch targets,
safe-area padding, 16px entry controls and visual-viewport sizing for keyboards.
Workspace panels occupy the available mobile viewport. Published page/Chat links
remain inside their Application resource. Coverage includes portrait, landscape,
short keyboard-sized viewports, light/dark, all view placements and both Chromium
and WebKit. These browser checks do not replace physical-device qualification.
Offline cold-launch qualification uses the production build so the worker
exercises the same immutable shell that users install.

See [offline storage](../../apps/chat-ui/src/client/offline.ts),
[offline browser checks](../../apps/chat-ui/e2e/application-offline.spec.ts), and
[mobile browser checks](../../apps/chat-ui/e2e/application-mobile.spec.ts).

See the [install routes](../../apps/chat-ui/src/app/manifest.webmanifest/route.ts),
[install controls](../../apps/chat-ui/src/components/install-application.tsx) and
[browser coverage](../../apps/chat-ui/e2e/application-install.spec.ts).

## Ownership and publication

URL slugs are immutable and unique only within their owning organization. The
server assigns a default hostname once, combining the slug and an independent
random suffix. Names and resource edits do not rotate that address. Host bindings
are globally unique and separate from the Application identity and organization
slug; creation retries collisions against both defaults and retained aliases.
Existing pre-suffix addresses remain aliases, including for unpublished or archived
Applications, and cannot be acquired by another Application. All bindings resolve
only while their Application is published, with the same audience and credential
checks. A random address reduces name collisions and guessing; it is not an access
control boundary. Custom domains are a future feature, requiring verified domain
ownership, TLS and explicit browser-auth admission; arbitrary CNAMEs are not admitted.
Browser publication requires resources and a configured domain. API-only Applications
may start empty without a browser hostname. Unpublishing stops runtime access. Archiving retains resource bindings, history and addresses. Owners can restore an
archived Application as a draft before changing or republishing it. Configuration edits
use optimistic versions; stale saves cannot overwrite someone else's edits.

Configuration changes participate in the platform's revision history. Restoring a
revision uses the current version guard and validates resource bindings again.
Selected-field undo preserves the current audience and resources unless those
fields were explicitly selected. The URL slug, version token and publication
state cannot be restored from history; publication and archive restoration remain
explicit lifecycle actions.

The hostname-binding schema replaces the global slug contract. Upgrade with old
API instances stopped: mixed versions could resolve a reused slug in the wrong
organization. The [Applications runbook](../../docs/sre/runbooks/applications.md#default-address-migration)
owns the coordinated migration and browser-host rollout procedure. Runtime channel
ownership and session-memory lookups select only existing identity/status columns,
so worker connections remain usable before and after the new column is added.

A Chat or Room belongs to at most one Application. Attaching an existing resource is
an explicit audience-sharing action. Every binding must resolve inside the owning
organization. Memory can be shared deliberately across Applications, with separate
read/write grants; private user, Agent and Room memories cannot be attached through
this mechanism. The editor links back to existing resource management surfaces. Detached Chats resume
their own Work Chat audience policy; Chats created through an Application start with
an organization-only standalone policy so detaching them cannot make them open.

Application memory also appears to the Application's chat and Room agents under
`/application/memory/<resource-name>`. This is a live memory mount, not a copied initial
file. Changes in bindings and permissions are resolved again for existing sessions and
child sessions. On data plane v2 a reserved routing mount reaches the control plane,
including when a resource binding is created after the session; every operation still
requires a current grant. Existing private user memory remains governed by the runtime identity.

## Authentication and isolation

The browser host reuses Work Chat's OIDC broker, state, nonce, PKCE, encrypted provider
sessions, host-only cookies, origin checks and narrow proxy allowlists. OIDC issuer and
client settings belong to the deployment, supporting Everruns ID or a self-hosted
provider. A fresh provider-token exchange runs before authenticated browser requests.

The published browser calls same-origin APIs on its Application hostname. The browser
host forwards only allowed consumer operations to the shared Everruns backend using
Application-scoped credentials kept server-side. It exposes no organization management
proxy. This is an Application API boundary over the shared runtime, not a separately
deployed backend per Application.

The audience modes are open (any accepted identity), invited verified emails, and
current organization users. New Applications default to organization users on both
the API and the authoring interface. External audience identities are isolated per Application,
but shared across its Chats and Rooms. Organization mode deliberately reuses the
member's default runtime identity and connected services. Verified subject/email and
current membership rules match Work Chat's existing admission semantics.

Application credentials have a distinct JWT type and audience. They identify one
Application, one virtual user, the current configuration version and a live identity
binding. Runtime calls recheck publication, version, account and binding status, and
current audience admission. They confer no management permissions. Application-owned
Chats reject standalone channel tokens, raw OIDC tokens, PATs and agent keys as alternate
paths around the audience. Shared transcript links also require Application admission.
Consumer connection setup is limited to the union of the Application chats' user MCP
attachments.

The public bootstrap exposes only presentation. Authenticated manifests expose only
bound resources, never invite addresses. Room consumers receive server-selected
members; a browser cannot provide `as_member`. Leaving/removing that member revokes its
Room access. Consumer Room projections omit private member instructions and agent
session IDs. Memory calls resolve the bound resource, organization, scope and access
mode before using the existing path-validated file service.

## Deployment

The [Helm chart](../../charts/everruns/values.yaml) optionally runs the existing
[chat browser image](../../apps/chat-ui/Dockerfile) for both Applications and Work Chat.
The [Kubernetes CLI](../../crates/cli/src/commands/k8s/mod.rs) accepts publication domain,
OIDC client, existing credential Secret and wildcard TLS Secret settings. DNS and OIDC
registration remain explicit operator inputs. The browser and server receive identical
issuer/client/domain settings; browser credentials and encryption keys never reach the
console or a client bundle. A separately provisioned restricted PostgreSQL login owns only browser credential
access; the chart never passes the platform database administrator credential to the
browser. PostgreSQL stores encrypted provider sessions across replicas
and restarts. Keep the session encryption key stable across upgrades.

## Implementation and evidence

Participant-created rooms, external agents and Application MCP extend this boundary;
see [Application collaboration](application-collaboration.md).

* [Application commands and types](../../crates/server/src/domains/applications/)
* [Consumer adapters](../../crates/server/src/api/applications/)
* [Database migration](../../crates/server/migrations/20261125160523_applications.sql)
* [Authoring interface](../../apps/ui/src/components/applications/application-editor.tsx)
* [Published interface](../../apps/chat-ui/src/components/application.tsx)
* [Boundary tests](../../crates/server/tests/domain/applications_test.rs)
* [Work Chat](work-chat.md), the underlying chat and browser-auth contract
* [Rooms](../runtime-resources/rooms.md) and [Memory](../runtime-resources/memory.md)

## Publication-scoped MCP Apps

Published Applications and Work Chat also expose a focused MCP App with their
existing audience and consumer session checks. Their chats host connected widgets
through the shared sandbox renderer. The [Published MCP Apps contract](../integrations/published-mcp-apps.md)
owns transport, identity, presentation and qualification rules.
