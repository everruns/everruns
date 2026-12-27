---
type: Specification
title: "Video Generation"
description: "The video_generation capability: Muse Video 2 jobs over host egress, continuation, foreground and background waits, session-file delivery to sandboxes, and the decisions behind it."
tags:
  - everruns
  - execution
  - capabilities
  - video
---

# Video Generation

Status: implemented. Capability `video_generation`, source
`crates/integrations/src/video_generation/`; driver
`crates/drivers/drivers/src/openai/videos.rs`; contract `crates/contracts/src/videos.rs`.
Public page: `docs/capabilities/video-generation.md`.

## Why

Muse Video 2 (Meta, December 2026) renders 4 to 30 seconds of 720p video with sound
and can continue an earlier clip, which makes multi-shot films with consistent
characters possible. A clip takes tens of seconds to minutes to render, so the tool
is built around jobs rather than one blocking request.

## Decisions

- **Opt-in.** Video costs $0.08 per second in and out, so no kit or harness carries it
  by default.
- **Model name, not catalog.** `model` config names the video model
  (`muse-video-2.0`); the tool tries Meta, then OpenRouter. No catalog service for
  video until a second model family exists.
- **The agent edits.** One call makes one clip. Joining, trimming and re-encoding is the
  agent's job with `ffmpeg` in its sandbox, taught by the bundled `video-generation`
  skill. No server-side editing pipeline.
- **Async in two ways.** A call waits up to 10 minutes in the foreground (45 minutes as
  a `spawn_background` run). A job still rendering returns `status: rendering` and its
  `video_id`; calling again with `job_id` collects it without paying twice. The job id
  prefix picks the account (`gen-` OpenRouter, `video_` Meta).

## Outputs and sandboxes

Clips are written as session files (`output_dir`, default `/workspace/videos`), capped at
200 MB per download. Data plane v2 pushes session files newer than the last mark into a
seeded sandbox before every sandbox tool call, so the clip is there on the next command;
a mounted sandbox (fsd) sees it at once. Files the agent makes in the sandbox (the joined
film) come back with `keep_file`. The console plays `/workspace/*.mp4` results from
`generate_video` in a card; Slack `send_message` files allow 25 MiB.

## Egress

Same boundary as images: `EgressImagesTransport` over the host `EgressService`, session
ACL, DNS pinning, no redirects (TM-LLM-047). Reference media is sent as data URLs
(64 MB input budget; 20 images, 5 clips, 5 audio tracks).

## Open items

- Data plane v2 caps a session's files at 256 MiB (about five 30 s clips).
- Spend from `spawn_background` runs of media tools is not counted by session spend,
  which reads `tool.completed` events only.

## Tests

- `crates/integrations/src/video_generation/tests.rs`
- `crates/drivers/drivers/src/openai/videos_tests.rs`
- Example (real model): `crates/everruns/examples/video_generation.rs`
