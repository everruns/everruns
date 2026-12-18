---
title: Video Generation
description: Render video clips with sound from a prompt, images and earlier clips with Muse Video 2, continue them shot by shot and keep them as session files.
appliesTo: [platform, cloud, framework]
---

| | |
|---|---|
| **ID** | `video_generation` |
| **Category** | Media |
| **Features** | None |
| **Dependencies** | Skills |

Video Generation gives an agent one tool, `generate_video`, and a bundled `video-generation` skill. Each call renders one clip of 4 to 30 seconds, 720p at 24 frames a second with sound, and saves it as an MP4 in the session's files. The model is Meta's [Muse Video 2](https://research.meta.ai/blog/muse-video2-and-image2).

Add it to an agent on purpose: it is off by default. Clips are billed per second of video, $0.08 for each second rendered and each second of video passed in, so a 10 second clip costs $0.80 and a minute of film about $5 before retakes.

## Providers

Muse Video 2 runs on a [Meta](/providers/meta/) provider (Meta Model API) or an [OpenRouter](/providers/openrouter/) provider. The capability uses the organization's default Meta provider, then its default OpenRouter provider. A job is always collected from the account that started it.

## Settings

```json
{
  "model": "muse-video-2.0",
  "default_ratio": "16:9",
  "default_duration": 10,
  "output_dir": "/workspace/.outputs/videos"
}
```

| Setting | Default | Meaning |
|---|---|---|
| `model` | `muse-video-2.0` | Video model name. On OpenRouter it is sent as `meta/muse-video-2`. |
| `default_ratio` | `16:9` | Shape when a call names none: `16:9`, `9:16`, `4:3`, `3:4`, `1:1` or `21:9`. |
| `default_duration` | model default (10) | Clip length in seconds when a call names none, 4 to 30. |
| `output_dir` | `/workspace/.outputs/videos` | Session folder clips are saved to. |

## The tool

`generate_video` takes a `prompt` and, optionally:

- `duration` and `ratio` for this clip.
- `reference_images`: up to 20 session image paths or image artifact ids, for characters, products, places, a style or the first frame.
- `reference_videos`: up to 5 session video paths (on Meta, also earlier `video_id`s), to edit, restyle or copy motion from.
- `reference_audios`: up to 5 session audio paths, for a voice or music.
- `previous_video`: continue an earlier clip from its last frame, by its `video_id` (on Meta, also a session video path). Its seconds count as input.
- `filename_prefix` and `output_dir` for the saved file.

The prompt names inputs by tag, counting from 1 per kind in list order: `@Image1`, `@Video1`, `@Audio1`. One request carries up to 64 MB of inputs.

The result has the clip's `video_id`, its `session_file`, length, size, the provider and model, and `cost_usd`. Clip costs show in the session's spend with generated images.

## Long renders

A clip takes from about 20 seconds to a few minutes. A call waits up to 10 minutes. If the clip is not ready by then, the call returns `status: "rendering"` with the `video_id`, and the agent calls `generate_video` again with only `job_id` to collect it. Nothing is submitted or paid for twice, and a job stays collectable for days.

The tool supports background runs (`background_execution`): through `spawn_background` the same call runs detached and waits up to 45 minutes, so the agent can keep working while a clip renders. `generate_image` and `edit_image` run in the background the same way.

## Longer films

One clip is at most 30 seconds. Longer films are several clips:

1. Make a character sheet with [Image Generation](/capabilities/image-generation/) and pass it as a reference on every clip.
2. Continue each shot from the last with `previous_video`.
3. Join the clips with `ffmpeg` in the agent's sandbox.

The bundled skill walks the agent through this, with prompting rules, continuity notes and the `ffmpeg` commands. Meta's own [Muse Video 2 prompting guide](https://dev.meta.ai/docs/skills/muse-video-2-guide.md) goes deeper.

## Where clips show up

- **Console chat**: each finished clip plays in a card above the agent's reply, with its length and cost.
- **Session files**: clips are ordinary files, so the Files tab previews and downloads them.
- **Sandboxes**: a sandbox that mounts the session's files sees a clip at the same `/workspace` path at once. Other sandboxes get it on their next command, when new session files are pushed in. A film the agent joins in a sandbox that does not mount session files becomes a session file through `keep_file`.
- **Slack**: `send_message` attaches session files of up to 25 MiB per message, about 15 seconds of clip. The skill re-encodes a longer film for chat.

## Framework

In a [Framework](/framework/) app, the `videos` feature registers the capability with keys from the environment: `META_API_KEY` (or `LLAMA_API_KEY`), or `OPENROUTER_API_KEY`. The [`video_generation`](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/video_generation.rs) example directs a two-shot film. In `serve.toml`, a `[videos]` section gives every agent the tool and saves clips under `/workspace/videos`.
