---
title: Daytona
description: Run agent code in Daytona cloud sandboxes with command execution, file access, git, workspace downloads, and session-scoped lifecycle controls.
appliesTo: [platform]
---

<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 275 287" width="49.8" height="52.0" fill="currentColor" aria-hidden="true" style="float: right; margin-left: 16px;"><path d="M14.5584 193.736H114.275V227.925H14.5584V193.736Z"/><path d="M148.464 74.076H262.426V108.265H148.464V74.076Z"/><path d="M88.6338 84.6127L173.246 0L197.422 24.175L112.809 108.788L88.6338 84.6127Z"/><path d="M89.157 170.084L24.175 105.102L0 129.277L64.9819 194.259L89.157 170.084Z"/><path d="M174.629 217.911L106.133 286.407L81.9577 262.232L150.454 193.736L174.629 217.911Z"/><path d="M174.106 132.44L250.66 208.994L274.835 184.819L198.281 108.265L174.106 132.44Z"/><path d="M88.6338 48.434V131.057H54.4451L54.4451 48.434H88.6338Z"/><path d="M208.294 168.094V270.66H174.106V168.094H208.294Z"/></svg>

| | |
|---|---|
| **ID** | `daytona` |
| **Category** | Sandboxes |
| **Features** | None |
| **Dependencies** | [`session_storage`](/capabilities/session-storage/) |

Run code in cloud sandboxes powered by [Daytona](https://www.daytona.io/). An agent can create several isolated Linux environments per session, each with network access, then execute commands, manage files, clone repositories, and download results. The capability is marked experimental and may change.

:::note[New fleet workflows]
This provider-specific capability remains for compatibility and advanced Daytona operations. Use
[`sandbox_fleet`](/capabilities/sandbox-fleet/) for new workflows that should use logical Everruns
Sandbox IDs and remain independent of the provider-facing tool namespace.
:::

## Set up

1. In the [Daytona Dashboard](https://app.daytona.com), open **API Keys** in your account settings, select **Create New API Key**, and copy the key.
2. In Everruns, open **Settings → Connections**, find **Daytona**, select **Connect**, and paste the key.

Once connected, agents with the Daytona capability can use the tools below.

## Daytona v2 and existing workspaces

New sandboxes use Daytona v2 with the same connected API key when Daytona has
synced it into the v2 project. v0 sandboxes remain reachable while their
provider endpoints are available; Everruns uses the physical ID to route them.

A paused or lost managed v0 sandbox with a committed recovery revision is
migrated on resume when its exact old volume has a ready v2 imported bucket.
Everruns reads the legacy session's archive from that bucket, verifies the
revision and checksum, and restores it into an independent v2 recovery volume
before replacing the physical sandbox record. It does not purge the legacy
recovery archive. An archived v0 container without a recovery volume can be
imported when its original ID and session owner match, and the provider reports
no missing settings. If there is no verified backup, the operation fails
instead of silently replacing the workspace with an empty sandbox.

Daytona's [migration guide](https://www.daytona.com/docs/migrate-from-v0)
describes which old resources can be imported. Existing VM or Windows resources
are not converted by the container-import path. The v2 Linux fixed resource
tiers reserve at least 10 GiB of disk; v2 desktop sizes are 1024×768,
1280×720, or 1920×1080 (the former default 1280×800 maps to 1280×720).

## Tools

### `daytona_create_sandbox`

Create and start a new sandbox.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `title` | string | no | Sandbox name |
| `size` | string | no | `small` (1 vCPU, 1 GiB RAM, 10 GiB disk, default), `medium` (2 vCPU, 4 GiB, 10 GiB), or `large` (4 vCPU, 8 GiB, 10 GiB) |
| `snapshot` | string | no | Daytona image name or ID (including converted v0 snapshots); overrides `size` |
| `auto_stop_minutes` | integer | no | Minutes of inactivity before auto-stop, 1 to 60 (default 5) |
| `upload_files` | array | no | `{session_path, sandbox_path}` pairs to copy from session storage |

### `daytona_exec`

Run a shell command in a sandbox and wait for it.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `sandbox_id` | string | yes | Target sandbox |
| `command` | string | yes | Shell command to execute |
| `cwd` | string | no | Working directory (default: sandbox workspace) |
| `timeout` | integer | no | Timeout in milliseconds (default 300000) |

### `daytona_read_file`

Read a file from a sandbox.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `sandbox_id` | string | yes | Target sandbox |
| `path` | string | yes | File path |
| `offset` | integer | no | Zero-based line offset to start reading from |
| `limit` | integer | no | Maximum number of lines to return |

### `daytona_write_file`

Write a file to a sandbox.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `sandbox_id` | string | yes | Target sandbox |
| `path` | string | yes | File path |
| `content` | string | yes | File content |

### `daytona_download_workspace`

Download a sandbox directory to session storage.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `sandbox_id` | string | yes | Target sandbox |
| `sandbox_path` | string | no | Root path in the sandbox (default: workspace path) |
| `session_path` | string | no | Destination in session storage (default: `/workspace`) |

### `daytona_list_snapshots`

List available Daytona v2 images and their state. Use an image name or ID as the `snapshot` parameter of `daytona_create_sandbox`. Takes no parameters.

### `daytona_list_sandboxes`

List all sandboxes for the current session. Takes no parameters.

### `daytona_manage_sandbox`

Stop or delete a sandbox.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `sandbox_id` | string | yes | Target sandbox |
| `action` | string | yes | `stop` or `delete` |

### `daytona_git_clone`

Clone a git repository into a sandbox. Uses your connected GitHub credentials for private repositories.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `sandbox_id` | string | yes | Target sandbox |
| `repo_url` | string | yes | Repository URL or `user/repo` shorthand |
| `branch` | string | no | Branch to clone (default: the default branch) |
| `path` | string | no | Clone destination (default: `/home/daytona/<owner>/<repo>`) |

### `daytona_git_credentials`

Configure git credentials in a sandbox so later `git push`, `pull`, and `fetch` commands run through `daytona_exec` authenticate.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `sandbox_id` | string | yes | Target sandbox |

### `daytona_api_call` (opt-in)

Call scoped Daytona REST endpoints directly, for operations the dedicated tools do not cover. Only available when the capability config sets `enable_api_calling` to `true`. Authentication headers are injected automatically, Read `/daytona/v2-api.md` for v2 routes; the legacy v0 OpenAPI spec is mounted at `/daytona/openapi.yaml`. Use dedicated tools for creation and migration.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `method` | string | yes | `GET`, `POST`, `PUT`, `PATCH`, or `DELETE` |
| `path` | string | yes | Management API path (`/sandboxes/...` for v2, `/sandbox/...` for legacy) or Toolbox API path (`/toolbox/{sandbox_id}/...`) |
| `body` | object or array | no | JSON request body |

## Config

```json
{
  "enable_api_calling": true
}
```

`enable_api_calling` is the only setting, and it defaults to `false`.

## Git

- `daytona_git_clone` uses your connected GitHub account, so private repositories clone without extra setup. When no person is in the run, or the person has not connected GitHub, it uses the agent's GitHub connection.
- For push, pull, or fetch, call `daytona_git_credentials` once after creating the sandbox, then run git commands with `daytona_exec`.
- Tokens written into the sandbox only reach repository contents: `daytona_git_clone`'s token covers the cloned repository alone, and `daytona_git_credentials` covers contents of every repository the connection reaches. Neither can open issues or review pull requests.
- Repository arguments accept `user/repo` shorthand instead of full URLs.

## Sandbox lifecycle

Sandboxes auto-stop after 5 minutes of inactivity by default as a safety net. Delete sandboxes when you are done: stopping only pauses a sandbox, and it stays visible in your Daytona dashboard.

All sandbox-scoped tools require a `sandbox_id`. The exceptions are `daytona_create_sandbox`, `daytona_list_sandboxes`, and `daytona_list_snapshots`.

## Security

- API keys are encrypted at rest (AES-256-GCM envelope encryption).
- Each sandbox is isolated from other sandboxes and the host.
- Git credentials are short-lived and scoped to the sandbox.
- Sandbox state is stored in encrypted session secrets.

## See also

- [Sandbox Templates](/features/sandbox-templates/#desktop): start the Session Sandbox with a desktop the agent drives with the `computer` tool.
- [Storage](/capabilities/session-storage/): API key and state persistence.
- [Daytona documentation](https://www.daytona.io/docs)
- [Integrations](/integrations/): every vendor integration.
- [Capabilities Overview](/capabilities/)
