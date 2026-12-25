---
type: Specification
title: Full-org workflow checks on data plane v2
description: "The nightly check that a real org's everyday workflows work on v2 end to end with a real model: what it runs, how it passes, and the rows still to add."
tags:
  - execution
  - data-plane-v2
  - testing
---

# Full-org workflow checks on data plane v2

The milestone has two halves: 75 000 agents (the verifier,
`verifiers/agents-75k`) and a full org working end to end on v2. This check
is the second half. Until it existed, v2 workflow bugs (a thread that could
not call `finish` or `ask_parent`) were found by a person, not a test.

## What runs

[`scripts/e2e-v2-workflows.mjs`](../../../scripts/e2e-v2-workflows.mjs), from
[`.github/workflows/v2-workflows.yml`](../../../.github/workflows/v2-workflows.yml):
nightly and by hand, on main only: the suite needs the Doppler vault token,
which never runs next to pull request code. A change to the suite is checked
by dispatching it on main after it lands.

- **The Compose stack** (control plane plus agentd, v2 by default) on a
  GitHub runner, from one commit's images: main's own (a missing set is
  built by an amd64-only Docker Publish main snapshot), or any published tag
a dispatch names.
- **Or a Kubernetes install** (`E2E_K8S_NAMESPACE`), for runs off CI: the same
  rows against an install of the chart that already exists (`everruns k8s up`
  with the bundled PostgreSQL), reached through a port-forward. The script
  never installs the chart, so a run tests exactly the install it is given.
  The approvals row needs the utility model, which the chart's `utilityLlm`
  gives the server, the workers and the executors alike. CI stays on Compose.
- **A real model**, GPT-6 Luna through OpenRouter, from Doppler. Workflows
  depend on the model choosing tools, which a simulated model only pretends.
  The key reaches the server through startup seeding only.
- **Driven like a user**, through the public API.
- **One pass or fail per row** in the run summary, and a JSON report.

## Rules

- A row passes on what events and records show (tool calls that succeeded,
  task states, the session's git diff, stream event types), never on the
  reply's wording.
- A failed row gets one retry; both attempts are reported.
- No skipped rows: a row that cannot run reports a failure.
- The last row checks the database: the org is placed on the data plane and
  every session record the server keeps has a data plane summary (channels
  and triggers keep a record), so every row ran on v2.

## Rows

| # | Workflow | Passes when | State |
|---|---|---|---|
| 1 | Chat | the reply streams deltas; `wait=true` returns it; cancel ends a turn as cancelled | in the suite |
| 2 | Coding | the agent writes and edits files, runs bash, and the session's git diff lists the edit | in the suite (session files and the in-process shell; the repositories Changes panel needs a sandbox, later) |
| 3 | Threads | `start_thread` runs a child that asks its parent with `ask_parent`, gets the answer, calls `finish`; the assignment succeeds | in the suite |
| 4 | Spawned agents | the parent spawns another agent, which runs and reports back | in the suite (`spawn`) |
| 5 | Schedules and triggers | a schedule fires on time; a saved-script trigger runs | in the suite (`schedules`: a one-off schedule the agent creates; `scripts`: a manual fire of a trigger that runs a saved script, checked by the script's output) |
| 6 | MCP | an org MCP server and a person's own connection both serve a tool call | in the suite (`mcp`: a public server on the agent, Microsoft Learn; a person's own connection needs an OAuth account, later) |
| 7 | Knowledge, memory, SQL | a knowledge page is read, a fact remembered across sessions, a session database queried | in the suite (`memory`: memory across sessions and SQL; `knowledge`: the bundled `everruns-docs` collection read through `/knowledge`) |
| 8 | Approvals | a guarded tool waits, runs once approved; auto-approval skips the wait | in the suite (`approvals`) |
| 9 | Spend | usage reaches the control plane; a session at zero balance is refused | in the suite (`spend`: a session token budget of 1; the first turn runs, the next is refused once the control plane holds the session) |
| 10 | Slack | a mention in the test workspace gets a threaded reply (Socket Mode) | in the suite (`slack`: signed Events API mentions start a v2 session bound to the thread, the agent answers, a thread reply reuses it; the post back to a real workspace, later) |
| 11 | Moves | a v1 session moves to v2 and continues | in the suite (`moves`, always first: the org is set back to v1 in the database, a new session gets a message, the server's v1 retirement job moves the session with its history (ending the turn if no worker runs it), and its next turn runs there) |
| 12 | Console | chat, the Threads panel and the Files tab render a v2 session | in the suite (`console`: Chromium signs in and opens the session's conversation, Files and Agents pages; the Threads panel inside chat, later) |
| 13 | Session without an agent | a session created with no `agent_id` (the org's default harness, no prompt) is created on v2 and answers | in the suite (`noagent`: v2 once refused it, 409 `data_plane_unavailable`) |

Done means every row passes on main for a week; then the v1, v2 or hybrid
decision.

Thread behaviour the suite cannot force with a real model is covered in the
testkit (`crates/agentd-testkit/tests/subagents.rs`): a thread is offered no
thread tools, and a thread turn that ends without `finish` flags its
parent's assignment (`crates/agentd/src/execution/thread_turns.rs`).
