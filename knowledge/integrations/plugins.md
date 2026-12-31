---
type: Specification
title: "Plugins"
description: "Plugin host: marketplaces and cross-host plugin packages installed as capabilities."
tags:
  - everruns
  - integrations
---
# Plugins

## Abstract

A Plugin is an installable package. Everruns accepts the portable
[Agent Plugins](https://agent-plugins.org/specification) format (1.0.0 and 1.1.0) and the
legacy cross-host directory formats used by Claude Code, Codex, and Cursor.
Installing either dialect into an organization produces a capability with
reference `plugin:{install_public_id}` that agents and harnesses enable like any other
capability.

The control plane owns hydration of installed definitions. Durable execution
transports the complete hydrated capability configs for agents and harnesses,
not only their references, so the worker evaluates the same definition that
passed install-time compilation. Older workers remain readable through the
reference-only compatibility path, but data-backed contributions require the
full config contract.

Portable packages use root `plugin.json`, fixed `skills/`, optional root
`mcp.json`, and from 1.1.0 an optional root `hooks.json`. Every component file
targets the manifest's version; a mismatched `$schema` disables that
component. Legacy packages continue to use their host-specific hidden manifest,
component path overrides, `commands/`, `agents/`, and `.mcp.json`. A canonical
root manifest takes precedence when both forms are present; Everruns-only
behavior belongs under the `com.everruns` extension namespace.

A Marketplace is an org-registered catalog in the `marketplace.json` format.
A first-party default marketplace ships preconfigured for every organization,
but it is a regular marketplace row, nothing about it is special-cased in
code.

Direction matters relative to existing specs:

- **Outbound**: Everruns packaged as a plugin for coding agents (Claude Code,
  Codex, Cursor, Gemini CLI) lives in its own repository,
  [everruns/plugins](https://github.com/everruns/plugins), which owns its
  format, skills and checks. It moved out of this repository so it releases
  on its own schedule, hosts do not clone the monorepo to read a 1 KB catalog,
  and its skills defer to the server (`--help`, `discover`, server
  instructions) instead of restating the API.
  The one product skill, `everruns` with its task guides under `references/`,
  is authored in the core repository's [`skills/`](../../skills/) tree and
  distributed as a complete copy in the outbound plugin; the plugin owns no
  skill text. `SKILL.md` stays independent of the invoking host; interface
  procedures live in the CLI and MCP guides. The plugin repository owns its
  MCP configuration, release version, and generated listings.
- This spec is **inbound**: Everruns consuming plugins in the same format.
  The outbound plugin doubles as the first dogfood content: `everruns`
  must install cleanly into Everruns itself, from the default marketplace.

## Why not just declarative capabilities

Persisted declarative capabilities ([capabilities.md](../execution/capabilities.md)) are
the right *runtime* model: data-only contributions (system prompt, skills,
text file mounts, scoped MCP config) with no arbitrary server-side code. A
plugin install **compiles into the same declarative definition shape** and
reuses its hydration, validation, size limits, and worker execution path
unchanged.

What plugins add is the layer declarative capabilities deliberately lack:

- **Interchange format**: consume packages authored for Claude Code, Codex,
  or Cursor without conversion, at least partially. Unsupported components
  degrade to install warnings, mirroring Claude Code's own tolerant loading
  policy for unrecognized fields.
- **Distribution**: marketplaces, sources (git repo, subdirectory, URL),
  versioning, and pinning.
- **Provenance and lifecycle**: where a capability came from, which version
  is installed, update/uninstall semantics. A declarative capability is
  org-local and hand-edited; an installed plugin is a managed artifact whose
  compiled definition is regenerated on update, never edited in place.

## Component mapping

One plugin installs as one capability. Manifest fields and components map to
capability contributions:

| Plugin component                  | Capability contribution                                       |
| --------------------------------- | ------------------------------------------------------------- |
| `name`                            | capability display/discovery name                             |
| `icon`                            | bundled relative SVG, validated and embedded in capability metadata |
| `displayName`                     | `display_name`                                                |
| `description`                     | `description`                                                 |
| `version`, `author`, `homepage`, `repository`, `license`, `keywords` | install provenance metadata (not runtime) |
| `agents/*.md`                     | system prompt contribution: each agent file rendered as a named persona/instructions section |
| `skills/<name>/SKILL.md` + files  | skill packages (same shape as `DeclarativeCapabilitySkill`)   |
| `commands/*.md`                   | user-invocable skills (`user_invocable: true`); frontmatter `name`/`description` carried over |
| `mcp.json` or legacy `.mcp.json` / `mcpServers` | scoped MCP servers; portable Streamable HTTP and legacy HTTP entries are SSRF-validated like all scoped MCP config |
| `userConfig`                      | *(phase 2)* capability `config_schema`                        |
| `hooks.json` (Agent Plugins 1.1.0)  | portable hooks: `UserHookSpec`s run by the portable executor; the capability becomes `risk_level: high` ([user-hooks.md](../runtime-resources/user-hooks.md), "Portable plugin hooks") |
| `displayName`, `privacyPolicyUrl`, `termsOfServiceUrl` (1.1.0) | display name; the two URLs are install provenance metadata |
| legacy `hooks`, `lspServers`, `monitors`, `themes`, `outputStyles` | ignored; surfaced as install warnings |

Notes:

- `agents/*.md` are subagent definitions on other hosts. Everruns has no
  per-plugin subagent runtime, so v1 folds them into the capability system
  prompt (the user-visible contract: "this plugin teaches the agent these
  personas/behaviors"). Mapping them to agent blueprints or subagent
  definitions is a possible later phase; the install pipeline keeps the raw
  files so re-compilation can change the mapping.
- Portable hooks run in the session's virtual shell with the plugin's text
  files (outside `skills/`, `commands/`, `agents/`, `assets/`; at most 64
  files and 512 KiB) mounted read-only. Invalid handlers and unknown events
  are skipped one by one with install warnings. Legacy host hook formats
  (Claude Code `hooks/hooks.json`, manifest `hooks`) are shell commands for
  the authoring host and stay ignored.
- Per-server `extensions["com.everruns"]` in a 1.1.0 `mcp.json` takes
  precedence over the manifest-level `com.everruns.mcpServers` entry.
- Portable names follow the Agent Plugins schema; legacy names retain the host
  convention. Names are unique per organization across installed plugins. The
  server capability identity is the install public ID; standalone runtimes
  without install rows use the manifest name in the `plugin:` namespace, whose
  persisted columns accommodate the portable 64-character maximum plus the
  prefix.
- Icon paths must stay inside the package and resolve to a bounded UTF-8 SVG.
  Active content, external references, data URLs, and remote URLs are rejected
  with an install warning and use the neutral plugin fallback instead.

## OAuth-authenticated MCP servers

A legacy plugin's `.mcp.json` server may declare `"auth": "oauth"` (alias
`"auth_mode": "oauth"`) to require an OAuth connection, the pattern used by
remote MCP servers like Resend (`https://mcp.resend.com/mcp`). Every server must
also declare `actsAs` as `none`, `service`, or `user`. OAuth requires `service`
or `user`; `none` cannot use OAuth. The compiler preserves both values on the
compiled capability contribution. Two
fields plugin content can **not** set are enforced at compile time (dropped
with a warning): `oauth_provider_id` (the host assigns it) and any `api_key`
(a package cannot carry key material). Only `"none"` and `"oauth"` are accepted
auth modes; anything else warns and degrades to `none`. Literal `headers` are
preserved and only ever sent to the plugin's own server URL.

**Install-time anchoring.** An OAuth MCP server needs a stable per-org provider
id and somewhere to persist discovered authorization-server metadata plus the
dynamically registered OAuth client. Rather than a parallel store, install
creates one linked org `mcp_servers` row per OAuth server, the *anchor*, held
in `status = disabled` so it never becomes a runtime capability and never
resolves by tool prefix. The compiled definition's `oauth_provider_id` is set
to the anchor's `mcp_oauth_{uuid}`. This reuses the existing MCP-OAuth
machinery unchanged:

- The anchor surfaces in `GET /v1/platform/user/connections/providers` as an OAuth
  provider, so the standard authorize/callback flow
  (`/v1/platform/user/connections/{provider}/authorize`), dynamic client registration,
  and encrypted token storage all work against it.
- At execution, the worker resolves the session's connection token for the
  server's `oauth_provider_id` and injects it as a `Bearer` header. When no
  token is connected, the MCP executor returns a `connection_required` tool
  result, rendering the inline "connect" prompt instead of a raw 401.

Connection providers use the plugin's display name (and the server name when a
plugin contributes more than one OAuth server), so package identifiers do not
leak into the user-facing Connections list. Connection resolution and live
tool discovery run again for each reasoning turn. A connection completed while
a session is open is therefore available on that session's next turn; starting
a new session is not required.

Anchors are reused across plugin **updates** while the server URL is unchanged.
A changed URL replaces the anchor and rotates its provider id, requiring users
to reconnect rather than risking refresh of an old grant against a new OAuth
authority. Anchors are removed when a server is dropped from the plugin and
deleted on **uninstall**.
Because the provider id is always assigned server-side from a host-created row,
plugin content can never bind to another provider (e.g. `github`) and read
tokens connected for it (`TM-PLUGIN-004`).

**Token refresh.** The connection resolver refreshes short-lived OAuth access
tokens lazily when they are expired or within 60 seconds of expiry. Refreshes
use the anchor's registered OAuth client through the host egress boundary;
concurrent resolution of one grant is coalesced, and rotated access/refresh
tokens are persisted atomically for both session-scoped and user-scoped
connections. A rejected refresh fails closed to the standard
`connection_required` reconnect flow. This applies equally to plugin anchors
such as Resend (whose access tokens last about 15 minutes) and org-managed
OAuth MCP servers.

Agent Plugins deliberately leaves authentication to the client. Portable
packages request the same behavior through
`extensions.com.everruns.mcpServers.<server>`, with `auth` and required `actsAs`
fields. `oauth` and `none` are the supported authentication values.
Authentication data never enters portable `mcp.json`.

**Legacy installed definitions.** Definitions compiled before `actsAs` became
required stay repairable. An inline server with no OAuth or preset credential
source is read as explicit `none` without rewriting the stored definition. An
authenticated server with no identity remains installed but inactive: the
capability is listed as `needs_identity`, cannot be assigned or enabled, and
cannot hydrate into a runtime. An owner or admin must choose `user` or
`service` for each named server through the installed-plugin management API or
UI. The update changes only those selected server entries; it does not infer
from organization presets or rewrite other installed definitions.

## Plain Agent Plugins MCP servers

A portable `mcp.json` server with no `com.everruns` `mcpServers` entry is
compiled, not skipped: the format says nothing about sign-in, and the server is
the one that knows. The compiler lists it in `CompiledPlugin::auth_probe`, and
install (and update) sends it an unauthenticated `initialize`. A `401` with a
`WWW-Authenticate: Bearer` challenge (RFC 9728) makes it an OAuth server that
acts as the person using it (`actsAs: user`, each person signs in); anything
else, including no answer, leaves it public (`actsAs: none`). An update keeps
an identity an admin chose before. The rule: a wrong "public" shows itself on
the first call (the server refuses), a wrong "OAuth" would ask every person to
sign in for nothing.

## Environment

What a plugin needs from the agent that runs it is declared, never guessed:
`extensions["com.everruns"].environment` in `plugin.json`, one of
`conversation` (no workspace, no shell), `workspace` (files and skills) and
`virtual-shell` (a shell), both shown as Worker, and `sandbox`, shown as
Coding. Each includes the ones before it. Agent Plugins 1.0.0 has no field for
it, and a plugin's files cannot tell a skill that reads docs from one that runs
scripts. The Plugin directory sets it on every entry after review.

`everruns_core::plugins::plugin_requirement` checks a declaration only for
contradictions: skills need at least `workspace`, skill scripts at least
`virtual-shell`. A contradiction raises the requirement and warns, so a wrong
declaration can only make a plugin harder to load. No declaration means
`sandbox` until someone says otherwise. What an agent provides comes from its
resolved capabilities (`PluginEnvironment::provided_by`: `session_sandbox`,
`bashkit_shell`, `session_file_system`). Installed plugins report
`environment` and `environment_declared`.

The shared collector enforces it on the merged capability list (harness, agent
and session together), since the file system usually comes from the harness
and the plugin from the agent: hydration stamps the requirement on the plugin's
definition and collection skips a plugin the list cannot run. Explicitly picked
plugins carry only a declared requirement, so installs from before
declarations keep working where they already run; plugins that come from "all
approved" carry the strict default.

## Installed capabilities

A plugin can turn on built-in capabilities that are neither MCP, skills nor
hooks, such as image generation: `extensions["com.everruns"].capabilities`, a
list of `{"ref": "<capability id>", "config": {...}}` (a bare string is a ref
with no config). The compiler keeps them as the definition's `installs`;
resolution (`resolve_capability_configs`) turns each on with its config unless
the agent configures the same capability itself, which wins. Decision
(harness model, 2026-12-18): this is how first-party features reach an agent as
plugins instead of as harness or picker entries.

Only built-in refs are accepted, at most eight, each once. The installing
server drops an entry it does not run, whose config its capability rejects, or
that is high-risk (a plugin can be attached by people who may not assign
high-risk capabilities), and reports each drop as an install warning. Org
declarative capabilities may carry `installs` too; they pass the same
high-risk assignment gate as `dependencies`.

## Agent plugins

An agent takes either every approved plugin or the ones it names. "All" is one
stored ref, `plugin:_all` (`everruns_contracts::ALL_APPROVED_PLUGINS_REF`),
expanded at build time to the org's active installs minus those whose MCP
server still needs an acting identity, so a plugin an admin approves later
reaches the agent without editing it. The agent's own read keeps the ref
unexpanded, so saving the agent back never freezes "all" into a fixed list.

## Personal plugins

A person adds approved plugins to their own conversations in Settings >
Personal > Plugins, and in Work Chat's Customizations page. A choice is one
`plugin_choices` row per organization, principal and install: the person's
user principal, or the Work Chat visitor's own principal when it resolves to
no user. Choices are read when a conversation starts and written into its
session capabilities, so they apply to new conversations and never change one
already running.

Each Work Chat channel decides what people may change
(`WorkChatConfig.plugins`): `allow_adding` lists approved plugins the agent
does not include, `allow_turning_off` lets a person switch off one it does.
Both default off, so a channel keeps every conversation on exactly the agent's
plugins until its owner opens it up. A turned-off plugin is a session-level
`plugin:{id}` with config `{"enabled": false}`
(`everruns_core::capabilities::is_plugin_turned_off`): hydration leaves it as is, it
overrides the agent's ref when layers merge, and the collector drops it.

A plugin is always one row. Its skills and MCP servers are never listed as
separate items in the agent, Settings or Work Chat lists; the chat's MCP list
shows only servers a person added.

Plugins are no longer behind a feature flag: the `plugins` flag is retired and
the management page moved from `/plugins` to Settings > Organization >
Plugins.

## Attached plugins on a data plane

An agent's compiled declaration carries each attached plugin under its
`plugin:` ref with the definition the install was hydrated with, and the
plugin's MCP servers as the agent's own (`agent_definitions/plugins.rs`), so
their credentials and sign-ins go the one way servers go to a data plane. A
plugin the agent cannot run, one whose install is gone and one a conversation
turned off are left out. A package refuses a bare install id, which means
nothing outside the organization.

Until 2026-12-30 the package refused every `plugin:` ref, so an agent with an
attached plugin could not start a session on a data plane. Fixtures missed it
because none compiled an agent with one.

## Loading on request

The `plugins` capability (`everruns_capabilities::capabilities::plugins`)
gives an agent `search_plugins` and `load_plugin`, so a person can say "set up
Visti" and the agent finds and loads it:

- Search lists the org's approved plugins (installed and active), whether each
  fits the agent and is already loaded, and catalog plugins nobody approved
  (`needs_approval`). The agent names those for an admin; it never installs
  one, since a model-chosen argument must not widen what the org allows.
- Load refuses a plugin the agent's environment does not satisfy, or whose MCP
  server still needs an admin's identity choice. Otherwise it writes the
  chat's own records: skills under `/.agents/skills/{skill}/` (seeded where
  absent), MCP servers as session MCP records with source `plugin`
  (`everruns_core::session_mcp_servers`). Skills list at once; MCP tools join
  from the next turn. A record never replaces a server someone else added
  under the same name.
- The call runs in the control plane (`worker_plugins_call`): over the worker
  link on v1, through the injected server on a data plane (`plugins_call`).
  Loading leaves the session's definition
  unchanged, which is what lets a v2 session load mid-conversation.

## Marketplaces

Org-scoped registry of plugin catalogs (`plugin_marketplaces`):

- `name`: unique per org, used in install references (`my-tool@my-marketplace`).
- `source`: where `marketplace.json` lives, GitHub repo, git URL, or direct
  HTTPS URL. Fetched through the egress boundary ([egress.md](../operations/egress.md)).
- Cached catalog: the validated `marketplace.json` content plus sync
  metadata (`last_synced_at`, resolved commit SHA when the source is git).

Sync is explicit (`POST .../sync`) and on a periodic schedule. The catalog
schema is the marketplace.json schema: top-level `name`/`owner`/`plugins`,
plugin entries with `name`, `source` (relative path, `github`, `url`,
`git-subdir`; `npm` deferred), and optional metadata/component overrides.
Unknown fields are preserved and ignored.

The **default marketplace** is seeded for every organization. It is named
`everruns`, uses `source_type: github`, and points at the Everruns Plugin
directory, [`everruns/plugin-directory`](https://github.com/everruns/plugin-directory):
reviewed plugins in plain Agent Plugins 1.0.0 format, each pinned to its
source, license-checked, and tested in Everruns. Its catalog is
`directory.json` in the marketplace layout; sync reads `directory.json` first,
then `.claude-plugin/marketplace.json`, then `marketplace.json`, for GitHub and
local sources. `everruns/plugins` stays where Everruns writes its own plugins
for every host; the directory copies them pinned to a commit, beside
third-party ones. Seeding happens at org creation via
`org_init::seed_default_plugin_marketplace`; existing orgs received it via the
one-time backfill in `058_backfill_default_marketplace.sql`,
`196_default_marketplace_everruns_plugins.sql` repointed rows at the old
`everruns/everruns` source, and
`20261125015425_default_marketplace_plugin_directory.sql` repointed rows still
at `everruns/plugins`.
The marketplace is deletable/disableable like any other marketplace; "default"
means seeded, not privileged. Deletion is permanent, the marketplace is
never re-seeded lazily on read.

## Lifecycle

- **Install**: resolve the plugin entry's source relative to the marketplace,
  fetch the plugin directory at a concrete commit SHA (GitHub tarball / git
  archive, no server-side clones in v1), validate against the manifest
  schema and declarative size/count limits, compile to the declarative
  definition shape, persist with provenance (`marketplace`, `source`,
  `version`, `pinned_sha`, raw manifest, install warnings).
- **Update**: explicit re-install at the marketplace's current entry;
  recompiles the definition. Version semantics follow the host convention:
  a manifest `version` pins until bumped, otherwise the commit SHA is the
  effective version. The installation public ID is preserved, so assignments
  retain the same identity. Auto-update is deferred.
- **Uninstall**: removes the capability; agents referencing its
  `plugin:{install_public_id}` surface an actionable dangling-ref error. A
  reinstall gets a new public ID and cannot silently rebind those agents.
- **Enable/disable**: installed plugins follow the standard building-block
  lifecycle and are assigned to agents/harnesses by capability ref.

## API sketch

```
GET/POST          /v1/platform/plugin_marketplaces
GET/PATCH/DELETE  /v1/platform/plugin_marketplaces/{id}
POST              /v1/platform/plugin_marketplaces/{id}/sync
GET               /v1/platform/plugin_marketplaces/{id}/plugins     # catalog
GET/POST          /v1/platform/plugins                              # installed; install
GET/PATCH/DELETE  /v1/platform/plugins/{id}
POST              /v1/platform/plugins/{id}/update
GET               /v1/platform/plugins/config                       # caller's policies
GET               /v1/platform/users/me/plugins                     # personal list
PUT               /v1/platform/users/me/plugins/{id}                # add / remove
GET               /v1/channels/{channel_id}/chat/plugins            # Work Chat list
PUT               /v1/channels/{channel_id}/chat/plugins/{plugin_id}
```

Resources follow the dual-ID pattern ([id-schema.md](../foundations/id-schema.md)).
Installed plugins appear in `GET /v1/platform/capabilities` as a distinct kind next to
built-in, MCP, skill, and declarative refs.

## UI

Marketplaces and plugins are managed through the UI on top of the same CRUD
API, full management parity with the API, not a read-only view:

- **Marketplaces**: list registered marketplaces with sync status; add by
  GitHub repo or URL (admin-gated); manual re-sync; remove/disable.
- **Catalog**: browse a synced marketplace's plugin entries (name, display
  name, description, version, author) and install from there.
- **Installed plugins**: list with provenance (marketplace, version, pinned
  SHA) and install warnings; enable/disable; uninstall; **Update** action
  shown when the synced catalog resolves to a newer version or SHA than the
  installed pin. Update is always explicit user action in v1.
- These live in Settings > Organization > Plugins: approved plugins as rows
  with an on/off switch, the plugins available to approve below, and sources
  (marketplaces) in a dialog. The default marketplace is titled "Plugin
  directory".
- The agent page has a Plugins setting: all approved or a pick, and "Load
  others when asked" (the `plugins` capability). Rows show which plugins the
  agent cannot run, judged from its harness chain plus its own capabilities.
- Installed plugins also surface in the existing capability picker as
  `plugin:{install_public_id}` entries for harnesses.

## Runtime mode

The plugins subsystem must work in the in-process runtime
([runtime.md](../foundations/runtime.md)), not only in the server/control-plane deployment:

- The **plugin compiler** (directory → dialect-specific manifest validation → declarative
  definition shape) lives in `everruns-core`, not in the server crate, so
  server, worker, and embedded runtime share one implementation.
- `InProcessRuntimeBuilder` accepts local plugins: load a plugin directory
  from disk (the equivalent of a local marketplace path source) or a
  pre-compiled definition. No PostgreSQL and no marketplace sync are
  involved; marketplace registration, catalog cache, and remote fetch are
  control-plane concerns only.
- Because workers and the runtime receive fully hydrated capability config
  (same property declarative capabilities rely on), a plugin compiled by the
  control plane executes identically in dev mode, durable worker mode, and
  embedded runtime.
- Plugin-declared MCP servers execute through the runtime MCP client
  ([runtime-mcp.md](runtime-mcp.md)). HTTP transport everywhere in v1;
  stdio-transport plugin servers are a possible embedded-runtime-only
  extension, rejected elsewhere.

## Test fixture

`crates/core/testdata/plugins/` is a local marketplace fixture used by
server and runtime tests:

- `.claude-plugin/marketplace.json`, valid marketplace manifest with
  relative-path plugin sources.
- `microsoft-docs/`, an Everruns-authored variant of the public Microsoft Docs plugin (`MicrosoftDocs/mcp`), pointing at the same
  public MCP server (`https://learn.microsoft.com/api/mcp`). It exercises
  every v1 mapping: manifest metadata, `skills/`, `commands/`, `agents/`,
  and `.mcp.json`, plus an `interface` block that v1 ignores with a warning.
- `oauth-mail/`, minimal fixture whose `.mcp.json` sets
  `"auth": "oauth"`. It exercises the OAuth-anchor install path: install
  creates a disabled anchor row, assigns a host-owned `mcp_oauth_*` provider,
  and lists it in the connections API; uninstall removes it. The URL is a
  non-routable `.test` host and is never contacted.

Tests cover: marketplace sync from a local path, install/compile of the
fixture, the compiled capability's prompt/skill/MCP contributions, and
loading the same plugin directory through `InProcessRuntimeBuilder`. The MCP
server is public and unauthenticated, so manual smoke tests can call it live;
automated tests must not depend on network.

## Security

Plugins are third-party remote content compiled into agent context, a
supply-chain and prompt-injection surface on top of the declarative
capability threat model:

- Adding a marketplace and installing plugins are admin-gated org actions.
- Installs pin a commit SHA; an upstream force-push cannot silently change
  an installed plugin. Updates are explicit and re-validated.
- The compiled definition passes the full declarative validation: size/count
  limits, text-only files, path traversal rejection, skill name validation,
  SSRF-safe scoped-MCP URL validation.
- The only code-execution component compiled is portable hooks
  (TM-PLUGIN-011): they run in the sandboxed virtual shell. Owner decision
  (2026-12-17): a plugin with hooks is a regular plugin (low risk, included
  by "All approved").
  LSP servers and monitors are dropped with warnings.
- MCP servers declared by a plugin use existing scoped-MCP auth (OAuth /
  API key) with per-org consent, analogous to Claude Code's connector
  enablement step.
- Install/update/uninstall and marketplace registration stay admin-gated;
  the member-level escape hatch is deliberate, a member can manually copy
  plugin content into a declarative capability or an agent prompt, which is
  self-limiting because there is no automated remote fetch and no upstream
  update channel.
- Threat model entries: see `TM-PLUGIN-*` in
  [threat-model.md](../security/threat-model.md) § 26.

## Phasing

1. **Shipped**: marketplaces CRUD + sync (GitHub + direct URL sources), install
   with relative-path and `github` plugin sources, compile
   skills/commands/agents/MCP, stable installation refs, capability registry and
   picker integration, marketplace/plugin management UI, core-owned compiler
   with `InProcessRuntimeBuilder` local-directory loading, dogfood by
   installing `everruns` and the `microsoft-docs` fixture.
2. **Shipped**: Agent Plugins v1 portable manifest, skills, Streamable HTTP
   MCP, version matching, narrow failure isolation, and `com.everruns` auth
   extension, alongside the legacy host dialects.
3. **Next**: `userConfig` → capability `config_schema`, `git-subdir` and git
   URL sources, update UX with version diffing, install warnings surfaced in
   UI.
4. **Later**: publishing (export a declarative capability as a plugin
   directory), org-to-org sharing, `agents/*.md` → blueprints/subagents,
   npm source.
