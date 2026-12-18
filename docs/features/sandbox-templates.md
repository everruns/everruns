---
title: Sandbox Templates
description: Configure reusable sandbox recipes, bind one to an Agent, and recover Session workspace state after compute loss.
appliesTo: [platform, cloud]
---

A **Sandbox Template** is reusable, versioned configuration for filesystem and compute. A new
Session pins one immutable template revision into its **primary Sandbox**. The Sandbox is the
durable logical resource; its physical Daytona instance or other provider compute may be replaced
without changing the Session or Sandbox identity.

Sandbox Templates and Harnesses are separate. A Harness defines behavior and may fix the Sandbox
policy or let an Agent offer template bindings. A template selects Bashkit, Daytona, or another
execution target without changing the ordinary shell and file tools the model uses.

Managed Sandbox file tools use `/workspace` for Session files. A new Daytona Sandbox
mounts those files directly when the deployment has a public address
([how it works](/explanation/architecture/#session-files-in-sandboxes)); other Sandboxes
get a copy before each command. A mounted Sandbox keeps repository checkouts on its
local disk under `/repos`.
Use `list_directory` with a path such as `/repos/app` or `glob` with a pattern such as
`/repos/app/src/*.rs`. Relative paths and glob patterns start in `/workspace`.

On a mounted Sandbox, `grep` searches `/repos` by default. Set its `path` to
`/workspace` to search Session files or to `/repos/app` to search one checkout.
On other managed Sandboxes, `grep` defaults to `/workspace`.

Skills under `/workspace/.agents/skills/` and saved tool output under `/workspace/outputs/`
stay readable. A missing copy in the Sandbox falls back to the Session's files. Tools
specific to Session storage, such as `grep_files` and `delete_file`, are unavailable.

## Create a Sandbox Template

1. Open **Sandbox Templates** and select **New Sandbox Template**.
2. Give it a stable name and display name.
3. Select Bashkit, an [Isolated sandbox](/features/isolated-sandboxes/) on your own cluster (when
   the deployment runs them), or an available managed provider: Daytona, E2B, boxd, or Modal
   (when enabled).
4. For a managed provider, choose its **Provider account**: whose connection the Sandbox uses,
   and so whose provider account pays. Each choice is labelled with the provider, for example
   **Daytona · Personal**:
   - **Personal** uses the connection of the person starting the Session. A Session started by a
     trigger or a channel has no user, so it uses the organization's provider account instead,
     when the organization has exactly one for that provider. With none or several, the Session
     fails to start and names the problem; pick **Organization account** to choose one.
   - **This Agent** uses the Agent Virtual User's connection for every Session.
   - **Organization account** uses one shared account managed by an organization admin under
     **Sandboxes → Provider accounts**. When the organization has none for the provider, the
     picker links there to add one.
5. Configure durability, lifecycle, and bootstrap options, then save.

Editing a Sandbox Template creates a new immutable revision. Existing Sessions keep the revision
they already reference. Managed templates such as Bashkit Virtual Workspace are
provisioned by Everruns and cannot be edited or archived.

## Build a reusable snapshot

<iframe src="https://www.youtube-nocookie.com/embed/QyjGHq6LTuw?rel=0" title="Build reusable sandbox snapshots in Everruns" loading="lazy" style="width:100%;aspect-ratio:16/9;border:0" allow="accelerometer; autoplay; clipboard-write; encrypted-media; gyroscope; picture-in-picture; web-share" referrerpolicy="strict-origin-when-cross-origin" allowfullscreen></iframe>

Open an editable Daytona template, select and save a named **Organization account**,
then open **Build snapshot**. Enter an **Install script** to install the software you
need. The script runs with `/bin/sh` once in fresh provider compute; it is separate from bootstrap
commands that run when Session compute starts. No application catalog or feature
flag is required. Other providers remain available for ordinary template configuration.

Under **Verification and build access**, you can set:

- A verification command, run after installation and again in a fresh sandbox from
  the completed snapshot. Only the checks in that command are verified.
- A metadata-file path: capture up to 16 KiB of non-secret software notes written by
  the script. The notes also remain in the snapshot filesystem.
- A total build timeout between 60 and 1,800 seconds; the default is 600 seconds.
- A build-network policy. Allow installation package sources without widening the
  template's runtime network. Fresh snapshot verification uses the runtime policy.

For example, a script can install a CLI and describe it:

```sh
set -eu
python3 -m pip install --user 'httpie==3.2.4'
mkdir -p /home/daytona/.everruns
cat > /home/daytona/.everruns/sandbox.md <<'NOTES'
# Development sandbox
HTTPie 3.2.4 is installed in ~/.local/bin.
Use ~/.local/bin/http --version to check it.
NOTES
```

Use `/home/daytona/.local/bin/http --version` as the verification command and
`/home/daytona/.everruns/sandbox.md` as the metadata path. Adjust package sources,
paths and permissions for your base image. Scripts can equally install development
tools or desktop software; the template's existing **Desktop** control enables
computer use.

Choose **Build snapshot**, inspect the steps, log and captured notes, then select
**Save new revision**. Everruns first confirms a fresh launch and disposable compute
cleanup. Saving replaces the base snapshot while retaining runtime containment,
account, desktop, lifecycle and bootstrap settings. Existing Agent and Session pins
stay unchanged. If the source template changed during the build, build again from
its current revision instead of overwriting it.

A build may be cancelled. Failure, timeout and interruption clean up disposable
compute and unused artifacts; cleanup errors stay visible and are retried. Server
restart fails interrupted work instead of replaying an install script. One build
can run per organization. Provider compute and snapshot storage are billed to the
selected account. Use **Discard snapshot** to delete an unused artifact. Applied
artifacts cannot be discarded because older revision pins may still need them. Cleaned-up
failed, cancelled and discarded build history is retained for 30 days.
Provider-side credential revocation can prevent cleanup until access is restored.

The build receives no Session workspace, private profile or workload credentials.
Keep secrets out of scripts and software notes. Choose a software-only base snapshot:
files already baked into the base, including any credentials it contains, are copied. The provider account's management
credential stays outside compute. A raw secret readable by an installation script
could be copied into the snapshot, so the builder offers no raw secret input or
mount. Existing HTTP/MCP Bound Secrets are a separate transport contract.

The Session's Sandbox inspection reports provenance and software notes only when
its snapshot and Organization account match an applied build in the same tenant.
Notes are author-supplied reference data; they do not grant capabilities or change
runtime policy.

## Configure an Agent

1. Open **Agents**, then open the Agent.
2. Under **More**, select **Sandbox**.
3. Add a Sandbox Template. The Agent stores its exact revision, not a moving pointer.
4. Choose the policy mode:
   - **Fixed**: every Session gets the single configured Sandbox; Session overrides are rejected.
   - **Selectable**: Playground can select one of the Agent's declared template bindings.
   - **Configurable**: Playground may also submit constrained one-off configuration.
5. Choose the default binding when the policy permits multiple choices.
6. Select **Done**, then **Save changes**.

Bashkit is available without a provider connection. Managed providers are shown as unavailable
when their integration is not installed. User credentials live under **Settings → Connections**, Agent credentials under the Agent's Virtual User, and organization credentials under
**Sandboxes → Provider Accounts**. A fixed Agent policy fixes this choice; Session creation cannot
override it. Do not put credentials in target options or bootstrap commands.

Use Sandbox Templates to select managed provider credentials. Raw `session_sandbox`
capability configurations cannot supply credential bindings or API/toolbox endpoint overrides;
the API rejects them on Agent, Harness, and Session writes.

The built-in [Worker](/built-ins/harnesses/worker/) runs on Everruns' managed Bashkit template when
the Agent has no sandbox policy. An Agent sandbox policy that names Daytona, a container or another
full sandbox replaces the Bashkit shell with that sandbox's own shell. The built-in
[Coding](/built-ins/harnesses/coding/) harness requires a full sandbox: a session fails to start
without one, and a Bashkit-only policy is rejected.

## Start a Playground Session

1. Open **Playground** and start a new Session.
2. Select the Agent.
3. For a selectable or configurable Agent, select an allowed **Sandbox**. A fixed Agent shows the
   resolved Sandbox as read-only.
4. Select **Start Playground chat**.

The Session pins the resolved specification. Editing the Agent or Sandbox Template later affects
new Sessions only. Open the Session's **Workspace** tab to inspect the primary Sandbox ID, pinned
template revision, target, containment, capabilities, recovery class, generation, and lifecycle
state.

## Idle and retention

**When idle** and **Idle after** decide what happens to a running Sandbox nobody is using:
**Checkpoint and stop** or **Stop** pauses it, **Keep running** leaves it on, and **Delete**
deletes it. A paused Sandbox resumes on the next command.

The Sandbox at the provider is disposable: if the Session runs again after its Sandbox was
deleted, it gets a fresh one from the same template and runs the bootstrap commands again. Pick
**Delete** for work that starts from scratch each time, such as reviewing a pull request.

Paused Sandboxes still use provider storage, so Everruns deletes them after **Delete after
paused**: one day by default, or 3, 7, or 30 days, or **Never**. Deleting removes the Sandbox
and its files at the provider, not the Session. The Sandbox's record and history stay on the
**Sandboxes** page under **Deleted**.

```json
{
  "lifecycle": {
    "idle_after_seconds": 900,
    "idle_action": "checkpoint_and_stop",
    "delete_after_seconds": 604800
  }
}
```

Set `delete_after_seconds` to `null` to keep paused Sandboxes until the Session is deleted.

Everruns pauses idle Sandboxes itself. A Daytona Sandbox also gets Daytona's own auto-stop as a
last resort, set 15 minutes past **Idle after** unless the template sets `auto_stop_minutes`. If
the provider stops a Sandbox first anyway, Everruns notices within a few minutes, records it as
paused, and stops counting its running time.

## Why did my Sandbox stop?

Each Sandbox keeps a log of who paused, resumed or deleted it and why, including the times
Everruns decided not to act, for example because the session was running a turn. Ask for a
diagnosis to see the deadlines its pinned lifecycle sets, its recent events, the session's queued
work and, for organization admins, what the provider itself reports:

```bash
everruns sandboxes diagnose sandbox_...
everruns sandboxes events list sandbox_... --from 2026-11-09T00:00:00Z
everruns sandboxes provider get sandbox_...   # organization admins
```

Each finding names what is wrong and how to fix it. A common one is a provider-side auto-stop
shorter than **Idle after**: the provider stops the Sandbox before Everruns would. Platform Chat
runs the same commands when you ask it why a Sandbox stopped. The provider view never includes
the Sandbox's environment variables, proxy credentials or access tokens.

## Outbound network

Daytona, E2B, boxd and Modal templates can limit what the Sandbox reaches on the network. Under
**Outbound network**, choose **Open**, **Only listed domains** (one per line, `*.example.com` for
subdomains), or **Blocked**. The provider enforces the rule on its own network, so it holds for
every process in the Sandbox.

On Daytona, E2B and boxd the Session's network access list narrows the rule further: the Sandbox
reaches only hosts both allow, and a Sandbox resumed later follows the Session's current list.
Sandboxes the agent creates with the provider's own tools, desktops included, get the Session's
list. Providers filter by host, so a URL rule such as `https://pypi.org/simple/` opens all of
`pypi.org` inside the Sandbox.

A deployment that runs the tenant egress proxy can also send E2B Sandbox traffic through it,
so a Sandbox leaves from the proxy's address under the same per-organization limits and usage
counts as agent tools. E2B still applies the template rule first. See
[`EVERRUNS_EGRESS_PROXY_SOCKS_ADDRESS`](/sre/environment-variables/#tenant-egress-proxy).

```json
{
  "containment": {
    "level": "isolated",
    "network": { "mode": "allowlist", "allowed_hosts": ["github.com", "*.github.com"] }
  }
}
```

## Desktop

Daytona, E2B and [Isolated sandbox](/features/isolated-sandboxes/) templates can start the primary Sandbox with a Linux desktop. Turn on **Desktop**
in the template, or set `target.options.desktop` to `true`. The Agent then gets the `computer`
tool: it takes screenshots of the desktop and clicks, types and scrolls on it. The desktop runs in
the same Sandbox as the shell and file tools, so files the agent writes are on the desktop too,
and the template's outbound network rule covers the desktop's browser.

To pick the display size or cap the number of actions, pass the computer-use settings instead of
`true`:

```json
{
  "target": {
    "kind": "managed",
    "provider": "e2b",
    "options": {
      "desktop": { "display_width": 1280, "display_height": 800, "max_actions_per_session": 300 }
    }
  }
}
```

The desktop is the Agent's only display: a template with a desktop replaces any other
computer-use capability the Agent has. On E2B the Sandbox starts from E2B's `desktop` template
unless the template names another one built on it. On Daytona it uses Daytona's default desktop image unless you select a compatible
snapshot, including one created with **Build snapshot**. Desktop resource shape comes
from that image or snapshot, so a desktop template cannot also choose a size preset. Every action
returns a screenshot, which costs image tokens.

### Recordings

Daytona desktops are recorded as video. Recording starts when the agent first uses the desktop in
a turn and stops when the Session goes idle. The video is saved read-only to
`/recordings/desktop-<start time>.mp4` in the Session's files, so it stays after the Sandbox is
deleted, and the chat shows it under the turn with a player and a download link. Recordings count
toward the Session's file storage, and one larger than the per-file limit (2 GB with object
storage, 100 MB without) is not kept. Set `record` to `false`
in the desktop settings to turn recording off:

```json
{ "desktop": { "record": false, "display_width": 1280, "display_height": 800 } }
```

E2B desktops are not recorded yet.

## Copy a Sandbox into a fork or subagent

A forked Session or a subagent normally gets its own new Sandbox, built from its copy of the
workspace files. To skip reinstalling packages and rebuilding, ask for a copy of the source
Session's running Sandbox instead:

```bash
# Fork a Session together with its Sandbox
curl -X POST http://localhost:9300/api/v1/platform/sessions/{session_id}/fork \
  -H "Authorization: Bearer $EVERRUNS_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"sandbox": "fork"}'
```

An agent does the same for a subagent with `spawn_agent` and `"sandbox": "fork"`. The copy is made
when the new Session first uses its Sandbox, and it is its own machine from then on: changes in one
never reach the other.

| Provider | What is copied |
|---|---|
| E2B | Any running Sandbox: files, memory and running processes. The source keeps running, but its open connections drop. |
| Daytona | VM Sandboxes only (a `daytona-vm-*` or custom `LINUX_VM` snapshot), memory included. A container Sandbox, or one with a recovery volume, starts fresh. |
| Others | Nothing: the new Session starts fresh. |

A copy that cannot be made never fails the turn: the new Session starts fresh, as it would without
the option. The copy reflects the Sandbox as it is when the new Session needs it, so a fork from an
earlier message does not rewind the machine.

## Recovery after compute loss

A `checkpointed` Sandbox separates durable workspace state from replaceable physical compute.
Everruns checkpoints successful mutations for targets with `checkpointed` durability. If a Daytona
instance disappears, the next sandbox operation creates replacement compute, restores the workspace,
and continues the same Session. E2B, boxd and Modal use provider snapshots instead; their UI labels that
weaker recovery class explicitly. boxd hibernates an idle Sandbox, so running processes are still
there when it wakes.

Files under the managed workspace survive replacement. Running processes, open terminals, and
in-memory process state do not.

## Keep files from a Sandbox

When `/workspace` is mounted, saving a file there writes it directly to the Session.
Use an ordinary folder such as `/workspace/reports`. Attachments, saved tool outputs,
skills and runtime records are read-only through the mount. Push changes in `/repos`
to Git to keep them across Sandbox replacements.

Without the mount, the Sandbox receives the Session's files in `/workspace`
before each command. Files written in the Sandbox stay on its local disk. To keep a file, such as
a report or a build artifact, the agent calls `keep_file` with its path (and an optional `to`
session path). The file becomes a Session file: it shows in Files, can be sent with
`send_message`, and is put back into `/workspace` if the Sandbox is replaced. One call keeps one
file of up to 32 MiB.

When a lost Sandbox is replaced, the agent's next command says so: the Session's files are back,
and installed packages, running processes and files it never kept are gone. Code survives through
`git push`; the Coding harness commits and pushes to a working branch at each checkpoint.

## API

Create a reusable template:

```json
POST /v1/platform/sandbox-templates
{
  "name": "daytona-build",
  "display_name": "Daytona Build",
  "spec": {
    "target": {
      "kind": "managed",
      "provider": "daytona",
      "credential": { "source": "organization", "connection_id": "..." }
    },
    "durability": "checkpointed"
  }
}
```

Bind exact revisions to an Agent:

```json
{
  "sandbox_policy": {
    "mode": "selectable",
    "default": "scratch",
    "templates": {
      "scratch": {
        "template_revision_id": "sbxtplrev_...",
        "target": { "kind": "vfs", "provider": "bashkit" }
      },
      "build": {
        "template_revision_id": "sbxtplrev_...",
        "target": { "kind": "managed", "provider": "daytona" },
        "durability": "checkpointed"
      }
    }
  }
}
```

Select a declared binding in Playground when the mode is `selectable` or `configurable`:

```json
{
  "agent_id": "agent_...",
  "sandbox": { "use": "build" }
}
```

Use `GET /v1/platform/sandbox-targets` to discover available targets,
`GET /v1/platform/sessions/{session_id}/sandbox` to inspect the resolved Sandbox, and
`GET /v1/platform/sandbox-templates` to list reusable templates. `GET /v1/platform/sandboxes/{id}/diagnosis`,
`/events` and `/provider` back the commands in [Why did my Sandbox stop?](#why-did-my-sandbox-stop).

## Resource Sandbox fleets

The primary Sandbox is implicit: ordinary shell and file tools always address it. An Agent with the
`sandbox_fleet` capability can additionally create explicitly addressed resource Sandboxes through
`sandbox_create`, then use `sandbox_exec`, `sandbox_read_file`, `sandbox_write_file`,
`sandbox_inspect`, `sandbox_checkpoint`, and `sandbox_manage`. Fleet operations never change where
ordinary shell or file tools run.
