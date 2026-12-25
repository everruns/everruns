---
type: Decision
title: "Model-Call Prompts Outside Events"
description: "An llm.generation event keeps what a model call did; the prompt it was sent goes to a per-session store where each distinct message, tool list and provider-body element is kept once, named by its SHA-256. Phase 1 of cold storage."
tags:
  - everruns
  - execution
  - events
  - storage
---

# Model-Call Prompts Outside Events

> Status: **Accepted 2026-12-01. Phase 1 implemented.**

## Summary

`llm.generation` stored the whole prompt of each model call: the runtime's
messages, the tool list and often the provider's own copy of the request body.
A turn of N calls over a growing context stored that context N times, so one
long turn's events reached gigabytes. On 2026-11-30 a listener read about 2,700
events of one turn and took the API servers past 2 GiB.

The event now keeps its `output`, `metadata` and a `request` summary. The
prompt goes to the session's request store, one entry per distinct part, so a
session's stored prompts grow with the session rather than with the square of
each turn. Contract and split/restore code:
`crates/contracts/src/runtime/events/llm_request.rs`.

## Decisions

- **Parts are what was sent, not links to the history.** The runtime masks old
  tool results, interleaves facts and notices, replays context updates and
  applies compaction before every call. A prompt rebuilt from stored messages
  would show something that was never sent, and when that code changes, old
  calls would change with it. Each message entry still carries the id of the
  session message it came from.
- **A part is named by the SHA-256 of its JSON.** Parts: one message, the whole
  tool list, one element of a top-level array of the provider body, and the
  body's remaining envelope. Splitting the body generically keeps driver code
  out of it and dedupes the provider's copy the way the runtime's dedupes.
  Consecutive calls of a turn share all but their new messages, so a call
  usually adds one or two parts.
- **The split happens once, where the event is stored**, and parts are written
  before the event that names them:
  - v1: `EventService::prepare_request` writes the parts
    (`storage/repositories/llm_request_parts.rs`) and the stored row leaves
    the prompt out. In-process listeners (OpenTelemetry, Braintrust) still get
    the prompt in memory, so content recording does not change.
  - v2: the session epoch in agentd writes the parts to the object store
    before proposing the event (`crates/agentd/src/storage/prompt_parts.rs`). This
    replaced dropping the prompt, so a v2 session's Trace shows what each call
    was sent.
- **Object storage first.** v1 keeps one small row per part in
  `llm_request_parts`, with the bytes in object storage when the deployment
  has one (S3 in production) and inline otherwise. The blob GC does not scan
  this prefix. v2 keeps them next to the session's segments, so a move keeps
  them.
- **Best effort on write.** If parts cannot be stored, v1 keeps the prompt
  inline and v2 stores the event without it: losing an event is worse.
- **Readers load parts only when they show a prompt**: the Trace step detail,
  the request sheet and cache-reset check (`TraceSource::trace_event_data`),
  the context report (`SessionEvents::latest_context_generation`), customer
  trace exports, and `GET .../trace/generations/{sequence}/request` for the
  Events view. Usage, cost, budgets, latency and the trace index read only
  metadata and never touch the store.
- **Old events move on the operator's command.** Events stored before the
  split keep their prompt inline until `everruns-server dataplane
  move-inline-prompts` moves it to the request store (the owner asked for
  it, 2026-12-15). An event is rewritten only when its prompt reads back
  exactly from the stored parts; the rest stay inline, and every reader
  accepts both shapes. The events table stays append-only otherwise: its
  update trigger accepts only this change, under `app.prompt_move`. Nothing
  is deleted.

## Fewer objects

Until 2026-12-22 each part was an object of its own. The median part is 1.7 KB,
so production held 747,000 of them for v2 sessions (160,000 for one session)
and 4.2 million for v1. A store charges per request, a listing returns 1,000
names, and a disk spends an inode on each. The owner asked for fewer.

- **A call's new parts are one object.** v2 writes
  `sessions/{session}/prompt-packs/{id}.pack` and the event says where each
  part is (`LlmRequestPart::at`), because the event is what every read starts
  from: no index to load, no listing. v1 writes
  `llm-request-parts/{session}/packs/{id}.ndjson` and keeps the place in the
  row's `blob_key`. Both can be read without the event or the row: a v2 pack
  ends with its index, a v1 object is one part per line and the line's SHA-256
  is the part's digest.
- **Neighbouring parts are read in one range request**, and every part read is
  checked against its digest.
- **The bytes are not Parquet.** Parquet pays off when a query reads a few
  columns of many rows. Here a read wants all of a few rows, and Parquet
  would fetch and decode a whole column chunk for each. What is borrowed is its
  layout: large immutable objects, an index at the end, range reads.
- **Old parts join on the operator's command**: `agentd repack` for v2 and
  `everruns-server dataplane repack-prompt-parts` for v1. Old v2 events name
  digests only and never change, so their parts are packed in digest order and
  a pack's name gives the range it covers. Every pack is read back whole
  before anything points to it. The old objects stay until the operator passes
  `--delete-originals`, which deletes each one only after its bytes were read
  from the pack. Readers accept every layout at once.

## Cold storage

This is phase 1 of moving session history out of the hot database. The
data plane v2 design already describes the target ("Storage in S3", "Trace and
session search in v2" in [data plane v2](data-plane-v2/design.md)): immutable
history segments, content-addressed blobs and search indexes built off the
turn path. The event shape, the store layout and the single read path here are
what those segments and indexes reference.

| Phase | What |
|---|---|
| 1 | Prompts out of events into a content-addressed store (this document) |
| 2 | Old event history into immutable segments in object storage; the hot store keeps recent events and the trace index |
| 3 | Search and analytics over cold history |

Phases 2 and 3 are designed after the v1/v2 decision, which settles whether
the v1 events table needs a cold tier of its own.

## Success bars

- A call writes at most one object, whatever its prompt holds
  (`each_call_writes_one_object_and_reads_back_from_several`).
- A turn's stored prompt bytes grow with its new messages, not with its calls
  (`consecutive_calls_share_their_unchanged_parts`).
- The request sheet shows the same messages, tools and provider body for old
  inline events and new split ones (server trace tests).
- Agentd's memory soak shows no increase from storing parts.
