---
type: Decision
title: "Chat, side chats, threads and the chat-first layout"
description: "The conversation model (Main chat, side chats, threads), the Chat first and Classic layouts, and how a Platform Chat instance reads and drafts edits on the page next to it."
tags:
  - ui
  - agents
  - platform-chat
---

# Chat, side chats, threads and the chat-first layout

## Intent

Operate on the thing beside the conversation. Navigation should not manufacture
conversation turns; mouse edits and requested Chat edits should stay visible in
the same workspace. Adjacent-page edits stage in that page's existing draft and
use its Save and Discard actions. There is no separate Chat draft or
per-change acceptance queue.

One logical model, the same for every organization (decided 2026-11-10). The
earlier `chat_mode` and `chat_threads` Adoption opt-ins hid parts of the intended
design and are gone; their stored values are ignored. A flag that hides the
intended design is exactly the confusion this model removes.

## Conversations

| Conversation | What it is | Starts threads | Composer |
| --- | --- | --- | --- |
| **Main chat** | The person's permanent Platform Chat instance. Pinned at the top of the sidebar. | Yes | Yes |
| **Side chat** | A fresh instance of the same managed agent with its own session, transcript, files and threads. | Yes | Yes |
| **Thread** | Work a chat handed off: a coordination child session with a brief, a checklist and a worker. It belongs to the chat that started it and reports back there. | No | "Reply in thread" only |

Every Platform Chat instance, main or side, is a coordinator: the server turns
on the coordination capability for every Platform Chat session
([coordination](../runtime-resources/coordination.md)). The existing parent link
scopes each thread to the chat instance that started it. API and storage names
are unchanged: side chats are the existing chat sessions (once called
"subchats") and threads are coordination child sessions.

Creating a side chat does not fork, seed or copy another transcript. The
shared/private memory contract still applies; a new conversation is not a new
identity or a separate organization. An empty draft creates its session only on
first send; a failed first send reuses that session. Side chats keep normal
pin/archive behavior.

Main chat is created on demand. A rolled-back data-plane create leaves a deleted
record for history and allows the next attempt to provision a new starter. Side
chat drafts and links can open without a successful Main chat lookup.

The sidebar shows **Main chat** (with a live dot while it streams) and a
**Side chats +** group listing recent side chats. Threads are not in the
sidebar: each chat's threads live in that chat's Threads panel. There are no
channels in the sidebar.

## Two layouts, picked per person

The layout is a personal preference, stored as the user preference `ui.layout`
([`use-layout-preference.ts`](../../apps/ui/src/hooks/use-layout-preference.ts))
so it follows the person across devices, browsers and organizations (decided
2026-11-11). It is set in Profile → Appearance and in the profile menu. The last
value is mirrored to the device only so a reload paints the right layout before
the server answers; the server value wins.

- **Classic** (default since 2026-11-15): the sidebar on the left and the page
  filling the rest. Main chat and side chats stay in the sidebar. How Chat opens
  is a second preference, `ui.classic_chat` (decided 2026-11-15):
  - **Full screen** (default): Chat replaces the page at `/chats`.
  - **Floating**: a card over the page, anchored bottom-right, that can be moved
    (header grip, or arrow keys on it) and resized (top-left corner). Position
    and size are kept on the device. When hidden, a **Chat ⌘J** button reopens it.
  - **Docked**: a column on the right of the page with the same visible divider
    as Chat first; the page narrows instead of being covered.

  Floating and docked Chat are page-aware like Chat first: the conversation sees
  the page, drafts are marked on the page and saved or discarded with the page's
  own buttons, and threads open inside the card or column (see
  [Navigation rules](#navigation-rules)). Whether the card or column is
  open is kept per browser tab, not as a history step. The header switches
  between floating and docked (saving the preference), goes full screen, or
  hides Chat. Below 768 px both behave as full screen.
- **Chat first** (opt-in): the conversation on the left, the current page on the
  right, and a navigation rail on the right edge.

Chat first was the default from 2026-11-11 to 2026-11-15. It went back to opt-in
until it matures; only a stored `chat_first` selects it, so people who never
chose land in Classic.

The app layout owns one long-lived
[`ChatModeShell`](../../apps/ui/src/components/chat-mode/chat-mode-shell.tsx)
and one [`ChatWorkspace`](../../apps/ui/src/components/chat/chat-workspace.tsx).
The panes are columns of one grid that only show and hide; nothing remounts, so
streams and drafts survive. There are no width transitions: the conversation is
always mounted, so nothing animates open or closed.

### Chat first

- Arriving at the app (`/`) lands on [Overview](org-home.md) with Main chat
  beside it. Classic lands on full-screen Main chat.
- **Splitter.** The divider between conversation and page is always visible: a
  bordered gutter with a grip, which turns primary when hovered, focused or
  dragged (an invisible divider made Chat and the page read as one surface). Dragging resizes (chat at least 360 px, page at least
  480 px), double-click resets, arrow keys step it, and dragging the chat to the
  right edge goes full screen. The width is kept on the device.
- **Main chat ▾** at the start of the conversation header
  ([`ChatSwitcher`](../../apps/ui/src/components/chat/chat-switcher.tsx))
  switches between Main chat and side chats and starts a new side chat. It is in
  every placement, full screen included. The page stays as it is: a new side
  chat is an empty draft in the same pane, not a trip to full-screen
  `/chats/new`, and its first send carries the page context like later sends.
  The chosen chat is kept for the browser tab's session.
- Links in a reply open in the page pane; they never replace the conversation.
- **Full screen** in the conversation header goes to `/chats` or `/chats/{id}`;
  **Show beside page** returns to the last page.
- Below 768 px both layouts behave as Classic.

### The URL describes the screen

The page pane is the route, so browser Back and Forward step through pages and
full screen. Full-screen chat is `/chats` (Main chat) or `/chats/{chat}`, and a
thread open inside it is `/chats/{chat}/threads/{thread}`. Beside a page the page
owns the address: the chat and the thread open in Chat's place are kept per
browser tab (`everruns.active-chat`, `everruns.open-thread`), with no
`?chat=open` or `?thread=` parameter (decided 2026-11-11, kept 2026-11-29).
`/threads/{id}` and `/chats/{thread}` are old addresses: they redirect to the
thread's one address inside the chat that started it.

An organization switch destroys the shell's state. The selected chat and open
thread are remembered per organization, in the browser tab: a chat from another
organization would answer 404 here and make the cross-org fallback switch back.
The mounted conversation
settles already-owned page tool requests even after the page changes: the same
original binding may finish, while navigation returns an unavailable-page result
instead of leaving the turn waiting or touching a different form. Full screen
never claims a new page binding. Threads are not selected as page editors. Page
context is enabled only beside non-Chat pages.

### Navigation rail

[`AppNavigationRail`](../../apps/ui/src/components/layout/app-navigation-rail.tsx)
shows the permitted sections as grouped icons with tooltips; Overview carries its
count badge. System pages, Settings and Dev fold into one menu so the rail stays
short. The profile menu (profile, organization, theme, layout, sign out) sits at
the bottom. Expanding the rail shows the regular sidebar without the Chat section;
the choice is kept on the device.

Rail destinations and visibility come from the existing navigation model,
including organization role, feature and policy restrictions. The rail receives
the shell's already-filtered sections and must not grow an independent page
catalog. Discovery does not prefetch destination content or render hidden,
disabled or restricted pages. Agent settings drawers mount within the page pane
with a page-only backdrop, leaving Chat accessible. Agents' columns respond to
the width of the page pane, not the browser viewport. Automatic transcript
scrolling targets its own container rather than scrolling ancestors and moving
the adjacent page.

## Navigation rules

Decided 2026-11-29 after every placement had grown its own navigation (a thread
could open in four places, had three addresses, and Back meant something
different in each). Wireflows: the chat navigation artifact in the project
library. These rules are the contract; a change that breaks one changes this
section first.

1. **Chat stays where you put it.** Picking a chat, opening a thread, going back,
   branching a reply, forking a recording and Continue in chat never move Chat
   between placements. Beside a page they open beside the page (and show a
   hidden floating or docked Chat); full screen stays full screen. Only the
   placement buttons (Full screen, Show beside page, Float/Dock, Hide),
   Cmd/Ctrl-Shift-J and the Classic sidebar move it. Classic with the
   full-screen preference has no beside placement, so those open full screen.
   **The Classic sidebar always opens full screen** (decided 2026-12-10):
   Main chat, a side chat and **+** go to `/chats`, `/chats/{chat}` and
   `/chats/new` even with floating or docked Chat. The sidebar is navigation
   between pages, and Chat is a page there; the floating card or docked column
   is reached with Cmd/Ctrl-J or its **Chat ⌘J** button. Chat first's expanded
   sidebar has no Chat section.
2. **One header everywhere.** The chat picker at the start; **Threads · N**, then
   the placement buttons, at the end. Full screen has the picker too.
3. **Threads open inside their chat, never in the page.** The hierarchy is
   Chat › Threads › Thread and ‹ goes up one level, naming its target
   (‹ Main chat, ‹ Threads). In wide full screen (at least 1280 px) Threads and
   the open thread sit beside the chat, with expand and close. Everywhere else
   (beside a page, floating, docked, narrow full screen) one level shows at a
   time in Chat's own column or card; the chat stays mounted underneath so its
   draft survives. Background work detail (`?task=` in full screen) follows the
   same rule.
4. **One list of threads.** Threads · N is the only list; transcript cards open
   the same thread. The picker lists chats only.
5. **One address per conversation.** See
   [The URL describes the screen](#the-url-describes-the-screen). Cmd/Ctrl-Shift-J
   and the placement buttons carry the open chat and thread both ways.
6. **A thread never shows a picker or its own Threads button.** It keeps the
   placement buttons.

Keys, the same in every placement: **Cmd/Ctrl-J** shows Chat and focuses its
composer, and hides Chat when the composer already has focus (floating and
docked hide; full screen returns to the page). In Chat first, where Chat is
always shown, it only focuses. **Cmd/Ctrl-Shift-J** switches full screen and the
page.

| From | Action | Result |
|---|---|---|
| Beside a page | Open a thread (Threads row or transcript card) | Thread replaces the chat in the same column/card; page and address unchanged |
| Beside a page | ‹ Threads, then ‹ Main chat | Threads list, then the chat |
| Beside a page | Full screen / Cmd-Shift-J with a thread open | `/chats/{chat}/threads/{thread}` |
| Full screen, wide | Open a thread | `/chats/{chat}/threads/{thread}`, thread beside the chat |
| Full screen, narrow | Open a thread | Same address, thread in the chat's place |
| Full screen | Show beside page / Cmd-Shift-J with a thread open | Last page, same chat and thread beside it |
| Full screen | Pick a chat or New side chat | `/chats/{chat}` or `/chats/new`, still full screen |
| Beside a page | Pick a chat or New side chat | That chat or an empty draft beside the page; open thread closes |
| Classic, any Chat preference | Sidebar Main chat, side chat or + | `/chats`, `/chats/{chat}` or `/chats/new`, full screen |
| Any | Branch a reply, fork a recording, Continue in chat | The new chat opens in the current placement |
| Any | `/threads/{id}` or `/chats/{thread}` | Redirects to `/chats/{chat}/threads/{thread}` |

Tests that hold these rules:
[`chat-workspace.test.tsx`](../../apps/ui/src/__tests__/chat-workspace.test.tsx)
(stacking, addresses, ‹ levels, redirect),
[`chat-mode-shell.test.tsx`](../../apps/ui/src/__tests__/chat-mode-shell.test.tsx)
(placement kept, thread carried both ways, keys),
[`chat-switcher.test.tsx`](../../apps/ui/src/__tests__/chat-switcher.test.tsx)
(chats only),
[`sidebar.test.tsx`](../../apps/ui/src/__tests__/sidebar.test.tsx) and
[`sidebar-chat-threads.test.tsx`](../../apps/ui/src/__tests__/sidebar-chat-threads.test.tsx)
(Classic sidebar opens full screen) and the browser history case in
[`chat-page-coverage.spec.ts`](../../apps/ui/e2e/chat-page-coverage.spec.ts).

## Threads panel

**Threads · N** in the conversation header opens the chat's threads (placement
per rule 3). N counts threads that are not resolved. In wide full screen the
panel opens by itself when the chat starts a new thread; elsewhere it would
cover the chat, so it waits. Rows are grouped by what they need (Needs you,
Working, Ready for review, Open, then Resolved collapsed); a coordinator thread
is one row titled by its first assignment, with the current assignment and its
latest status as the preview. Other background work the chat started keeps its
detail view.

The core **Settings → Chat** page uses the same guarded draft, saved review and
Undo flow for its independent Chat model. That setting applies to Main chat and
fresh side chats; it does not replace agent/session defaults. A new side chat's
model preview waits for organization settings and follows the same default
selection order as the server. See [model resolution](../foundations/models.md).

## Page context is data

[`ChatModeContext`](../../apps/ui/src/components/chat-mode/chat-mode-context.tsx)
is an optional page adapter. Every page within the authenticated shell
receives a browser binding, route and resource identity. Existing page-title hooks
supply readable labels. Explicit forms register their own identity and fields;
registration cleanup removes only its own adapter, so nested pages and dialogs do
not clear a parent's context.

An explicit read can return bounded summaries from active, successful query-cache
entries for the current organization and resource. A fixed projection excludes
credentials, configuration objects, conversation bodies and file contents; it is
not a cache dump or a background fetch. Operational/global queries without a known
tenant scope are omitted. Summary limits and truncation are reported. A right-pane
registry reads explicit React filters/tabs and mounted entity references; it never
scrapes the DOM or observes inputs in Chat, the sidebar or credential controls.

Each send snapshots context into **request-level message metadata**. Retrying a
send retains that snapshot and the original client message id even if the user
has navigated. Authored message text stays unchanged. A quiet context label is
rendered when the page differs from the preceding user message; navigation alone
creates no input event. Metadata contains a browser draft binding and revision,
not form bodies, credential inputs, or page HTML.
Only known tab, sheet and edit-mode query parameters travel with the route;
arbitrary callback parameters are excluded.

The managed Platform Chat opts into the `page_context` field of the existing
Message Metadata model-view provider. That provider supplies bounded JSON to the
model without changing stored message text. The annotation is expressly
untrusted data: identity resolves a reference, but neither labels nor routes
grant permission or widen the user's request. Other agents retain the default
timestamp-only configuration.

Manual Save, Discard and Undo create quiet UI action notes. Pending notes travel
with the next authored message, then render with that message's transcript.
They do not start unsolicited model turns. This deliberately reuses the current
message protocol instead of inventing a second conversation transport.

## Shared forms and read-only views

[`usePageFormDraft`](../../apps/ui/src/components/chat-mode/use-page-form-draft.tsx)
connects explicit, strict field schemas to existing React setters. The controller
has no API client or Save callback. Text-only integrations project an independent
field-name allowlist, so passing additional local state cannot expose a credential.
The returned patch schema describes the fields actually supported on that form;
unknown fields, invalid values, read-only fields and stale revisions fail before
any setter. Closing and reopening a form rotates its binding even when values
are identical; captured adapters from the preceding lifecycle remain unavailable.
The channel type chooser exposes no draft until a type is selected. Returning to
the chooser expires that editor, including when the same type is selected again.
Patches preserve omitted values. A notice names changed fields and
offers guarded draft Undo, preserving later manual edits. Saved-baseline conflicts
keep dirty work and block the integration's Save action until it is discarded.

Cost-planner drawers register their own local forms above the Agent editor.
Guidance, workload assumptions, volume, cache/retry allowances and existing
resource inputs participate in draft review and guarded Undo. Only the visible
calculator registers; closing it or changing provenance expires its bindings.
Estimate edits need no Save and create no resource history or billing write.
Host prices remain read-only; inference and resource-row actions keep their
ordinary buttons.

Beyond Agents, integrations cover Harness creation/editing, Virtual Users,
Observer definitions, Eval creation, Model ID/display-name dialogs, declarative Capability metadata/skills/files,
Knowledge collection/source/account forms, Memory and legacy Knowledge-index
metadata dialogs, Skill creation, Sandbox-template metadata and non-credential
Channel text. Each exposes its supported subset; MCP headers/environment values,
API keys, channel auth, sandbox environment values and grants remain manual.
Existing scorer variants unsupported by the current Observer editor remain readable
with their scorer collection read-only; metadata edits preserve them.
Credential-bearing URL fields disable their adapter and incoming URL patches are
validated. No redacted credential is ever written back as a form value.

Tracing provides bounded destination status rows and a routing draft with normal
Save/Discard and history. Organization defaults retain their fixed routing mode.
Loading or failed policy reads mask underlying editors, including cached-data
failures. Receiver credentials, content capture and delivery actions remain manual.
Interface-language drafts use the registered locale catalog and affect this device
only; execution locale and resource history remain separate.

Providers have independent details, tracing and advanced Save forms. Their shared
page binding returns named forms and permits one named form per patch. A collection
uses the page title for its context chip, rather than the last registered form. Child
validation and the aggregate size check run before mutation. Opening/closing or
replacing a form rotates the collection binding. A dialog may take priority over
the underlying page form, then unmount cleanly back to that page.

Organization, Model defaults and Web search defaults stage both
mouse and Chat edits locally behind explicit Save/Discard controls. Organization Profile fields, invitation and account names,
provider connection metadata, model selection, MCP metadata, schedule editors,
eval cases, report-builder settings, Playground setup and queue metadata use the
same draft contract. Channel variants expose typed public configuration while
preserving nested authentication settings. Grants and approval policy remain manual.

Clean secondary forms follow refreshed saved values; dirty forms retain their
work and block Save on a changed baseline. Closing/reopening starts a new binding.
Credential and approval-only popups register a read-only context above underlying
forms, so typing beside a protected popup cannot edit the page underneath it.
Credential values, auth methods, queued/scheduled task payloads and generated tokens stay outside
these projections. Setup, financial actions, imports and uploads retain their
normal manual controls.

Operational views project the status rows actually displayed, with explicit load,
error and truncation state. Global durable summaries require the platform policy;
a tenant administrator role alone is insufficient. Monitoring reflects its visible
live, paused or replay state. These bounded scalar projections supplement the
existing scoped query summaries and never include arbitrary payloads or errors.
Settings navigation and viewport-based grids stack to the available page pane.
Account identity/configuration keep stable cache keys across organization switches,
so a later account refresh does not remount the page; see
[Authentication](../security/authentication.md). Organization label/role refreshes
update the active membership without switching its identity or resetting page caches.

Other operational pages, credential setup, approvals and financial actions
provide read-only context and retain their normal page controls. A missing
writable form is not permission to save the adjacent page through server commands.
Separately requested saved-resource operations retain the normal Platform Chat
command flow; a failed form patch must never be reinterpreted as permission for
a direct server save.

### Shared saved review

Personal Settings follow the split navigation: Account is the global private account name; Profile is the organization virtual-user profile. Console Profile saves resolve `/me` to the proved self binding before the normal revision guard and journal. Members can review their own profile without management permission; self-service cannot restore lifecycle. Runtime self-service writes share the resource lock, and unrecorded changes invalidate saved Undo. Connections, MCP servers and AI clients retain their existing protected projections.

Every supported existing-resource editor uses the same review
controller as Agents. A local draft shows Before/After values with field and
whole-draft Undo. Normal Save stays a user action. Before Save, the browser checks
the resource revision captured when editing began; the server checks it again
under the same resource lock ordinary writers and inverse Undo use. The response
identifies the exact committed revision, so a later writer cannot enter this
browser's review accidentally. Independent settings forms sharing an organization
also share that organization's conflict boundary.

Saved reviews survive page navigation within the organization. They show
Before/After, per-field Undo, Undo all and History. Undo requires the reviewed
revision, the resource's current edit authority and no dirty local draft. A newer
save refuses the inverse without overwriting it. A failed review read after a
successful Save is reported as saved; reloading history rebuilds the review
without resubmitting the mutation. Only the active page and mounted forms poll;
retained review groups are bounded. Organization changes dispose their receipts
and reject late callbacks. Reload keeps server history, while temporary review
markers start afresh.

The exact resource mappings live in
[`page-resource-history.ts`](../../apps/ui/src/components/chat-mode/page-resource-history.ts).
Model selection applies reviewed boolean changes in one transaction and returns
per-model revisions; Undo all is also atomic. It compares the picker-open values,
so a background catalog refresh cannot silently replace that baseline. Account
names and Sandbox Template metadata have inverses that preserve current credentials
and execution specifications. Channel configuration inverses use an explicit public
projection merged into current configuration; tokens, sign-in and approval policy
are never replayed. Provider diagnostics preserve current headers. Account profile history
is private to the account owner, independent of the active tenant, and is included
in account export and erasure.

Creation and irreversible actions retain draft review followed by their existing
submit controls. Undo does not delete a newly created resource, revoke an issued
token, unsend an invitation, replay a payment or dequeue a task. Protected settings
and arbitrary execution payloads remain manual. An inverse whose old values no
longer pass normal validation is refused with the review retained. Guarded schedule
Undo requires the durable PostgreSQL store to share the command transaction;
external stores and remote MCP subscription effects require direct review.

Dialogs and drawers originating in the right page portal into its stable container.
Chat, sidebar and global overlays retain their normal portal and modal behavior. While Chat is beside the page they are
non-modal and outside-pointer dismissal is disabled: focusing Chat keeps the form
mounted. Explicit Close/Escape still work. The common two-column page body responds
to the page pane's width.
Dialogs scroll within the available page height, keeping Save and Close reachable
when schedule previews, validation messages or draft diffs increase their content.

## Coverage of new interfaces

Authenticated pages have an explicit coverage inventory in
[`chat-page-coverage.json`](../../apps/ui/src/test-utils/chat-page-coverage.json).
Its regression gate fails on added or moved pages until their editor, view,
conversation, manual-action or redirect contract is reviewed. It tests the common
fallback binding and refusal behavior; a catalog entry is not a rendered-page or
live-model acceptance result. Field fixtures independently enumerate the shared
schemas and exercise each field, omitted-value preservation, read-only access,
revoked authority and stale baselines. Rendered editor and browser tests
complement these common contracts.

The tabbed Knowledge interface shares those contracts. Collection settings follow
clean refreshes and preserve dirty drafts on concurrent updates. Collection,
account, source and search views expose bounded displayed metadata. Search excerpts,
source configuration, credential bindings and raw errors stay outside those
projections. The shared file browser follows only expanded visible ancestors and
bounds its projection before walking a large catalog; file bodies and file-write
actions retain their manual controls. Its layout uses the page pane's width.

Agent and Harness display translations use a bounded locale-keyed draft schema;
translations cannot alter execution instructions or stable resource identity.
They follow the resource's ordinary Save, saved review and guarded Undo. Interface
language is a separate device preference staged until Save. It has no server
entity history.

Manager notes acquire their own high-priority sheet binding. They are readable
only when the authorized sheet is open, writable only after Edit, and retain the
notes endpoint's own expected revision on Save. Draft diffs and Undo stay local;
notes writes remain context-history entries rather than resource-snapshot inverses.
Protected history, sandbox and file overlays mask underlying writable forms and
restore their bindings on close. Installation health exposes status and check
identity only after platform-policy authorization; diagnostic payloads remain out.

## Live Agent drafts

The Agent page registers a typed form adapter with the shell. The managed
Platform Chat receives `read_page_draft` and `patch_page_draft` as ordinary
[client-side tools](../execution/client-side-tools.md) for every organization.
Both the gRPC and in-process worker loading paths add them. Server-resolved tool definitions must survive the internal transport
and the worker projection into portable Agent definitions; adding tools only
before transport silently loses them in a separate-worker deployment. The tools
stay directly callable alongside the Bashkit shell.

A message's browser binding scopes the tool to the Agent mounted beside that
send. Reading returns the current unsaved instructions, branding, configuration,
starters, initial files, network settings, and sandbox policy as untrusted data.
These explicit reads become durable tool results in the conversation, like other
tool output. Dedicated credential/setup inputs, connection grants, and independent
integration resources are outside the adapter. Sandbox policy is readable but
edited through its dedicated form. The patch schema owns the supported fields;
unknown fields fail before any form value changes. Reads and resulting drafts are
bounded to 256 KiB; oversized forms fail explicitly rather than truncating values.

Patches require the binding and exact current draft revision. Manual edits,
refreshed server definitions, or write restrictions invalidate stale revisions.
A patch preserves omitted fields and enters the ordinary edit mode. It makes no
API save. The existing Save validates and persists the complete draft; Discard
resets it. A separate draft notice and field markers identify Chat's unsaved work.
Draft Undo restores the preceding form values, including earlier manual edits,
and refuses to overwrite manual edits made afterward. A manual edit between Chat
patches establishes a new Undo baseline.

The conversation must project a client-tool request into its waiting state; an
earlier session activation cannot mask that pause. Resuming model work returns
the UI to active. Otherwise the browser can receive the request without ever
executing it.

The browser executes only the latest runtime request correlated to the authored
message and a binding it owns. A different page, organization, or browser cannot
reuse the old adapter. Other browsers leave the request for its originating
browser; closing that browser relies on the normal client-tool timeout. Mixed
page/interactive client batches return errors without applying changes or
answering questions. Result delivery retries reuse cached results and never
reapply a patch. When a delivery settles, execution rechecks requests that arrived
while the HTTP reply was pending; failed deliveries still require explicit Retry. This is a typed runtime protocol, never assistant-prose parsing,
DOM scraping, or an extension of the separate WebMCP confirmation workflow.

The Platform Chat prompt routes adjacent-Agent requests through this adapter,
reads manager context before editing, and reports that the result is unsaved.
An unavailable or stale draft is not permission to fall back to a server write.
Without a browser adapter, the existing platform-command editing flow remains.

## Attributing saved changes

[Entity history](../execution/change-reasons-and-manager-context.md) records the
originating session and numbered snapshots. The shared review controller follows
only changes attributed to the active Chat instance or a correlated browser Save. It
never infers a mutation from tool-output prose or the administrator audit log.
A foreign writer ends the uninterrupted Chat sequence, including writes between
polls. Undo can reach only the Chat sequence after that writer.

Agents retain inline gold field markers for instructions and supported settings;
all pages use the shared saved-review panel described above. Dismissal clears
presentation state and leaves saved configuration and history intact. A reload
starts a fresh observation baseline while History remains available.

Selected-field Undo runs through the resource's normal update validation,
permissions and manager context. Unsupported old values refuse the inverse and
keep its receipt; the UI must not treat a failed inverse as a successful Undo.
Replacement-style update commands receive current values for unselected settings
so a field inverse cannot reset other saved configuration through input defaults.
Secrets and protected authority remain current. A dirty form keeps its values
when the saved definition changes and blocks Save until Discard rebases it.
Dismissing review markers does not remove that conflict.

## Integration decisions and next slices

- **Runtime revisions:** the exploration assumes old sessions are pinned. The
  current runtime records the starting revision for traces but resolves live
  Agent configuration between turns. Keep that runtime contract during this UI
  refactor; revision pinning requires an explicit runtime decision. Do not claim
  that an edit retroactively changes a running turn.
- **Granularity:** field undo is the initial safe inverse. Per-line prompt
  inverses and individual tag-chip inverses need a finer change representation;
  the prototype's per-line gold marking is not yet the shipped contract.
- **Navigation from Chat:** entity links already open in the adjacent page.
  Autonomous page navigation needs an explicit, bounded UI command protocol;
  never navigate by scraping arbitrary shell output or assistant prose.
- **Related resources:** MCP capabilities/configuration stored in the Agent
  definition follow its history. Credential values, independent connection
  grants and child resources use their own authorization and inverse policies;
  restoring an Agent must not restore an independent resource or a secret.
- **Resource history:** shared context and form drafts do not imply saved-change
  attribution or inverse Undo. Add those only with that resource's authorization
  and revision-guarded history contract; do not clone the shell per page.
- **Model choice:** Chat beside the page hides the model chip when a model resolves; retain
  the recovery picker when none is configured. It uses the existing managed
  session/model resolution instead of creating another model setting.
- **Render failures stay in Chat:** Chat renders in the shared `(main)` layout, beside a page
  and in full screen, so a conversation that throws while rendering would otherwise reach the
  app's top-level error page and blank the console. Chat has its own error boundary that keeps
  the page working, resets when another chat or thread opens, and sends the error and its
  component stack to the server log (`everruns_server::client_error`), as the page-level error
  pages also do. No crash data is stored in the database.

## Verification

Focused tests cover persistent shell/page state, organization reset, metadata
placement and retry preservation, attribution to this Chat, saves between polls,
partial undo, stale failure and dismissal. Server tests cover selected-field
restore, conflict rejection, and fields that cannot be restored. Draft tests cover
live unsaved reads, atomic patches, version and permission conflicts, preserving
manual edits through Undo, bounded values, and retry without duplicate execution.
Manual rollout
verification must still exercise a real model save, settings sheets, manual-draft
conflicts, light/dark modes, mobile fallback and reduced motion on a running stack.

## Continue with an issue in Chat

Health findings and System diagnostics share **Continue in chat**. The action
opens the person's Main chat beside the issue when that layout supports it,
otherwise full screen. It drafts a readable question with the visible issue
summary, affected agent and return link. It preserves existing unsent text and
requires the person to Send; it never starts a model turn by navigation.

The handoff is bounded, tab-local and keyed by the same account, organization
and session identity as draft recovery. A newly mounted or already open composer
consumes it once. Logout retires queued context; an organization change while
opening cannot move an issue into a different organization's chat. No issue
body enters the URL. The reference is context, not authority: platform actions
still require current server permissions and the assistant must check live state.
