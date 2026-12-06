---
type: Decision
title: Shared Workspace UI
description: Chat, Room and Memory presentation is shared between the console and published workspaces without sharing their authority or transport.
tags:
  - ui
  - applications
  - work-chat
---
# Shared Workspace UI

## Decision

The console and published Applications / Work Chat consume one private React source
package, [`@everruns/workspace-ui`](../../apps/ui/workspace-ui/README.md). Matching
colors in separate implementations is insufficient: fixes to message layout, composers,
Markdown rendering and file editing must reach both hosts through the same component.

The original console components are the source of truth. Extract their behavior into
the package and replace console implementations with adapters; do not build a second
published implementation and wrap both in common primitives.

Shared components own presentation and local interaction state. Host adapters own data
loading, paging, streaming, room threads, permissions and mutations. Components accept
content, translated labels, action slots and narrow callbacks. The file workspace takes
an explicit source whose absent write operations produce a read-only UI. Switching its
source key resets the selected file and discards late reads from the previous resource.

The package imports neither host and has no network, organization, authentication,
credential, route or platform API dependency. Published adapters retain same-origin
Application / Work Chat APIs. Sharing UI never admits platform credentials into those
bundles or changes the server's authorization decisions.

## Presentation and extensions

The original Chat composer owns input, slash/mention keyboard navigation, attachment
selection, voice controls and Send/Stop behavior. API controls and upload transport stay
in the adapters. Autocomplete is scoped to its input and IME confirmation cannot submit.
The original reply layout, attachment presentation, copy feedback, and folded work log
also live in the package. Work-log bodies mount lazily, retain the user's disclosure
choice across completion, and page large logs. Attention cards remain outside the fold.
Live clocks start after mount so server markup and initial hydration agree.

Room entry uses the original Ctrl/Cmd+Enter interaction in both hosts. Memory shares its
file workspace. The Markdown engine, safe HTML allowlist, lazy highlighting and diagrams
are shared too. Console event interpretation, citations, model menus, approvals and
runtime-specific tool views compose through explicit props and slots. Published artifact
navigation stays publication-scoped. Entries and History remain console Memory views
alongside the shared Files tab.

Slate semantic tokens remain the console design source. The shared stylesheet maps them
to workspace tokens; publisher themes map those same tokens and adjust the layout.
Theme variants must not become separate feature implementations.

An independent TypeScript build produces private ESM/declaration/CSS artifacts with
explicit exports and an MIT license. Plain React SSR tests run against the compiled
chat entry without Next, app providers or Tailwind. Registry publication and a stable
external API commitment remain future work.

The browser CSP permits WebAssembly compilation for Words with `wasm-unsafe-eval`;
production continues to prohibit general JavaScript `unsafe-eval`. The Markdown engine
retains the console's restricted raw HTML policy and disables diagram links and images.

## Evidence and maintenance

The package's boundary test rejects host/API/network dependencies and checks both hosts
consume the shared surfaces. Console component tests cover read-only behavior, failed
saves, cancellation and cross-resource late reads. Published browser tests exercise both
themes, chat history, room threads, Memory edits and responsive navigation. Both builds
transpile the same package, and both Docker dependency stages include it.

Recording configurations in [console](../../apps/ui/playwright.smoke.config.ts) and
[published UI](../../apps/chat-ui/playwright.smoke.config.ts) capture the shared runtime
surfaces. Console coverage includes full-page, docked, floating and threaded Chat,
Playground, Room inspection and Memory files; development galleries cover attachments,
work logs and Markdown previews. The opt-in local-backend scenario verifies Room replies
and Memory saves survive reload and independent API reads. Fixture recordings do not
prove OIDC, production audience isolation or live model execution.

## See also

- [Chat Experience](chat-experience.md)
- [Markdown Messages Rendering](markdown-messages.md)
- [Applications](../integrations/applications.md)
- [Memory](../runtime-resources/memory.md)
