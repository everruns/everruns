---
type: Spec
title: Portable agent packages
description: One authored agent contract shared by Platform transports and Framework hosts.
tags: [agents, portability, framework]
---

# Portable agent packages

A package transfers authored behavior and assets, including complete skill trees and agent portraits.
The shared [codec](../../crates/core/src/agent_package/mod.rs) owns parsing,
normalization, bounded materialization and semantic diffs. UI, REST, CLI,
Platform Chat, MCP and Framework hosts reuse it; transports do not maintain
independent manifest formats. Existing simple Markdown remains an input form.
The codec is a module in `everruns-core`, following the existing
[crate layout](../project/crate-layout.md), rather than another published package.
`agent-package` enables in-memory formats, ZIP and virtual folder handling;
`agent-package-fs` separately enables native disk reads and writes. Core defaults
stay empty. The Framework includes disk loading by default and exposes the same
feature for applications that disable its defaults.
Public authoring instructions and field reference live in the
[product guide](../../docs/how-to/define-agents-as-files.md) and
[format reference](../../docs/reference/agent-package.md). The
[public authoring schema](../../docs/schemas/agent/v1.json) is generated from the
manifest types; docs builds check freshness and publish it for editor validation.

## Portability boundary

Exports use addressable names and provider-visible model names. Runtime resource
IDs, tenant identity, connection grants and executable host closures remain
host-owned. Imports resolve dependencies under the destination's existing
permission, feature and capability policies before mutation. Missing bindings
fail explicitly. A complete import replaces authored configuration; channel
intent is upserted, with new channels disabled by default and opt-in draft enablement.
Live changes use the same publication permission preflight as channel updates.
Existing activation and credential
bindings remain destination-owned, and omitted channel bindings survive.
Triggers follow the same split: schedule and event settings travel, while webhook
tokens, auth and the conversation a trigger posts to stay with the destination.
Saved scripts travel inline in the manifest, so a trigger that runs one imports
with it. A pull-only GitHub source owns only the scripts its package declared
(`package_owned`, [package scripts](../../crates/server/src/domains/agents/package_scripts.rs)):
scripts an agent saves for itself stay local, and a repository-owned script
cannot be rewritten by the agent it guards.
`requires` states what the destination must provide (providers, connections by
provider and name, GitHub App permissions, credentialed channels, secret names);
[validation](../../crates/server/src/domains/agents/package_requirements.rs)
reports each as met or missing and never refuses a package for it.

The canonical directory is a definition alongside its declared files. File paths
stay relative to that directory through export, Agent Files and Session Files;
provider-specific working-directory prefixes are host details. Canonical skills
use their runtime-relative location, so skill assets require no path remapping.
The codec accepts legacy layouts and authoring field aliases on import, while
new exports use the canonical layout. Explicit empty selection suppresses legacy
file discovery. Ambiguous automatic skill discovery requires an explicit choice.

Disk loaders read declared roots and conventional companion assets. ZIP is the
folder transport. Platform ZIP downloads bundle all direct team agents, including
linked agents, under `team/`. Import makes those snapshots created
children at the destination; it never copies service connections or grants. Text
and continuous-source exports retain linked names. The existing one-level
package limit still applies, and nested teams fail validation rather than being
silently omitted. Server commands read workspace paths through session file
commands, never through the server host filesystem. Collection rejects traversal
and symlinks and excludes hidden credentials. File bodies in diffs are represented
by digests; MCP credential requirements stay unresolved until explicitly bound.

## Execution and success bar

The [Framework adapter](../../crates/everruns/src/package.rs) and
[serve adapter](../../crates/serve/src/agent.rs) reuse the existing runtime.
Assets are frozen when loaded. A serve build digest includes package contents.
Channels describe ingress intent; hosts bind transports independently.

Round trips preserve instructions, execution settings, binary initial files and
all skill assets across text, folder and ZIP representations. Acceptance includes
executing imported definitions, reading bundled assets through runtime tools,
serving a real session, and comparing against the result after import. See the
[codec tests](../../crates/core/tests/agent_package.rs),
[Framework tests](../../crates/everruns/tests/facade/package.rs),
[Platform tests](../../crates/server/tests/domain/agent_packages_test.rs), and
[serve tests](../../crates/serve/src/wire_tests.rs).

## Portrait portability

Portraits carry image bytes rather than deployment avatar IDs, URLs or provider
provenance. Folder and GitHub inputs may reference safe relative image assets;
text is self-contained and ZIP keeps separate portrait assets for the root and
every bundled team member. Portraits never become workspace files. Omission
preserves existing destination branding; explicit removal is authored intent.
The codec bounds encoded/decoded bytes and paths, while the Platform reuses its
image decoder and pixel bounds before mutation. Semantic previews contain image
digests and sizes, never encoded image bodies. GitHub write-back preserves owned
paths and unrelated repository files; avatar edits share source ownership and
conflict rules with other authored agent settings.

## Display localization

Locale-keyed display overlays belong to the authored package. They survive text,
folder and ZIP round trips, semantic diffs, imports and clones. Stable addresses
and execution instructions remain canonical. The shared
[localization contract](../../crates/contracts/src/runtime/localization.rs)
owns normalization and bounded validation; transports do not define independent
translation formats. Complete imports replace overlays, while partial API edits
preserve omitted fields. Revision restore includes overlays and clears newer
translations when restoring a revision that predates them.

## File lifecycle

The Agent owns the starting snapshot. Session creation seeds a newly
created file lineage once; attaching to an existing lineage preserves its current
files and rejects request-level seeding. Agent import or edits affect future
sessions. Existing-file updates use the file APIs after an explicit review/diff.
Forks copy current files; compute recovery restores committed files and does not
reapply the starting snapshot. The product calls these views Files while the
existing durable Workspace resource retains its storage identity. See the
[creation boundary](../../crates/server/src/domains/sessions/service/create.rs)
and [workspace ownership](workspace.md).

## Import review

Validation returns an authored preview before mutation, even when destination
binding fails. It includes instructions and configuration; assets are represented
by relative paths, byte sizes, permissions and digests, never file bodies or resolved
credentials. The UI reviews that same validated candidate and human-readable
changes before import. Invalid dependencies disable applying the candidate.

## Continuous sources

[GitHub Agent sources](agent-sources.md) reconcile this same portable contract into
a bound Agent. Source ownership is enforced by domain commands; the package stays
independent of its deployment connection, branch and applied revision.

## Guided template adoption

A package may carry a versioned setup contract. The shared
[setup compiler](../../crates/core/src/agent_package/setup.rs) validates bounded
JSON Schema inputs and explicit configuration destinations, then produces a
normal package. It performs no credential lookup or executable installation.
Runtime builders refuse unresolved templates. Conversation targets remain host
bindings; they never enter portable trigger configuration.

The Platform stages a paused shell with draft channels and stores the original
materialized package, saved answers, source provenance and a revision separately.
[Setup commands](../../crates/server/src/domains/agents/package_setup.rs) expose
inspection, partial save, configuration and activation through the ordinary
command registry, so UI, CLI, MCP and Platform Chat share authorization and
validation. Stale writes fail; configuration and its receipt commit together.
Configuration creates disabled schedules and leaves the lead paused. The explicit
Start action checks requirements, publishes declared enabled channels, binds schedule
conversations and enables triggers under normal publication authority. Slack
OAuth during adoption defers its ordinary publish-on-install behavior.

A GitHub template is adopted from the reviewed immutable source snapshot without
a continuous source binding. Continuous sync refuses unresolved templates:
ordinary sync ownership would otherwise replace installation-specific values.
Incomplete exports retain the original template; completed exports describe the
configured agent with existing credential redaction. Public authoring guidance
lives in the [template skill](../../skills/everruns/references/agent-templates.md).
