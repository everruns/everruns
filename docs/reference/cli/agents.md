---
title: everruns agents
description: "Agent definitions and their configuration. CLI reference for everruns agents: usage, flags and examples."
sidebar:
  label: agents
appliesTo: [platform]
---

<!-- Generated from the everruns CLI by `UPDATE_CLI_REFERENCE=1 cargo test -p everruns-cli the_cli_reference`. Edit command descriptions and examples in the code, not here. -->

Agent definitions and their configuration.

| Command | What it does |
|---|---|
| [`agents import`](#agents-import) | Import a portable agent file, folder or ZIP. |
| [`agents export`](#agents-export) | Export an agent by name without IDs or credentials. |
| [`agents validate`](#agents-validate) | Validate a package locally, or also check destination dependencies. |
| [`agents diff`](#agents-diff) | Generate a semantic diff against a local package or a remote agent. |
| [`agents create`](#agents-create) | Create a new agent (upserts if id: is present in frontmatter) |
| [`agents update`](#agents-update) | Update an existing agent from a file definition. |
| [`agents analyze`](#agents-analyze) | Run advisory checks (built-in rules plus LLM analysis) against an agent configuration. |
| [`agents check-name`](#agents-check-name) | Check whether an agent name is available. |
| [`agents copy`](#agents-copy) | Copy an agent. |
| [`agents delete`](#agents-delete) | Archive an agent (soft delete). |
| [`agents destroy`](#agents-destroy) | Permanently delete an archived agent. |
| [`agents draft`](#agents-draft) | Revise an agent draft from a conversation with the agent builder. |
| [`agents get`](#agents-get) | Get a single agent by ID or name. |
| [`agents list`](#agents-list) | List all active agents. |
| [`agents pause`](#agents-pause) | Pause an agent: its channels stop accepting messages and its triggers and schedules do not run until it is resumed. |
| [`agents cost-plan`](#agents-cost-plan) | Suggest editable typical task workloads for agent cost planning. |
| [`agents preview`](#agents-preview) | Preview the final agent shape with capabilities applied. |
| [`agents resume`](#agents-resume) | Resume a paused agent: its published channels, triggers and schedules work again. |
| [`agents upsert`](#agents-upsert) | Upsert agent — create (201) or update (200) by ID. |
| [`agents avatar generate`](#agents-avatar-generate) | Generate an agent's avatar with the organization's default image model and set it, in one step. |
| [`agents avatar presets`](#agents-avatar-presets) | List the curated agent avatars: stable id, name, family, suggested role, description and search keywords. |
| [`agents avatar set`](#agents-avatar-set) | Set an agent's avatar from a curated preset (preset_id, see list_avatar_presets) or an image (image_base64: PNG, JPEG, GIF or WebP, at least 64x64, at most 1 MB). |
| [`agents channels create`](#agents-channels-create) | Create an ingress channel for an agent. |
| [`agents channels delete`](#agents-channels-delete) | Delete an agent ingress channel. |
| [`agents channels get`](#agents-channels-get) | Get an agent ingress channel. |
| [`agents channels list`](#agents-channels-list) | List an agent's ingress channels. |
| [`agents channels publish`](#agents-channels-publish) | Publish an agent ingress channel. |
| [`agents channels trigger`](#agents-channels-trigger) | Run an agent schedule channel now. |
| [`agents channels unpublish`](#agents-channels-unpublish) | Unpublish an agent ingress channel. |
| [`agents channels update`](#agents-channels-update) | Update an agent ingress channel. |
| [`agents channels keys create`](#agents-channels-keys-create) | Create an agent key for an agent's API channel. |
| [`agents channels keys list`](#agents-channels-keys-list) | List the agent keys of an agent's API channel. |
| [`agents channels keys revoke`](#agents-channels-keys-revoke) | Revoke an agent key. |
| [`agents channels keys rotate`](#agents-channels-keys-rotate) | Replace an agent key's secret, keeping its id. |
| [`agents check-rules delete`](#agents-check-rules-delete) | Delete an agent check rule (built-in override or custom rule). |
| [`agents check-rules list`](#agents-check-rules-list) | List the org's agent check rules: built-in rules with their effective enabled/severity, plus custom rules. |
| [`agents check-rules upsert`](#agents-check-rules-upsert) | Create or update an agent check rule (built-in override or custom rule). |
| [`agents costs get`](#agents-costs-get) | What one agent cost the organization this month. |
| [`agents credentials create`](#agents-credentials-create) | Create a write-only Agent credential setup requirement: one attached MCP tool parameter, or an HTTP API the agent's shell calls with $ENV_NAME (the value is injected only into requests to the bound URL). |
| [`agents examples adopt`](#agents-examples-adopt) | Create an agent from an agent example by name (see list_agent_examples). |
| [`agents examples list`](#agents-examples-list) | List adoptable agent examples (blueprints such as pr-reviewer): name, description, harness, capabilities, and the guided setup a template needs after adoption (GitHub App, connections, trigger). |
| [`agents external-worker disable`](#agents-external-worker-disable) | Revoke external execution; queued sessions stay bound without native fallback. |
| [`agents external-worker get`](#agents-external-worker-get) | Get an Agent's external execution endpoint. |
| [`agents failures list`](#agents-failures-list) | List sessions with failed turns. |
| [`agents github connect`](#agents-github-connect) | Start connecting an agent to GitHub through its own GitHub App. |
| [`agents github disconnect`](#agents-github-disconnect) | Disconnect an agent from GitHub: uninstall its GitHub App and remove the connection, keeping the App for a later reconnect. |
| [`agents github get`](#agents-github-get) | Show an agent's own GitHub App: whether it exists, whether it is installed, on which account, and which permissions it lacks. |
| [`agents github as-helper`](#agents-github-as-helper) | Choose how an agent acts on GitHub when another agent starts it as a helper (a subagent or thread). |
| [`agents github use-everruns-app`](#agents-github-use-everruns-app) | Make an agent act on GitHub as the shared Everruns App, through one installation an org admin linked in Settings > Organization. |
| [`agents health-checks get`](#agents-health-checks-get) | Get a single agent health check run with its results. |
| [`agents health-checks list`](#agents-health-checks-list) | List recent health check runs for an agent. |
| [`agents health-checks trigger`](#agents-health-checks-trigger) | Run a behavioral health check (generated smoke tests) against an agent. |
| [`agents health-checks latest get`](#agents-health-checks-latest-get) | Get the latest health check run for an agent, with a stale-config flag. |
| [`agents helper-connections get`](#agents-helper-connections-get) | Show, for GitHub, Slack and MCP sign-ins, whether an agent acts through the starting agent's connection (`inherit`) or its own (`own`) when another agent starts it as a helper (a subagent or thread). |
| [`agents helper-connections set`](#agents-helper-connections-set) | Choose whether an agent acts through the starting agent's connection (`inherit`) or its own (`own`) for one kind of connection (`github`, `slack` or `mcp`) when another agent starts it as a helper. |
| [`agents mcp list`](#agents-mcp-list) | List an agent's MCP servers after capability, harness and agent layers are merged, with each server's sign-in state for the caller: whether it works, renews, expires or needs a person to sign in again. |
| [`agents mcp revoke`](#agents-mcp-revoke) | Revoke the caller's own sign-in for an agent's MCP server, or the agent's shared sign-in when the caller has none (needs MCP server management). |
| [`agents scripts create`](#agents-scripts-create) | Create a saved shell script an agent owns. |
| [`agents scripts delete`](#agents-scripts-delete) | Archive a saved script and free its name. |
| [`agents scripts get`](#agents-scripts-get) | Get a single saved script by id. |
| [`agents scripts list`](#agents-scripts-list) | List an agent's saved scripts with their bodies. |
| [`agents scripts update`](#agents-scripts-update) | Update a saved script's description, input schema or body. |
| [`agents source adopt`](#agents-source-adopt) | Adopt a reviewed GitHub template as a new paused agent. |
| [`agents source connect`](#agents-source-connect) | Apply a reviewed GitHub package and enable continuous sync. |
| [`agents source disconnect`](#agents-source-disconnect) | Disconnect GitHub source sync and restore local editing. |
| [`agents source get`](#agents-source-get) | Show the Agent's continuous GitHub source binding and sync status. |
| [`agents source preview`](#agents-source-preview) | Validate and compare a GitHub Agent package without changing the Agent. |
| [`agents source sync`](#agents-source-sync) | Queue an immediate check of this Agent's GitHub source. |
| [`agents source accounts list`](#agents-source-accounts-list) | Show the caller's own GitHub sign-in and the organization's linked GitHub accounts that source sync can read through, with their repositories. |
| [`agents source options get`](#agents-source-options-get) | Browse GitHub branches and Agent package paths. |
| [`agents setup get`](#agents-setup-get) | Inspect an agent adoption. |
| [`agents setup save`](#agents-setup-save) | Save or finish an agent adoption with an expected revision. |
| [`agents setup start`](#agents-setup-start) | Start a configured agent adoption. |
| [`agents triggers create`](#agents-triggers-create) | Create a schedule or webhook trigger for an agent. |
| [`agents triggers delete`](#agents-triggers-delete) | Archive an agent trigger and remove its durable schedule. |
| [`agents triggers get`](#agents-triggers-get) | Get a single agent trigger by id. |
| [`agents triggers list`](#agents-triggers-list) | List an agent's triggers. |
| [`agents triggers trigger`](#agents-triggers-trigger) | Manually fire an agent trigger once. |
| [`agents triggers update`](#agents-triggers-update) | Update an agent trigger. |
| [`agents triggers deliveries list`](#agents-triggers-deliveries-list) | List retained trigger deliveries (90 days), with source, authenticated manual requester, outcome, session and input-message links. |
| [`agents triggers runs list`](#agents-triggers-runs-list) | List executions in a trigger's current durable schedule binding, with time windows, attempts, authenticated manual requester and resulting session. |
| [`agents view get`](#agents-view-get) | Read the view definition and its revision for an Agent. |
| [`agents view replace`](#agents-view-replace) | Replace or remove an Agent view using its current revision. |

## agents import

Import a portable agent file, folder or ZIP.

```bash
everruns agents import [OPTIONS] [PATH]
```

| Flag | Description |
|---|---|
| `<PATH>` |  |
| `--content <CONTENT>` | Inline definition (also supported by Platform Chat and MCP) |
| `--target <TARGET>` | Explicit existing agent name to update. |
| `--format <FORMAT>` |  |


## agents export

Export an agent by name without IDs or credentials.

```bash
everruns agents export [OPTIONS] <AGENT>
```

| Flag | Description |
|---|---|
| `<AGENT>` | Required. |
| `--format <FORMAT>` | One of `markdown`, `toml`, `yaml`, `json`, `zip`, `folder`. |
| `--out <OUT>` |  |


## agents validate

Validate a package locally, or also check destination dependencies.

```bash
everruns agents validate [OPTIONS] <FILE>
```

| Flag | Description |
|---|---|
| `<FILE>` | Required. |
| `--remote` |  |


## agents diff

Generate a semantic diff against a local package or a remote agent.

```bash
everruns agents diff [OPTIONS] <FILE>
```

| Flag | Description |
|---|---|
| `<FILE>` | Required. |
| `--against <AGAINST>` |  |
| `--target <TARGET>` |  |


## agents create

Create a new agent (upserts if id: is present in frontmatter)

```bash
everruns agents create [OPTIONS]
```

| Flag | Description |
|---|---|
| `-f`, `--file <FILE>` | TOML/YAML/JSON/Markdown file with agent definition. |
| `--initial-files-dir <INITIAL_FILES_DIR>` | Directory of files to upload as initial_files (read-only by default) |
| `--writable` | Make initial files writable (default: read-only) |
| `--name <NAME>` | Agent name (required if no --file) |
| `--instructions <SYSTEM_PROMPT>` | System prompt (required if no --file) |
| `--description <DESCRIPTION>` | Agent description. |
| `--model <MODEL>` | Default model ID (e.g. model_xxx) |
| `--model-role <MODEL_ROLE>` | Follow an organization model instead of --model: `research` runs on the organization research model. One of `research`. |
| `--model-preset <MODEL_PRESET>` | Take job models from a model preset (`automatic`, `provider:gemini` or a custom preset id) instead of the organization defaults. |
| `-H`, `--harness <HARNESS>` | Harness preset: base, conversation, worker or coding. Omit to run on Base. |
| `-t`, `--tag <TAG>` | Tag. Repeat for each, or pass one JSON array of strings. Repeatable. |


## agents update

Update an existing agent from a file definition.

```bash
everruns agents update [OPTIONS] [AGENT_ID]
```

| Flag | Description |
|---|---|
| `<AGENT_ID>` | Agent ID (e.g. agent_xxx). If omitted, uses id from file frontmatter. |
| `-f`, `--file <FILE>` | TOML/YAML/JSON/Markdown file with agent definition. |
| `--initial-files-dir <INITIAL_FILES_DIR>` | Directory of files to upload as initial_files (read-only by default) |
| `--writable` | Make initial files writable (default: read-only) |
| `--name <NAME>` | Agent name. |
| `--instructions <SYSTEM_PROMPT>` | System prompt. |
| `--description <DESCRIPTION>` | Agent description. |
| `--model <MODEL>` | Default model ID (e.g. model_xxx) |
| `--model-role <MODEL_ROLE>` | Follow an organization model instead of --model: `research` runs on the organization research model. One of `research`. |
| `--model-preset <MODEL_PRESET>` | Take job models from a model preset (`automatic`, `provider:gemini` or a custom preset id) instead of the organization defaults. |
| `-H`, `--harness <HARNESS>` | Harness preset: base, conversation, worker or coding. |
| `-t`, `--tag <TAG>` | Tag. Repeat for each, or pass one JSON array of strings. Repeatable. |


## agents analyze

Run advisory checks (built-in rules plus LLM analysis) against an agent configuration.

```bash
everruns agents analyze [OPTIONS]
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Saved agent this draft edits, for checks that depend on its channels. |
| `--capabilities <CAPABILITIES>` |  |
| `--harness <HARNESS>` | Harness preset beneath the agent (`base`, `conversation`, `worker` or `coding`). |
| `--initial-files <INITIAL_FILES>` |  |
| `--mcp-servers <MCP_SERVERS>` |  |
| `--system-prompt <SYSTEM_PROMPT>` |  |
| `--tools <TOOLS>` |  |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Check a draft configuration for problems before creating the agent
everruns agents analyze --system-prompt 'Triage incoming issues' --tools '["bash"]'
```

## agents check-name

Check whether an agent name is available.

```bash
everruns agents check-name [OPTIONS] --name <name>
```

| Flag | Description |
|---|---|
| `--exclude-id <EXCLUDE_ID>` |  |
| `--name <NAME>` | Required. Human-readable name. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# See whether a name is free before creating an agent
everruns agents check-name --name triage
```

## agents copy

Copy an agent. Generates a unique name.

```bash
everruns agents copy [OPTIONS] [ID]
```

| Flag | Description |
|---|---|
| `--id <ID>` | Prefixed public identifier. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Duplicate an agent to try a change without touching the original
everruns agents copy agent_01h9 --reason 'Trial a stricter prompt'
```

## agents delete

Archive an agent (soft delete). Can be restored.

```bash
everruns agents delete [OPTIONS] [ID]
```

| Flag | Description |
|---|---|
| `--id <ID>` | Prefixed public identifier. |

Example:

```bash
# Archive an agent, keeping it restorable
everruns agents delete agent_01h9 --reason 'Replaced by triage-v2'
```

## agents destroy

Permanently delete an archived agent.

```bash
everruns agents destroy [OPTIONS] [ID]
```

| Flag | Description |
|---|---|
| `--id <ID>` | Prefixed public identifier. |

Example:

```bash
# Permanently remove an already-archived agent
everruns agents destroy agent_01h9 --reason 'Retired after the archive window'
```

## agents draft

Revise an agent draft from a conversation with the agent builder. Returns the draft only; nothing is created.

```bash
everruns agents draft [OPTIONS] --messages <messages>
```

| Flag | Description |
|---|---|
| `--draft <DRAFT>` |  |
| `--messages <MESSAGES>` | Required. Conversation so far, oldest first. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Ask the builder for a first draft
everruns agents draft --messages '[{"role":"user","content":"Triage new GitHub issues every morning"}]'
```

## agents get

Get a single agent by ID or name.

```bash
everruns agents get [OPTIONS] [ID]
```

| Flag | Description |
|---|---|
| `--id <ID>` | Prefixed public identifier. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Show one agent's full configuration
everruns agents get agent_01h9
```

## agents list

List all active agents. Use search for name search, include_archived=true to include archived. Supports pagination (limit/offset).

```bash
everruns agents list [OPTIONS]
```

| Flag | Description |
|---|---|
| `--include-archived` |  |
| `--limit <LIMIT>` | Maximum number of items returned in this page. |
| `--offset <OFFSET>` | Zero-based offset into the result set. |
| `--search <SEARCH>` |  |

Output: one page as {data, total, offset, limit}. Read the items with jq '.data[]'; page with --offset and --limit.

Example:

```bash
# Find agents by name when you do not know the id
everruns agents list --search triage --limit 20
```

## agents pause

Pause an agent: its channels stop accepting messages and its triggers and schedules do not run until it is resumed.

```bash
everruns agents pause [OPTIONS] [AGENT]
```

| Flag | Description |
|---|---|
| `--agent <AGENT_ID>` | Agent's prefixed public identifier. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Stop everything that starts an agent without deleting it
everruns agents pause agent_01h9 --reason 'Pause while the prompt is fixed'
```

## agents cost-plan

Suggest editable typical task workloads for agent cost planning. Does not execute or save the agent.

```bash
everruns agents cost-plan [OPTIONS] --agent <agent>
```

| Flag | Description |
|---|---|
| `--agent <AGENT>` | Required. Request to preview the final agent shape with capabilities applied. |
| `--guidance <GUIDANCE>` | Optional description of the workload to plan. |
| `--locale <LOCALE>` |  |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Suggest task workloads for a draft without running or saving it
everruns agents cost-plan --agent '{"system_prompt":"Draft short customer replies"}'
```

## agents preview

Preview the final agent shape with capabilities applied.

```bash
everruns agents preview [OPTIONS]
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Saved agent this draft edits. |
| `--capabilities <CAPABILITIES>` |  |
| `--harness <HARNESS>` | Harness preset to layer beneath this draft (`base`, `conversation`, `worker` or `coding`). |
| `--initial-files <INITIAL_FILES>` |  |
| `--mcp-servers <MCP_SERVERS>` |  |
| `--system-prompt <SYSTEM_PROMPT>` |  |
| `--tools <TOOLS>` |  |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# See the prompt a draft configuration would produce, without creating it
everruns agents preview --system-prompt 'Triage incoming issues'
```

## agents resume

Resume a paused agent: its published channels, triggers and schedules work again.

```bash
everruns agents resume [OPTIONS] [AGENT]
```

| Flag | Description |
|---|---|
| `--agent <AGENT_ID>` | Agent's prefixed public identifier. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Let a paused agent start work again
everruns agents resume agent_01h9 --reason 'Prompt fix verified'
```

## agents upsert

Upsert agent — create (201) or update (200) by ID.

```bash
everruns agents upsert [OPTIONS] --name <name> --system-prompt <system_prompt> [ID]
```

| Flag | Description |
|---|---|
| `--id <ID>` | Client-supplied agent ID (format: agent_{32-hex}). If not provided, one is auto-generated. |
| `--capabilities <CAPABILITIES>` | Capabilities to enable for this agent with per-agent configuration. Each capability has a `re... |
| `--communication <COMMUNICATION>` | How an agent talks to the people in its conversations. One of `direct`, `explicit`. |
| `--completion-check <COMPLETION_CHECK>` | When a turn that is about to finish gets a completion check, and an automatic continuation wh... One of `off`, `unattended`, `always`. |
| `--default-model-id <DEFAULT_MODEL_ID>` | The ID of the default LLM model to use for this agent. If not specified, the system default m... |
| `--description <DESCRIPTION>` | A human-readable description of what the agent does. |
| `--display-name <DISPLAY_NAME>` | Human-readable display name shown in UI. Falls back to `name` when absent. |
| `-H`, `--harness <HARNESS>` | Harness preset the agent runs on: `base`, `conversation`, `worker` or `coding`. |
| `--identity-id <IDENTITY_ID>` | The agent's own identity (service account). |
| `--initial-files <INITIAL_FILES>` | Starter files copied into each new session for this agent. |
| `--intro-markdown <INTRO_MARKDOWN>` | Markdown intro shown as an intro box on a fresh Platform Chat thread. Images are allowed. |
| `--localizations <LOCALIZATIONS>` | Locale-keyed display overlays. |
| `--max-iterations <MAX_ITERATIONS>` | Maximum number of LLM iterations per turn for this agent. |
| `--max-output-tokens <MAX_OUTPUT_TOKENS>` | Ceiling on output tokens per model response (sent as `max_tokens`). Omit to use the provider ... |
| `--mcpServers <MCPSERVERS>` |  |
| `--model-preset <MODEL_PRESET>` | Model preset the agent takes its job models from (`automatic`, `provider:gemini` or a custom ... |
| `--model-role <MODEL_ROLE>` |  |
| `--name <NAME>` | Required. Name, unique per org. |
| `--network-access <NETWORK_ACCESS>` |  |
| `--owner-agent-id <OWNER_AGENT_ID>` | Agent this one is created as part of ("Created here" on that agent's Agents tab). |
| `--parallel-tool-calls` | Request-level parallel tool calling preference (EVE-598). |
| `--sandbox-policy <SANDBOX_POLICY>` |  |
| `--short-description <SHORT_DESCRIPTION>` | One-line description in simplified Markdown, shown below the chat title once the intro is hid... |
| `--starters <STARTERS>` | Conversation starters for a fresh Platform Chat thread. |
| `--system-prompt <SYSTEM_PROMPT>` | Required. The system prompt that defines the agent's behavior and capabilities. This is sent as the fir... |
| `--tags <TAGS>` | Tags for organizing and filtering agents. Comma-separated or a JSON array of strings. Repeatable. |
| `--tools <TOOLS>` | Client-side tools for this agent. These tools are sent to the LLM but executed by the client,... |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Create or replace an agent at a known id, for a scripted deploy
everruns agents upsert agent_01h9 --name triage --system-prompt 'Triage incoming issues' --reason 'Deploy release 42'
```

## agents avatar generate

Generate an agent's avatar with the organization's default image model and set it, in one step. Describe it in prompt, or omit prompt to draw one from the agent's name and description. Replaces the previous avatar and updates the icon of the agent's one-click Slack apps. Calls the image provider (billed like any image generation) and can take up to a minute.

```bash
everruns agents avatar generate [OPTIONS] [AGENT]
```

| Flag | Description |
|---|---|
| `--agent <AGENT_ID>` | Agent's prefixed public identifier. |
| `--prompt <PROMPT>` | What the avatar shows, at most 2000 characters. |
| `--quality <QUALITY>` | Image quality when the model offers levels (`low`, `medium`, `high`, ...). |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Draw an avatar from a description
everruns agents avatar generate agent_01h9 --prompt 'A calm owl librarian, flat vector, navy and gold' --reason 'Give the research agent a face'

# Let the agent's name and description pick the picture
everruns agents avatar generate agent_01h9 --reason 'Brand the triage agent'
```

## agents avatar presets

List the curated agent avatars: stable id, name, family, suggested role, description and search keywords. Pass an id to set_agent_avatar as preset_id. Preview one at /v1/avatar-presets/{id}/square-256.png.

```bash
everruns agents avatar presets [OPTIONS]
```

Output: a JSON array. Read the items with jq '.[]'.

Example:

```bash
# Find a curated avatar to give an agent
everruns agents avatar presets
```

## agents avatar set

Set an agent's avatar from a curated preset (preset_id, see list_avatar_presets) or an image (image_base64: PNG, JPEG, GIF or WebP, at least 64x64, at most 1 MB). Replaces the previous avatar and updates the icon of the agent's one-click Slack apps.

```bash
everruns agents avatar set [OPTIONS] [AGENT]
```

| Flag | Description |
|---|---|
| `--agent <AGENT_ID>` | Agent's prefixed public identifier. |
| `--content-type <CONTENT_TYPE>` | MIME type of `image_base64`. |
| `--image-base64 <IMAGE_BASE64>` | Image bytes as base64 (a `data:image/...;base64,` URI also works): PNG, JPEG, GIF or WebP, at... |
| `--preset <PRESET_ID>` | Curated preset ID from `list_avatar_presets`. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Give an agent a curated avatar
everruns agents avatar set agent_01h9 --preset familiars-patch --reason 'Brand the triage agent'

# Use your own image, base64-encoded into a file first (base64 logo.png > logo.b64)
everruns agents avatar set agent_01h9 --image-base64 @logo.b64 --reason 'Use the team logo'
```

## agents channels create

Create an ingress channel for an agent.

```bash
everruns agents channels create [OPTIONS] --agent-id <agent_id> --channel-type <channel_type>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Agent's prefixed public identifier, or its name. |
| `--channel-config <CHANNEL_CONFIG>` | Transport-specific channel configuration. |
| `--channel-type <CHANNEL_TYPE>` | Required. Supported channel types for app distribution. One of `email`, `discord`, `slack`, `ag_ui`, `schedule`, `webhook`, `a2a`, `fcp`, `voice`, `api`, `poppy`, `work_chat`. |
| `--enabled` | Whether the channel can accept ingress traffic. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Add a weekday-morning schedule that starts the agent on its own
everruns agents channels create --agent-id agent_01h9 --channel-type schedule --channel-config '{"cron_expression":"0 9 * * 1-5","message":"Summarize overnight alerts"}' --reason 'Daily alert digest'
```

## agents channels delete

Delete an agent ingress channel.

```bash
everruns agents channels delete [OPTIONS] --agent-id <agent_id> --channel-id <channel_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Agent's prefixed public identifier, or its name. |
| `--channel-id <CHANNEL_ID>` | Required. Channel's prefixed public identifier. |

Example:

```bash
# Remove a channel the agent should no longer be reachable through
everruns agents channels delete --agent-id agent_01h9 --channel-id appchan_01h9 --reason 'Schedule replaced by a webhook'
```

## agents channels get

Get an agent ingress channel.

```bash
everruns agents channels get [OPTIONS] --agent-id <agent_id> --channel-id <channel_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Agent's prefixed public identifier, or its name. |
| `--channel-id <CHANNEL_ID>` | Required. Channel's prefixed public identifier. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Inspect one channel's configuration and whether it is live
everruns agents channels get --agent-id agent_01h9 --channel-id appchan_01h9
```

## agents channels list

List an agent's ingress channels.

```bash
everruns agents channels list [OPTIONS] [AGENT_ID]
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Agent's prefixed public identifier, or its name. |

Output: a JSON array. Read the items with jq '.[]'.

Example:

```bash
# See every way an agent can be reached before adding another
everruns agents channels list agent_01h9
```

## agents channels publish

Publish an agent ingress channel.

```bash
everruns agents channels publish [OPTIONS] --agent-id <agent_id> --channel-id <channel_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Agent's prefixed public identifier, or its name. |
| `--channel-id <CHANNEL_ID>` | Required. Channel's prefixed public identifier. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Make a reviewed channel live so it accepts traffic
everruns agents channels publish --agent-id agent_01h9 --channel-id appchan_01h9 --reason 'Config reviewed'
```

## agents channels trigger

Run an agent schedule channel now.

```bash
everruns agents channels trigger [OPTIONS] --agent-id <agent_id> --channel-id <channel_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Agent's prefixed public identifier, or its name. |
| `--channel-id <CHANNEL_ID>` | Required. Prefixed public identifier of a schedule channel. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Run a schedule channel now instead of waiting for its next fire time
everruns agents channels trigger --agent-id agent_01h9 --channel-id appchan_01h9 --reason 'Check the digest before the first scheduled run'
```

## agents channels unpublish

Unpublish an agent ingress channel.

```bash
everruns agents channels unpublish [OPTIONS] --agent-id <agent_id> --channel-id <channel_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Agent's prefixed public identifier, or its name. |
| `--channel-id <CHANNEL_ID>` | Required. Channel's prefixed public identifier. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Take a channel offline without deleting its configuration
everruns agents channels unpublish --agent-id agent_01h9 --channel-id appchan_01h9 --reason 'Pause while the integration is reworked'
```

## agents channels update

Update an agent ingress channel.

```bash
everruns agents channels update [OPTIONS] --agent-id <agent_id> --channel-id <channel_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Agent's prefixed public identifier, or its name. |
| `--channel-config <CHANNEL_CONFIG>` | Replacement transport-specific channel configuration. |
| `--channel-id <CHANNEL_ID>` | Required. Channel's prefixed public identifier. |
| `--enabled` | Whether the channel can accept ingress traffic. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Pause a channel without deleting it
everruns agents channels update --agent-id agent_01h9 --channel-id appchan_01h9 --enabled false --reason 'Pause during the migration'
```

## agents channels keys create

Create an agent key for an agent's API channel. The secret is returned once.

```bash
everruns agents channels keys create [OPTIONS] --agent-id <agent_id> --channel-id <channel_id> --name <name>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. |
| `--channel-id <CHANNEL_ID>` | Required. |
| `--expires-at <EXPIRES_AT>` | When the key stops working. |
| `--name <NAME>` | Required. Display name, e.g. |
| `--permissions <PERMISSIONS>` | What the key may do. Comma-separated or a JSON array of strings. Repeatable. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Give a backend service its own key to call the agent
everruns agents channels keys create --agent-id agent_01h9 --channel-id appchan_01h9 --name "Support backend" --reason "New support integration"
```

## agents channels keys list

List the agent keys of an agent's API channel. Secrets are never returned.

```bash
everruns agents channels keys list [OPTIONS] --agent-id <agent_id> --channel-id <channel_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. |
| `--channel-id <CHANNEL_ID>` | Required. |

Output: a JSON array. Read the items with jq '.[]'.

Example:

```bash
# See which applications hold a key before rotating or revoking one
everruns agents channels keys list --agent-id agent_01h9 --channel-id appchan_01h9
```

## agents channels keys revoke

Revoke an agent key. It never works again, including a secret still in its rotation overlap.

```bash
everruns agents channels keys revoke [OPTIONS] --agent-id <agent_id> --channel-id <channel_id> --key-id <key_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. |
| `--channel-id <CHANNEL_ID>` | Required. |
| `--key-id <KEY_ID>` | Required. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Cut off a key that leaked, immediately
everruns agents channels keys revoke --agent-id agent_01h9 --channel-id appchan_01h9 --key-id agentkey_01h9 --reason "Key exposed in a log"
```

## agents channels keys rotate

Replace an agent key's secret, keeping its id. The new secret is returned once; the old one works for the overlap.

```bash
everruns agents channels keys rotate [OPTIONS] --agent-id <agent_id> --channel-id <channel_id> --key-id <key_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. |
| `--channel-id <CHANNEL_ID>` | Required. |
| `--key-id <KEY_ID>` | Required. |
| `--overlap-hours <OVERLAP_HOURS>` | Hours the replaced secret keeps working (0 to 168, default 24). |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Replace a key secret on schedule, keeping the old one valid for a day
everruns agents channels keys rotate --agent-id agent_01h9 --channel-id appchan_01h9 --key-id agentkey_01h9 --overlap-hours 24 --reason "Quarterly rotation"
```

## agents check-rules delete

Delete an agent check rule (built-in override or custom rule).

```bash
everruns agents check-rules delete [OPTIONS] --rule-id <rule_id>
```

| Flag | Description |
|---|---|
| `--rule-id <RULE_ID>` | Required. Rule id to delete: a built-in rule id (clears its override) or `custom.<slug>`. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Drop a custom check rule that no longer applies
everruns agents check-rules delete --rule-id custom.no-pii --reason 'Covered by the org policy'
```

## agents check-rules list

List the org's agent check rules: built-in rules with their effective enabled/severity, plus custom rules.

```bash
everruns agents check-rules list [OPTIONS]
```

Example:

```bash
# See which built-in and custom rules apply before changing one
everruns agents check-rules list
```

## agents check-rules upsert

Create or update an agent check rule (built-in override or custom rule).

```bash
everruns agents check-rules upsert [OPTIONS] --enabled [<enabled>] --kind <kind> --rule-id <rule_id>
```

| Flag | Description |
|---|---|
| `--category <CATEGORY>` | Finding category for custom rules: `structure`, `completeness`, `effectiveness`, `safety`, or... |
| `--enabled` | Required. Whether the rule runs. |
| `--kind <KIND>` | Required. `builtin_override`, `declarative`, or `nl_rubric`. |
| `--match-mode <MATCH_MODE>` | `forbidden` (default) flags the prompt when the pattern is present; `required` flags it when ... |
| `--message <MESSAGE>` | Finding message a `declarative` rule reports when it triggers. |
| `--pattern <PATTERN>` | Regex a `declarative` rule tests against the resolved prompt. |
| `--rubric <RUBRIC>` | Natural-language criterion an `nl_rubric` rule asks the model to judge. |
| `--rule-id <RULE_ID>` | Required. Built-in rule id (for `builtin_override`) or `custom.<slug>` (custom). |
| `--severity <SEVERITY>` | Optional everywhere. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Add an LLM-judged rule that flags prompts handling personal data
everruns agents check-rules upsert --rule-id custom.no-pii --kind nl_rubric --enabled true --category safety --severity warning --rubric 'Flag prompts that tell the agent to store customer personal data' --reason 'Privacy review requirement'
```

## agents costs get

What one agent cost the organization this month.

```bash
everruns agents costs get [OPTIONS] [AGENT_ID]
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Agent's prefixed public identifier. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# See what an agent cost this month
everruns agents costs get agent_01h9
```

## agents credentials create

Create a write-only Agent credential setup requirement: one attached MCP tool parameter, or an HTTP API the agent's shell calls with $ENV_NAME (the value is injected only into requests to the bound URL). This command never accepts a secret value; the user completes setup in the Agent Credentials UI.

```bash
everruns agents credentials create [OPTIONS] --label <label>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Agent ID, populated from the request path by the HTTP API. |
| `--auth <AUTH>` | `bearer` (default) sends `Authorization: Bearer <value>`; `header` sends the value in `header... |
| `--description <DESCRIPTION>` | Optional explanation of how the credential will be used. |
| `--env-name <ENV_NAME>` | Env var name the agent's shell uses as a placeholder (HTTP API). |
| `--header-name <HEADER_NAME>` | Header that carries the value when `auth` is `header` (HTTP API). |
| `--label <LABEL>` | Required. Human-readable label shown in the secure setup UI. |
| `--mcp-server-name <MCP_SERVER_NAME>` | Name of an MCP server attached to the agent (MCP tool parameter). |
| `--parameter-name <PARAMETER_NAME>` | Top-level tool argument to inject outside model context (MCP tool parameter). |
| `--tool-name <TOOL_NAME>` | MCP tool whose outbound call requires the credential (MCP tool parameter). |
| `--url <URL>` | HTTPS URL prefix the value may be sent to (HTTP API). |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Declare that an MCP tool needs a secret the model must never see
everruns agents credentials create --agent-id agent_01h9 --mcp-server-name visti --tool-name visti_send --parameter-name channel_key --label 'Visti channel key' --reason 'Notify the on-call channel'

# Declare an API key the agent's shell sends to one host without seeing it
everruns agents credentials create --agent-id agent_01h9 --env-name JEV_API_KEY --url https://api.typesafe.ai --label 'Jev API key' --reason 'Ask Jev for triage decisions'
```

## agents examples adopt

Create an agent from an agent example by name (see list_agent_examples). The agent is named after the example, with a short suffix when that name is taken, and tagged example:<name>. A template's guided setup (GitHub App, connections, trigger) is not run: do those steps next.

```bash
everruns agents examples adopt [OPTIONS] [NAME]
```

| Flag | Description |
|---|---|
| `--name <NAME>` | Example name from list_agent_examples, such as `pr-reviewer`. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Start a pull request reviewer from its template
everruns agents examples adopt pr-reviewer --reason 'Set up PR reviews for the repo'
```

## agents examples list

List adoptable agent examples (blueprints such as pr-reviewer): name, description, harness, capabilities, and the guided setup a template needs after adoption (GitHub App, connections, trigger). Adopt one by name with adopt_agent_example.

```bash
everruns agents examples list [OPTIONS]
```

Output: a JSON array. Read the items with jq '.[]'.

Example:

```bash
# Find a ready-made agent to start from instead of writing one by hand
everruns agents examples list
```

## agents external-worker disable

Revoke external execution; queued sessions stay bound without native fallback.

```bash
everruns agents external-worker disable [OPTIONS] --agent-id <agent_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Agent public ID or name; the HTTP route supplies this value. |

Example:

```bash
# Revoke external execution while retaining queued work
everruns agents external-worker disable --agent-id agent_01h9 --reason 'Pause external execution'
```

## agents external-worker get

Get an Agent's external execution endpoint.

```bash
everruns agents external-worker get [OPTIONS] --agent-id <agent_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Agent public ID or name; the HTTP route supplies this value. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Inspect an Agent's external runtime without credentials
everruns agents external-worker get --agent-id agent_01h9
```

## agents failures list

List sessions with failed turns. Filters by failure time and includes older, recovered, and archived sessions, matching agent activity. Returns the latest matching failure per session.

```bash
everruns agents failures list [OPTIONS] [AGENT]
```

| Flag | Description |
|---|---|
| `--agent <AGENT_ID>` |  |
| `--after <AFTER>` | Exclusive lower bound on failure time; defaults to 24 hours before `before`. |
| `--before <BEFORE>` | Inclusive upper bound, normally the Agents activity response's generated_at. |
| `--limit <LIMIT>` |  |
| `--offset <OFFSET>` |  |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Find an agent's failed turns, including sessions that later recovered
everruns agents failures list agent_01h9 --limit 20
```

## agents github connect

Start connecting an agent to GitHub through its own GitHub App. Returns `install` with a URL to open in a browser when the App exists, or `create_app` when GitHub must first create it, which needs the web UI (Agent > Integrations > Connect GitHub).

```bash
everruns agents github connect [OPTIONS] --agent-id <agent_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Agent's prefixed public identifier. |
| `--owner-org <OWNER_ORG>` | GitHub organization that should own a new App. |
| `--return-to <RETURN_TO>` | UI path to return to when the flow ends. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Get the link that installs an agent's GitHub App on more repositories
everruns agents github connect --agent-id agent_01h9 --reason 'Let the reviewer reach the API repo'
```

## agents github disconnect

Disconnect an agent from GitHub: uninstall its GitHub App and remove the connection, keeping the App for a later reconnect. When the App was never installed, forget it instead, so the next connect creates a new one (for example in a GitHub organization).

```bash
everruns agents github disconnect [OPTIONS] --agent-id <agent_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Agent's prefixed public identifier. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Uninstall an agent's GitHub App and remove its connection
everruns agents github disconnect --agent-id agent_01h9 --reason 'Reviewer retired'

# Start over after creating the App on the wrong account, before installing it
everruns agents github disconnect --agent-id agent_01h9 --reason 'Recreate the App in the acme organization'
```

## agents github get

Show an agent's own GitHub App: whether it exists, whether it is installed, on which account, and which permissions it lacks.

```bash
everruns agents github get [OPTIONS] --agent-id <agent_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Agent's prefixed public identifier. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Check whether an agent's GitHub App is installed and on which account
everruns agents github get --agent-id agent_01h9
```

## agents github as-helper

Choose how an agent acts on GitHub when another agent starts it as a helper (a subagent or thread). `inherit`, the default, acts through the starting agent's own GitHub App, narrowed to what this agent may do; `own` always uses this agent's own GitHub connection.

```bash
everruns agents github as-helper [OPTIONS] --agent-id <agent_id> --as-helper <as_helper>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Agent's prefixed public identifier. |
| `--as-helper <AS_HELPER>` | Required. `inherit`: act through the starting agent's own GitHub App (the default). |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Keep a reviewer's own GitHub App when another agent starts it
everruns agents github as-helper --agent-id agent_01h9 --as-helper own --reason 'Reviews should show as the reviewer bot'

# Let a helper act through the GitHub App of the agent that starts it
everruns agents github as-helper --agent-id agent_01h9 --as-helper inherit --reason 'Developer works for Housekeeping'
```

## agents github use-everruns-app

Make an agent act on GitHub as the shared Everruns App, through one installation an org admin linked in Settings > Organization. Only for an agent without a GitHub App of its own; disconnect that first.

```bash
everruns agents github use-everruns-app [OPTIONS] --agent-id <agent_id> --connection-id <connection_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Agent's prefixed public identifier. |
| `--connection-id <CONNECTION_ID>` | Required. Connection id of one of the org's linked installations, from the agent's GitHub status (`ever... |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Let an agent act as the Everruns app through the org's acme installation
everruns agents github use-everruns-app --agent-id agent_01h9 --connection-id 0190f5a2-7c1e-7a3b-9d2e-4f5a6b7c8d9e --reason 'Use the shared app for the reviewer'
```

## agents health-checks get

Get a single agent health check run with its results.

```bash
everruns agents health-checks get [OPTIONS] --agent-id <agent_id> --run-id <run_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Agent's prefixed public identifier, or its name. |
| `--run-id <RUN_ID>` | Required. Health check run's prefixed public identifier. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Read the results of one health check run
everruns agents health-checks get --agent-id agent_01h9 --run-id healthcheck_01h9
```

## agents health-checks list

List recent health check runs for an agent.

```bash
everruns agents health-checks list [OPTIONS] --agent-id <agent_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Agent's prefixed public identifier, or its name. |

Output: a JSON array. Read the items with jq '.[]'.

Example:

```bash
# Review recent health check runs and their outcomes
everruns agents health-checks list --agent-id agent_01h9
```

## agents health-checks trigger

Run a behavioral health check (generated smoke tests) against an agent.

```bash
everruns agents health-checks trigger [OPTIONS] --agent-id <agent_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Agent's prefixed public identifier, or its name. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Smoke-test an agent's behavior after changing its prompt
everruns agents health-checks trigger --agent-id agent_01h9 --reason 'Verify the prompt rewrite'
```

## agents health-checks latest get

Get the latest health check run for an agent, with a stale-config flag.

```bash
everruns agents health-checks latest get [OPTIONS] --agent-id <agent_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Agent's prefixed public identifier, or its name. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# See the newest run and whether the agent changed since it
everruns agents health-checks latest get --agent-id agent_01h9
```

## agents helper-connections get

Show, for GitHub, Slack and MCP sign-ins, whether an agent acts through the starting agent's connection (`inherit`) or its own (`own`) when another agent starts it as a helper (a subagent or thread). GitHub and MCP default to `inherit`, Slack to `own`.

```bash
everruns agents helper-connections get [OPTIONS] --agent-id <agent_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Agent's prefixed public identifier. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# See which connections a helper borrows from the agent that starts it
everruns agents helper-connections get --agent-id agent_01h9
```

## agents helper-connections set

Choose whether an agent acts through the starting agent's connection (`inherit`) or its own (`own`) for one kind of connection (`github`, `slack` or `mcp`) when another agent starts it as a helper. A helper that inherits Slack posts its messages into the starting agent's current Slack thread, as that agent's bot; one that inherits MCP uses the MCP servers the starting agent signed in to as itself. Lent connections are narrowed to what this agent may do.

```bash
everruns agents helper-connections set [OPTIONS] --agent-id <agent_id> --kind <kind> --mode <mode>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Agent's prefixed public identifier. |
| `--kind <KIND>` | Required. `github`, `slack` or `mcp`. |
| `--mode <MODE>` | Required. `inherit`: act through the starting agent's connection. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Let a helper post in the Slack thread of the agent that starts it
everruns agents helper-connections set --agent-id agent_01h9 --kind slack --mode inherit --reason 'Developer reports progress in Housekeeping threads'

# Keep a reviewer's own GitHub App when another agent starts it
everruns agents helper-connections set --agent-id agent_01h9 --kind github --mode own --reason 'Reviews should show as the reviewer bot'
```

## agents mcp list

List an agent's MCP servers after capability, harness and agent layers are merged, with each server's sign-in state for the caller: whether it works, renews, expires or needs a person to sign in again.

```bash
everruns agents mcp list [OPTIONS] [ID]
```

| Flag | Description |
|---|---|
| `--id <ID>` | Agent ID (prefixed) or name. |

Output: a JSON array. Read the items with jq '.[]'.

Example:

```bash
# Check whether an agent's MCP sign-ins still work
everruns agents mcp list agent_01h9
```

## agents mcp revoke

Revoke the caller's own sign-in for an agent's MCP server, or the agent's shared sign-in when the caller has none (needs MCP server management). The attachment stays; sign in again on the agent's MCP sheet.

```bash
everruns agents mcp revoke [OPTIONS] [ID] [NAME]
```

| Flag | Description |
|---|---|
| `--id <ID>` | Agent ID (prefixed) or name. |
| `--name <NAME>` | Effective MCP attachment name. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Remove the agent's stend sign-in before signing in again
everruns agents mcp revoke agent_01h9 stend --reason 'Sign-in stopped renewing'
```

## agents scripts create

Create a saved shell script an agent owns.

```bash
everruns agents scripts create [OPTIONS] --agent-id <agent_id> --body <body> --description <description> --name <name>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Owning agent's prefixed public identifier. |
| `--body <BODY>` | Required. Shell script source, 1 to 65536 bytes. |
| `--description <DESCRIPTION>` | Required. One-line description, 1 to 300 characters. |
| `--input-schema <INPUT_SCHEMA>` | JSON Schema of the input; must be an object schema (`"type": "object"`). |
| `--name <NAME>` | Required. Script name: lowercase letters, digits, `_` and `-`, starting with a letter, at most 64 chara... |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Save a reusable shell script on an agent
everruns agents scripts create --agent-id agent_01h9 --name run-tests --description 'Run the unit tests' --body 'cargo test --workspace' --reason 'Give the agent a one-step test runner'
```

## agents scripts delete

Archive a saved script and free its name.

```bash
everruns agents scripts delete [OPTIONS] --agent-id <agent_id> --script-id <script_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Owning agent's prefixed public identifier. |
| `--script-id <SCRIPT_ID>` | Required. Saved script's prefixed public identifier. |

Example:

```bash
# Archive a script the agent no longer needs and free its name
everruns agents scripts delete --agent-id agent_01h9 --script-id scr_01h9 --reason 'Replaced by run-tests'
```

## agents scripts get

Get a single saved script by id.

```bash
everruns agents scripts get [OPTIONS] --agent-id <agent_id> --script-id <script_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Owning agent's prefixed public identifier. |
| `--script-id <SCRIPT_ID>` | Required. Saved script's prefixed public identifier. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Read a script's body before editing or running it
everruns agents scripts get --agent-id agent_01h9 --script-id scr_01h9
```

## agents scripts list

List an agent's saved scripts with their bodies. include_archived=true also returns archived.

```bash
everruns agents scripts list [OPTIONS] [AGENT_ID]
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Owning agent's prefixed public identifier. |
| `--include-archived` | Also return archived scripts. |

Output: a JSON array. Read the items with jq '.[]'.

Example:

```bash
# See which scripts an agent already has before adding another
everruns agents scripts list agent_01h9
```

## agents scripts update

Update a saved script's description, input schema or body. The name is immutable.

```bash
everruns agents scripts update [OPTIONS] --agent-id <agent_id> --script-id <script_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Owning agent's prefixed public identifier. |
| `--body <BODY>` | Replacement script source. |
| `--description <DESCRIPTION>` | Replacement description. |
| `--input-schema <INPUT_SCHEMA>` | Replacement input schema (an object schema). |
| `--script-id <SCRIPT_ID>` | Required. Saved script's prefixed public identifier. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Change a script's body, keeping its name
everruns agents scripts update --agent-id agent_01h9 --script-id scr_01h9 --body 'cargo test --workspace --locked' --reason 'Pin tests to the lockfile'
```

## agents source adopt

Adopt a reviewed GitHub template as a new paused agent. Stores source provenance without enabling continuous sync. Finish its package setup next.

```bash
everruns agents source adopt [OPTIONS] --agent-digest <agent_digest> --agent-id <agent_id> --branch <branch> --commit <commit> --repository <repository>
```

| Flag | Description |
|---|---|
| `--agent-digest <AGENT_DIGEST>` | Required. Agent package digest returned by preview, protecting concurrent local edits. |
| `--agent-id <AGENT_ID>` | Required. |
| `--branch <BRANCH>` | Required. Branch whose future commits the Agent follows. |
| `--commit <COMMIT>` | Required. Exact source commit returned by preview; a changed branch requires another preview. |
| `--expected-generation <EXPECTED_GENERATION>` | Current binding generation when replacing a source; omit for an unbound Agent. |
| `--github-account <GITHUB_ACCOUNT>` |  |
| `--mode <MODE>` | Source direction. One of `pull`, `two_way`. |
| `--path <PATH>` | Repository-relative package folder or manifest; empty selects the repository root. |
| `--repository <REPOSITORY>` | Required. GitHub repository in owner/name form. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Adopt a GitHub template at the commit and digest returned by preview
everruns agents source adopt --agent-id agent_01h9 --repository acme/agents --branch main --path agents/housekeeping --commit 0123456789abcdef0123456789abcdef01234567 --agent-digest 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef --reason 'Adopt the reviewed template'
```

## agents source connect

Apply a reviewed GitHub package and enable continuous sync. Pull mode is read-only; two_way also publishes local edits using conditional commits. In two_way, a folder that does not exist yet or an empty repository first receives the Agent's current package.

```bash
everruns agents source connect [OPTIONS] --agent-digest <agent_digest> --agent-id <agent_id> --branch <branch> --commit <commit> --repository <repository>
```

| Flag | Description |
|---|---|
| `--agent-digest <AGENT_DIGEST>` | Required. Agent package digest returned by preview, protecting concurrent local edits. |
| `--agent-id <AGENT_ID>` | Required. |
| `--branch <BRANCH>` | Required. Branch whose future commits the Agent follows. |
| `--commit <COMMIT>` | Required. Exact source commit returned by preview; a changed branch requires another preview. |
| `--expected-generation <EXPECTED_GENERATION>` | Current binding generation when replacing a source; omit for an unbound Agent. |
| `--github-account <GITHUB_ACCOUNT>` |  |
| `--mode <MODE>` | Source direction. One of `pull`, `two_way`. |
| `--path <PATH>` | Repository-relative package folder or manifest; empty selects the repository root. |
| `--repository <REPOSITORY>` | Required. GitHub repository in owner/name form. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Enable continuous sync using the commit and Agent digest returned by preview
everruns agents source connect --agent-id agent_01h9 --repository acme/agents --branch main --path agents/support --commit 0123456789abcdef0123456789abcdef01234567 --agent-digest 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef --reason "Deploy the reviewed GitHub package"
```

## agents source disconnect

Disconnect GitHub source sync and restore local editing. Keeps the last applied Agent definition.

```bash
everruns agents source disconnect [OPTIONS] --agent-id <agent_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. |

Example:

```bash
# Keep the last applied definition and restore local editing
everruns agents source disconnect --agent-id agent_01h9 --reason "Resume local editing"
```

## agents source get

Show the Agent's continuous GitHub source binding and sync status.

```bash
everruns agents source get [OPTIONS] --agent-id <agent_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. |

Example:

```bash
# See the applied GitHub revision and any sync error
everruns agents source get --agent-id agent_01h9
```

## agents source preview

Validate and compare a GitHub Agent package without changing the Agent. A folder that does not exist yet or an empty repository returns initial=true: two-way sync will write the Agent there.

```bash
everruns agents source preview [OPTIONS] --agent-id <agent_id> --branch <branch> --repository <repository>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. |
| `--branch <BRANCH>` | Required. Branch whose future commits the Agent follows. |
| `--github-account <GITHUB_ACCOUNT>` |  |
| `--path <PATH>` | Repository-relative package folder or manifest; empty selects the repository root. |
| `--repository <REPOSITORY>` | Required. GitHub repository in owner/name form. |

Example:

```bash
# Review a repository package without changing the Agent
everruns agents source preview --agent-id agent_01h9 --repository acme/agents --branch main --path agents/support
```

## agents source sync

Queue an immediate check of this Agent's GitHub source.

```bash
everruns agents source sync [OPTIONS] --agent-id <agent_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Check the source now after pushing a repository change
everruns agents source sync --agent-id agent_01h9 --reason "Apply the latest repository change"
```

## agents source accounts list

Show the caller's own GitHub sign-in and the organization's linked GitHub accounts that source sync can read through, with their repositories. Never the Agent's runtime GitHub identity.

```bash
everruns agents source accounts list [OPTIONS] --agent-id <agent_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# See which GitHub accounts and repositories can back this Agent's source
everruns agents source accounts list --agent-id agent_01h9
```

## agents source options get

Browse GitHub branches and Agent package paths.

```bash
everruns agents source options get [OPTIONS] --agent-id <agent_id> --repository <repository>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. |
| `--branch <BRANCH>` | Branch to browse; omitted uses the repository's default branch. |
| `--github-account <GITHUB_ACCOUNT>` |  |
| `--path <PATH>` | Repository-relative directory to browse; empty selects the root. |
| `--repository <REPOSITORY>` | Required. GitHub repository in owner/name form. |

Example:

```bash
# Find branches and package paths before choosing a source
everruns agents source options get --agent-id agent_01h9 --repository acme/agents --branch main --path agents
```

## agents setup get

Inspect an agent adoption. Returns setup inputs, saved answers, dependency checks and revision. No credentials are returned.

```bash
everruns agents setup get [OPTIONS] --agent-id <agent_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. |

Example:

```bash
# Review the answers and missing dependencies before starting a template
everruns agents setup get --agent-id agent_01h9
```

## agents setup save

Save or finish an agent adoption with an expected revision. Finish validates the concrete package and keeps the agent paused; Start later to publish channels and enable schedules.

```bash
everruns agents setup save [OPTIONS] --agent-id <agent_id> --answers <answers> --revision <revision>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. |
| `--answers <ANSWERS>` | Required. |
| `--finish` | Validate and install configured behavior. |
| `--revision <REVISION>` | Required. |

Example:

```bash
# Save a draft answer before finishing an adopted template
everruns agents setup save --agent-id agent_01h9 --revision 1 --answers '{"name":"housekeeping"}' --reason 'Configure housekeeping'
```

## agents setup start

Start a configured agent adoption. Checks dependencies, publishes declared channels, binds Slack conversations and enables declared schedules. Requires channel-publication permission and the current setup revision.

```bash
everruns agents setup start [OPTIONS] --agent-id <agent_id> --revision <revision>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. |
| `--confirm-unchecked` | Acknowledge secure secret setup without ever reading or submitting a secret value. |
| `--revision <REVISION>` | Required. |

Example:

```bash
# Activate a finished installation at the revision shown by setup get
everruns agents setup start --agent-id agent_01h9 --revision 2 --reason 'Activate the reviewed installation'
```

## agents triggers create

Create a schedule or webhook trigger for an agent.

```bash
everruns agents triggers create [OPTIONS] --agent-id <agent_id> --message <message>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Owning agent's prefixed public identifier. |
| `--auth <AUTH>` | Shared endpoint auth is not supported by webhook triggers. |
| `--cron-expression <CRON_EXPRESSION>` | Cron expression that drives the durable schedule. |
| `--enabled` | Whether the trigger is active on creation (default `true`). |
| `--event-id-template <EVENT_ID_TEMPLATE>` | Webhook only: template for the delivery idempotency key. |
| `--filter <FILTER>` |  |
| `--github-events <GITHUB_EVENTS>` | GitHub only: subscribed events (`pull_request` or `pull_request.opened`). Comma-separated or a JSON array of strings. Repeatable. |
| `--mcp-event <MCP_EVENT>` | MCP event only: event name from the server's `events/list`. |
| `--mcp-event-arguments <MCP_EVENT_ARGUMENTS>` | MCP event only: subscription arguments object (the event's `inputSchema`). |
| `--mcp-server <MCP_SERVER>` | MCP event only: name of the agent's MCP server attachment to subscribe to. |
| `--message <MESSAGE>` | Required. Message content or `{{template}}` sent when the trigger fires. |
| `--name <NAME>` | Name within the agent's package (lowercase letters, digits and hyphens). |
| `--rate-limit-per-minute <RATE_LIMIT_PER_MINUTE>` | Optional per-ingress, per-IP webhook request limit. |
| `--repositories <REPOSITORIES>` | GitHub only: repositories (`owner/name`) to accept; empty accepts all. Comma-separated or a JSON array of strings. Repeatable. |
| `--script <SCRIPT>` |  |
| `--session-mode <SESSION_MODE>` | What identity keys a session, for every exposure and every transport. One enum replaces the ... One of `per_thread`, `per_channel`, `per_user`, `shared_session`, `session_per_invocation`, `coordinated`. |
| `--subject-template <SUBJECT_TEMPLATE>` | Webhook and MCP event: template for the event subject. |
| `--target-binding-key <TARGET_BINDING_KEY>` | Schedule and GitHub only: the conversation on `target_channel_id`, keyed the way the channel ... |
| `--target-channel-id <TARGET_CHANNEL_ID>` | Schedule and GitHub only: the agent's channel whose conversation each run speaks in, instead ... |
| `--timezone <TIMEZONE>` | IANA timezone identifier for cron evaluation (default `UTC`). |
| `--token <TOKEN>` | Shared secret for webhook triggers. |
| `--trigger-type <TRIGGER_TYPE>` | The kind of event that fires an agent trigger. One of `schedule`, `webhook`, `github`, `mcp_event`. |
| `--wake-if <WAKE_IF>` |  |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Run an agent every weekday morning on a cron schedule
everruns agents triggers create --agent-id agent_01h9 --trigger-type schedule --cron-expression '0 9 * * 1-5' --message 'Summarize overnight alerts' --reason 'Daily alert digest'
```

## agents triggers delete

Archive an agent trigger and remove its durable schedule.

```bash
everruns agents triggers delete [OPTIONS] --agent-id <agent_id> --trigger-id <trigger_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Owning agent's prefixed public identifier. |
| `--trigger-id <TRIGGER_ID>` | Required. Agent trigger's prefixed public identifier. |

Example:

```bash
# Stop a trigger from firing and archive it
everruns agents triggers delete --agent-id agent_01h9 --trigger-id trg_01h9 --reason 'Digest no longer needed'
```

## agents triggers get

Get a single agent trigger by id.

```bash
everruns agents triggers get [OPTIONS] --agent-id <agent_id> --trigger-id <trigger_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Owning agent's prefixed public identifier. |
| `--trigger-id <TRIGGER_ID>` | Required. Agent trigger's prefixed public identifier. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Check a trigger's type, schedule and enabled state
everruns agents triggers get --agent-id agent_01h9 --trigger-id trg_01h9
```

## agents triggers list

List an agent's triggers. include_archived=true also returns archived.

```bash
everruns agents triggers list [OPTIONS] [AGENT_ID]
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Owning agent's prefixed public identifier. |
| `--include-archived` | Also return archived items. |

Output: a JSON array. Read the items with jq '.[]'.

Example:

```bash
# See what triggers an agent already has before adding one
everruns agents triggers list agent_01h9
```

## agents triggers trigger

Manually fire an agent trigger once. Pass an event to run it through the trigger's filter, message and session routing as a real one would; webhook, GitHub and MCP event triggers need one.

```bash
everruns agents triggers trigger [OPTIONS] --agent-id <agent_id> --trigger-id <trigger_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Owning agent's prefixed public identifier. |
| `--event <EVENT>` |  |
| `--trigger-id <TRIGGER_ID>` | Required. Agent trigger's prefixed public identifier. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Fire a trigger once now to test it without waiting for its schedule
everruns agents triggers trigger --agent-id agent_01h9 --trigger-id trg_01h9 --reason 'Test the digest message'

# Run a GitHub trigger on an existing pull request, in that pull request's own session
everruns agents triggers trigger --agent-id agent_01h9 --trigger-id trg_01h9 --event '{"repository":"acme/api","pull_request":12}' --reason 'Review this pull request'
```

## agents triggers update

Update an agent trigger. Only provided fields change.

```bash
everruns agents triggers update [OPTIONS] --agent-id <agent_id> --trigger-id <trigger_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Owning agent's prefixed public identifier. |
| `--auth <AUTH>` | Shared endpoint auth is not supported by webhook triggers. |
| `--cron-expression <CRON_EXPRESSION>` | Replacement cron expression. |
| `--enabled` | Replacement enabled state. |
| `--event-id-template <EVENT_ID_TEMPLATE>` | Replacement idempotency-key template. |
| `--filter <FILTER>` |  |
| `--github-events <GITHUB_EVENTS>` | Replacement GitHub event subscriptions. Comma-separated or a JSON array of strings. Repeatable. |
| `--mcp-event <MCP_EVENT>` | Replacement MCP event name. |
| `--mcp-event-arguments <MCP_EVENT_ARGUMENTS>` | Replacement MCP event subscription arguments. |
| `--mcp-server <MCP_SERVER>` | Replacement MCP server attachment name. |
| `--message <MESSAGE>` | Replacement message sent when the trigger fires. |
| `--name <NAME>` | Replacement name within the agent's package. |
| `--rate-limit-per-minute <RATE_LIMIT_PER_MINUTE>` | Replacement per-ingress, per-IP webhook request limit. |
| `--repositories <REPOSITORIES>` | Replacement GitHub repository scope. Comma-separated or a JSON array of strings. Repeatable. |
| `--script <SCRIPT>` |  |
| `--session-mode <SESSION_MODE>` |  |
| `--subject-template <SUBJECT_TEMPLATE>` | Replacement subject template. |
| `--target-binding-key <TARGET_BINDING_KEY>` | Replacement target conversation; given with `target_channel_id`. |
| `--target-channel-id <TARGET_CHANNEL_ID>` | Replacement target channel. |
| `--timezone <TIMEZONE>` | Replacement IANA timezone identifier. |
| `--token <TOKEN>` | Replacement webhook token. |
| `--trigger-id <TRIGGER_ID>` | Required. Agent trigger's prefixed public identifier. |
| `--wake-if <WAKE_IF>` |  |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Pause a trigger without deleting it
everruns agents triggers update --agent-id agent_01h9 --trigger-id trg_01h9 --enabled false --reason 'Pause during the migration'

# Post a schedule's runs into a Slack channel conversation (the result shows it as .config.target)
everruns agents triggers update --agent-id agent_01h9 --trigger-id trg_01h9 --target-channel-id appchan_01h9 --target-binding-key slack:channel:C0123456789 --reason 'Report in #ops'
```

## agents triggers deliveries list

List retained trigger deliveries (90 days), with source, authenticated manual requester, outcome, session and input-message links. Supports time windows and a stable before cursor. Legacy schedule labels with ambiguous ingress are unknown. Older or previously pruned deliveries are unavailable.

```bash
everruns agents triggers deliveries list [OPTIONS] --agent-id <agent_id> --trigger-id <trigger_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Owning agent's prefixed public identifier. |
| `--before <BEFORE>` | Return records older than this delivery (exclusive). |
| `--from <FROM>` |  |
| `--limit <LIMIT>` | Maximum rows to return (1-200, default 50). |
| `--to <TO>` |  |
| `--trigger-id <TRIGGER_ID>` | Required. Agent trigger's prefixed public identifier. |

Output: a JSON array. Read the items with jq '.[]'.

Example:

```bash
# Find out why a webhook or event trigger did not start a session
everruns agents triggers deliveries list --agent-id agent_01h9 --trigger-id trg_01h9 --limit 20
```

## agents triggers runs list

List executions in a trigger's current durable schedule binding, with time windows, attempts, authenticated manual requester and resulting session. Disabling a trigger removes durable execution history; use list_agent_trigger_deliveries for retained event history. Historical attribution can be unknown.

```bash
everruns agents triggers runs list [OPTIONS] --agent-id <agent_id> --trigger-id <trigger_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. |
| `--before <BEFORE>` | Stable cursor: return executions older than this execution. |
| `--from <FROM>` | Inclusive scheduled time. |
| `--limit <LIMIT>` | Page size, 1-200; default 10. |
| `--to <TO>` | Exclusive scheduled time. |
| `--trigger-id <TRIGGER_ID>` | Required. |

Output: a JSON array. Read the items with jq '.[]'.

Example:

```bash
# See recent trigger runs and the sessions they started
everruns agents triggers runs list --agent-id agent_01h9 --trigger-id trg_01h9 --limit 20
```

## agents view get

Read the view definition and its revision for an Agent.

```bash
everruns agents view get [OPTIONS] --agent-id <agent_id>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Prefixed identifier with 'agent' prefix. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Read the view settings and revision before editing the layout
everruns agents view get --agent-id agent_01933b5a00007000800000000000001
```

## agents view replace

Replace or remove an Agent view using its current revision.

```bash
everruns agents view replace [OPTIONS] --agent-id <agent_id> --revision <revision> --view <view>
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Required. Prefixed identifier with 'agent' prefix. |
| `--revision <REVISION>` | Required. The revision returned by the most recent read of the Agent's settings. |
| `--view <VIEW>` | Required. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Create a view that shows the status from a scheduled sweep
everruns agents view replace --agent-id agent_01933b5a00007000800000000000001 --revision 0 --view '{"title":"Repository sweep","layout":{"format":"html","source":"<p>{{status}}</p>"},"data_fields":["status"]}'
```
