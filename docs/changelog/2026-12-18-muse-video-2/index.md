---
title: Agents direct short films with Muse Video 2
description: A new Video Generation capability renders clips with sound on Muse Video 2 and continues them shot by shot; Muse Image 2 joins image generation.
date: 2026-12-18
kind: feature
significance: major
products: [platform, cloud, framework]
surfaces: [ui, api]
links:
  docs: [/capabilities/video-generation/, /capabilities/image-generation/]
---

This noir short is two four-second shots from one request to a Framework agent. It drew a character sheet with Muse Image 2, rendered the alley walk, then continued that clip into the match and the paw print, for about a dollar.

<video src="./noir-short@2x.mp4" poster="./noir-short-poster@2x.png" controls muted playsinline></video>

Add [Video Generation](/capabilities/video-generation/) to an agent and `generate_video` renders 4 to 30 seconds of 720p video with sound from a prompt and references. `previous_video` continues an earlier clip, so a film is a chain of shots joined with `ffmpeg` in the sandbox. Clips land in session files and play in a card above the reply. Slow renders return a `video_id` to collect later, and all media tools run through `spawn_background`.

Muse Video 2 costs $0.08 per second on Meta or OpenRouter. Muse Image 2 ($0.01 an image, any shape) now backs [image generation](/capabilities/image-generation/) when no provider serves GPT Image. Slack files from `send_message` go up to 25 MiB.
