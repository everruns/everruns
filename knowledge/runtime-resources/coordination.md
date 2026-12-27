---
type: Specification
title: "Coordination"
description: "Coordinator agents hand work to threads and keep the person's view of it."
tags:
  - everruns
  - runtime-resources
---
# Coordination

> Superseded in part (2026-11-25): agents start other agents through Spawn agents or Threads, never both; see [Threads: How Agents Hand Off Work](threads.md). This page keeps the executor details.

Status: implemented. Every Platform Chat session, Main chat and side chats
alike, is a coordinator; there is no flag (the `chat_threads` opt-in was removed
2026-11-10, see [Chat, side chats, threads](../ui/chat-mode.md)). Custom agents
opt in by adding the `coordination` capability.

A **coordinator** is an agent session that does not do focused work itself. It
starts **threads** (child sessions) for that work, relays the person's follow-ups
to them, and reports back. The model follows a Claude Projects project: the
person talks to one place, work happens in threads they can open, and a board
shows what is working, what needs them, and what is ready for review.

The `coordination` capability
([`threads.rs`](../../crates/capabilities/src/capabilities/threads.rs))
owns the tools, limits and executor. Its header comment carries the detailed
decisions; this concept owns the contract.

## Model

- A **thread** is a session whose `parent_session_id` is the coordinator. It
  keeps the `subagent` source, so no new session kind exists.
- An **assignment** is one unit of work: a [session task](session-tasks.md) of
  kind `assignment`, owned by the coordinator, linked to the thread through
  `links.child_session_id`. A thread is long-lived and carries one assignment
  per unit of work over its life; a follow-up after completion opens a new one.
- The thread's worker is the coordinator's own agent (`self`) or any agent the
  person may run, limited by the capability's `workers` list. The agent's team
  members (its `agent_handoff` members) are always allowed, named by member
  name or agent id, so a coordinator without a sandbox can hand coding work to
  the member built for it without a second list to keep in sync. A coordinator
  supersedes the Agents capability: it still names the team, but its
  `spawn_agent` is withheld, so threads are the only way to hand off work.
  Because the Agents prompt is withheld too, `list_threads` returns the team
  (worker name and description) and the coordinator prompt points there. Either way the
  thread runs on the worker agent's current harness, never the coordinator
  session's: a long-lived coordinator can predate a harness move (old Platform
  Chats stayed on `generic` after the agent moved to a different harness), and
  session creation validates against the agent's binding.
- Threads do not nest and do not message each other. Every route goes through
  the coordinator, so routing has one owner and one record.

## Lifecycle and board

The board groups threads by their latest assignment:

| Group | When |
|---|---|
| Needs you | assignment awaits input or failed |
| Working | assignment queued or running |
| Ready for review | assignment succeeded, thread not resolved |
| Open | assignment cancelled |
| Resolved | coordinator resolved the thread (`state_detail = "resolved"`) |

A conversation without assignments groups by its session instead
([`chat-thread-work.ts`](../../apps/ui/src/lib/chat-thread-work.ts)): archived
is Resolved whatever its last status, `active` is Working, a session that never
ran a turn is Open.

A thread keeps the title of its first assignment; a follow-up assignment's
title leads the row's preview instead of renaming the thread.

The worker reports through tools injected into any session with an open
assignment: a checklist (`progress.steps` on the task), completion with a
summary and artifacts, a decision ask, a report, and a redirect for work that
belongs to another thread. A thread turn that ends without completing flags the
assignment as needing attention, so the coordinator always hears back
([`listeners/coordination/mod.rs`](../../crates/server/src/listeners/coordination/mod.rs)).

## Wake-ups and provenance

Task state changes wake the coordinator with an injected user-role message that
carries `everruns_origin = task_wake` metadata. The model sees it prefixed as an
automatic update. The report is for the coordinator, and client-supplied
metadata cannot forge the origin
(`strip_reserved_message_metadata` in `crates/contracts/src/runtime/message.rs`).

Wake texts and the briefs a thread receives stay written for the model (task
ids, the worker's instructions). The person reads the coordinator's reply, and
the report stays in the task's own thread, so the main chat never shows it. A
wake right after its task's run card renders nothing, because the card already
shows the outcome. Elsewhere it is one status line (finished, failed, or the
task's question, cut to one line) that jumps to the card and opens the thread.
Progress messages render nothing. The raw text stays in the message info
popover, and a wake that does not parse falls back to a folded line
([`chat-thread-messages.ts`](../../apps/ui/src/lib/chat-thread-messages.ts),
[`task-update-marker.tsx`](../../apps/ui/src/components/chat/task-update-marker.tsx)).

## Framework

The `everruns` facade runs the same capability on a local profile
([`threads.rs`](../../crates/everruns/src/threads.rs)). Threads are
sessions of the engine that owns the coordinator and run its agent or a registered
member; an unknown worker is refused, since a local profile has no agent catalog. The
settlement rules for a thread turn live with the capability
(`settle_thread_turn`), so the server listener and the facade apply the same
ones. The facade settles the turns it starts on a thread; a turn the
application starts on a thread directly is not settled. Automatic updates go
through an observer on the profile's task registry and cover `assignment`
tasks only. [`examples/coordinator-agent`](../../examples/coordinator-agent)
is the runnable proof.

### Framework host recovery

Thread delivery is a durable obligation linked to the existing assignment, not
another assignment or child session. Briefs use the assignment identity and
relays use their task-message identities. The local runner records acceptance
before returning; startup also reconciles the gap between recording an assignment
or relay and accepting its delivery. Retried delivery retains its first causal
context and input identity. The journal, rather than an acknowledgement alone,
decides whether to settle, resume an interrupted turn, or begin queued input.

Legacy local hosts recover when the owning parent is attached again. They retain
only credential-free child identity and use process-incarnation ownership evidence
(including Linux boot/start identity, so PID reuse cannot hide a restart); a live
or unknown owner is not permission to replay. Native SQLite hosts use their
existing supervisor and admission receipts. Their recovery note and command
cleanup run inside the child's claimed epoch, never from a frontend's observation
of another executor. Accepted inputs are inspected even if the delivery worker
had not claimed them before exit, and background cancellation is requested before
reattachment. Both paths apply the shared turn settlement rules to the assignment that accepted
that delivery; a newer follow-up cannot receive an older outcome. Cleanup and
explicit reopen serialize through a process-owned lifecycle guard and recheck the
latest assignment before changing its command boundary. Restore failures refuse
follow-up admission. Terminal cleanup acknowledges the old obligations, so a later
scan cannot stop fresh commands. Completed, closed, unrelated and waiting assignments without pending input are not restarted.

On Linux, host-shell commands and their process groups are journaled by session
before exec. Interrupted turns stop only that thread's groups; closing also fences
new commands until explicit reopen. Other sessions' commands survive. A normal
command completion keeps surviving background descendants owned by its session.
A descriptor-free guard reserves the original Linux process-group identity until
cleanup, including after its shell exits; ordinary completion without surviving
descendants releases the guard; it also releases itself when the last detached
descendant exits naturally. Cleanup needs a matching live kernel identity,
so a stale group number alone cannot authorize a signal. Periodic reconciliation
does not stop commands started by a recovered live turn.
Commands that deliberately escape the process group and other platforms are outside
this restart cleanup guarantee. Recovery does not promise exactly-once external
effects: the existing interrupted-tool policy still refuses replay of uncertain,
non-idempotent calls and the resume note asks the agent to inspect surviving state.

The [offline restart tests](../../crates/everruns/src/threads/tests.rs) exit a host
process, reattach through Engine and check identity, delivery deduplication and
command isolation and reopening the exact isolated workspace without provisioning.
[Shell ownership tests](../../crates/core/src/host/capabilities/shell/processes.rs)
cover exited shell leaders, stale identities and normal guard release.
[SQLite process-exit tests](../../crates/everruns/src/hosting/sqlite/services/interrupted_thread_tests.rs)
exercise supervision in both database layouts; [receipt tests](../../crates/everruns/src/hosting/sqlite/services/thread_recovery_tests.rs)
cover re-opening a completed admission before its delivery acknowledgement.

## Invocation identity

A wake-up is a platform-injected message, so it needs its own runtime
invocation record or the worker refuses it. It continues the session's latest
invocation (same person and responder), never an identity taken from the task
(`record_continued_runtime_invocation`).

## Reply channel

Relayed text is framed in one place (`frame_brief` / `frame_relay`), so a later
tool-based reply channel replaces those helpers rather than the routing.

## Not yet

Reassigning, transferring or merging threads; verbatim cited relays;
`thread.routed` events; a Move action on the board.
