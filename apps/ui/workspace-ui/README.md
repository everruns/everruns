# Everruns Workspace UI

React components extracted from the original Everruns console, used by the console,
published Applications, and standalone Work Chat. The console is the reference
implementation; shared behavior changes here and reaches every host.

## Components and ownership

| Export                                    | Owns                                                                                                                                 | Host supplies                                                                                          |
| ----------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------ |
| `ChatComposer`                            | Text entry, IME-safe Enter/Shift+Enter, scoped slash/mention autocomplete, focus, attachment picker, voice and Send/Stop interaction | Controlled draft, readiness, commands, translated labels, upload/send callbacks, model/effort controls |
| `ChatMessage`                             | Original prose/tinted-user layout, attachments, reactions and action row visibility                                                  | Rendered message content, work, actions and capability checks                                          |
| `TurnWorkLog`, `WorkLogEntries`           | Original elapsed timer, turn status, sticky disclosure choice, lazy body mounting, paged steps, persistent attention cards           | Normalized turn state, localized labels, steps and attention content                                   |
| `AttachmentList`, `CopyButton`            | Upload states, previews, removal, copy feedback and clipboard errors                                                                 | Authorized preview URLs, labels, callbacks and an optional tooltip renderer                            |
| `RoomComposer`, `RoomFeed`, `RoomMessage` | Room entry with Ctrl/Cmd+Enter, identity/message/action layout                                                                       | Draft, reply context, member controls, paging and thread data                                          |
| `FileWorkspace`, `FileDocument`           | Directory navigation, Markdown/source preview, editing, cancellation, save errors                                                    | Explicit file source, optional writes, deletion confirmation, labels                                   |
| `MarkdownRenderer`                        | Original Words streaming engine, lazy highlighting/diagrams, restricted raw HTML                                                     | Text, citation decorations and optional artifact-link handling                                         |

`MessageBody` and the composer surface/input/toolbar remain available for extensions.
The high-level components are the normal entry points. Console event interpretation,
model/provider discovery, citations, approval tools and generative UI integrations remain
host adapters. They compose into the shared views without importing platform services
into the package.

## Consume

```tsx
import { ChatComposer, ChatMessage, type ComposerLabels } from "@everruns/workspace-ui/chat";
import { RoomComposer } from "@everruns/workspace-ui/rooms";
import { FileWorkspace, type WorkspaceFileSource } from "@everruns/workspace-ui/files";
import { MarkdownRenderer } from "@everruns/workspace-ui/markdown";
import "@everruns/workspace-ui/styles.css";
import "@everruns/workspace-ui/markdown.css";
```

Pass copy from the host's localization catalog. Supply controlled drafts and callbacks;
submit callbacks should report transport failures through the host's error UI. A missing
optional capability omits its control. `disabled` locks entry but leaves the composer’s
model/settings slot available for recovery. `canSubmit` also gates keyboard submission.
Autocomplete only intercepts keys from its own input; multiple composers can coexist.

Themes use semantic `--er-*` CSS variables. Defaults work without Tailwind. The console
maps Slate tokens; published workspaces map publisher-owned theme tokens. A different
theme styles the same component tree. React and React DOM are peers, not bundled copies.

A file source's `key` identifies its resource and audience. Changing it resets file state
and retires previous reads. Omit `writes` for read-only access; the host and server still
own authorization. A URL supplied for an attachment must already belong to that host's
authority. The package never constructs platform URLs or acquires credentials.

## Build and verify

This remains a **private package**, consumed as source by the two Next.js builds. Its
location inside `apps/ui` preserves both existing Docker build contexts. No registry
release is implied by building it.

From the repository root, after installing UI dependencies:

```sh
pnpm --dir apps/ui/workspace-ui run build
pnpm --dir apps/ui/workspace-ui run test:package
pnpm --dir apps/ui/workspace-ui run test:boundary
pnpm --dir apps/ui exec jest --runInBand workspace-ui/tests/chat.test.tsx
cd apps/ui/workspace-ui/.package && npm pack --dry-run
```

The independent TypeScript build has no app aliases or Next configuration. `.package/`
contains ESM JavaScript, declarations, explicit entry points, CSS, README and MIT license.
It retains `private: true`; publication needs a later API/versioning and release review.
Native React SSR tests import compiled output without either host. Interaction tests cover
IME, keyboard navigation, multiple composers, readiness, mentions and clipboard failures.
The original console chat-panel/work-log tests now exercise the extracted components;
published browser tests cover themes, recovery, widgets, attachments, rooms and memory.

`tests/boundary.test.mjs` rejects host, Next, API-client, network and credential dependencies.
Platform adapters retain platform APIs. Published adapters retain same-origin Application /
Work Chat APIs. Do not introduce an API client or global app provider into this package.

### Browser smoke recordings

With the console running locally, the smoke configuration records full-page, docked,
floating and threaded Chat, Playground Chat, Rooms and Memory files:

```sh
PLAYWRIGHT_BASE_URL=http://localhost:9120 pnpm --dir apps/ui exec playwright test --config playwright.smoke.config.ts
```

Set `SMOKE_GALLERIES=1` against a **development** server to record the original Chat,
attachment, work-log and Markdown reference galleries. After editing this local file
dependency, run `pnpm --dir apps/ui install --frozen-lockfile` and
`pnpm --dir apps/chat-ui install --frozen-lockfile` to refresh the consumers' installed
copies, then restart development servers before checking the rendered result.
Set `SMOKE_LIVE=1` against the canonical `AUTH_MODE=none` local proxy to verify Room and
Memory persistence without API fixtures. That opt-in check creates uniquely named local
resources and leaves them available for inspection.

Published Application / Work Chat recordings use the publication fixture server:

```sh
pnpm --dir apps/chat-ui exec playwright test --config playwright.smoke.config.ts
```

`CHAT_TEST_PRODUCTION=1` selects a prebuilt published production server. Recordings,
screenshots and JSON results are written under `.local/test-results/workspace-smoke/`.
Fixture coverage is UI evidence, not certification of OIDC, tenant isolation or live LLM
execution. Keep those checks separate in the smoke report.
