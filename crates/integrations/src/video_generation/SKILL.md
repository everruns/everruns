# Video generation

`generate_video` renders one clip of 4 to 30 seconds, with sound, from a
prompt and optional references, and saves it as a session MP4 under
`/workspace/.outputs/videos`. Muse Video 2 renders 720p at 24 frames a second
and costs $0.08 per second of video, counting input clips too. A 10 second
clip is $0.80, so a minute of film is about $5 before retakes.

Meta's own prompting guide goes deeper on every point here:
https://dev.meta.ai/docs/skills/muse-video-2-guide.md

## Before the first call

- Agree the plan when the work is more than one clip: the shot list, each
  shot's length and the total cost. One clip for a quick ask needs no plan.
- Pick the shape once and keep it for every shot (`ratio`: 16:9, 9:16, 4:3,
  3:4, 1:1 or 21:9). Clips of different shapes do not join cleanly.

## Writing a prompt

- Describe only what is seen and heard in this clip: subject, action,
  setting, light, camera, sound. Notes such as "title card later" get
  rendered into the picture.
- Say what you want rather than what you don't ("in a grey coat" rather than
  "not in a suit"): a named unwanted thing tends to appear.
- Characters may talk without being asked. Add "no speech" or "no music"
  only when you need silence.
- Spoken lines go in quotes, once each, with who says them.
- On-screen text: quote the exact words and say where they are.
- About 10 seconds is the sweet spot. Longer takes suit one continuous action;
  scenes with many beats are better as several shorter clips.
- Keep the person's own wording when they wrote the prompt; heavy rewrites
  tend to do worse.

## References

Each input is named by a tag that counts from 1 per kind, in the order you
pass it: `@Image1`, `@Image2`, `@Video1`, `@Audio1`. Always say what a
reference is for: "Mara from @Image1", "the camera move of @Video1", "the
voice of @Audio1".

- `reference_images`: session paths or image artifact ids, up to 20.
  Characters, products, places, a style, or the first frame.
- `reference_videos`: session paths (Meta also takes earlier `video_id`s), up
  to 5. A clip to edit or restyle, or motion to copy.
- `reference_audios`: session paths, up to 5. A voice or music to reuse.

## Characters that stay the same

1. If the image_generation capability is on, make a character sheet first:
   one image with front, side and back views (add a face close-up when it
   matters). Muse Image 2 at 1536x1024 works well.
2. Pass the same sheet as `reference_images` on every clip the character is
   in, and name the character at first mention: "Inspector Whiskers from
   @Image1, a grey tabby in a trench coat".
3. Name every prop a character holds at the start of each shot.

## Shot by shot

To continue a clip from its last frame, pass the earlier clip's `video_id`
as `previous_video` and describe only what happens next. The continued clip
counts the earlier clip's seconds as input. On Meta, `previous_video` may
also be a session path. Keep references the same across the chain.

Write a short continuity note before each prompt: where everyone is, what
they hold, the light, the time of day. If a clip comes out wrong, render it
again rather than continuing from a bad shot.

## Long renders

A clip takes from about 20 seconds to a few minutes. When you have other
work to do meanwhile, run the call through `spawn_background`. If a call
returns `status: "rendering"`, call `generate_video` again with only its
`job_id` to collect the clip; do not submit the prompt again. Jobs stay
collectable for days.

## Joining clips into one film

Joining needs ffmpeg, so it needs a sandbox (a shell with `ffmpeg`). Bashkit
cannot run it. Clips appear in the sandbox at the same `/workspace` paths.

```bash
command -v ffmpeg || (sudo apt-get update -qq && sudo apt-get install -y -qq ffmpeg) \
  || pip install --quiet imageio-ffmpeg
cd /workspace/.outputs/videos
printf "file '%s'\n" shot-01.mp4 shot-02.mp4 shot-03.mp4 > shots.txt
# Same model and settings: join without re-encoding.
ffmpeg -y -f concat -safe 0 -i shots.txt -c copy film.mp4 \
  || ffmpeg -y -f concat -safe 0 -i shots.txt -c:v libx264 -crf 18 -c:a aac film.mp4
```

Useful extras:

- Crossfade two clips (1 s overlap, first clip 10 s long):
  `ffmpeg -i a.mp4 -i b.mp4 -filter_complex "[0:v][1:v]xfade=transition=fade:duration=1:offset=9[v];[0:a][1:a]acrossfade=d=1[a]" -map "[v]" -map "[a]" ab.mp4`
- Replace the soundtrack: `ffmpeg -i film.mp4 -i score.mp3 -map 0:v -map 1:a -c:v copy -shortest scored.mp4`
- Trim: `ffmpeg -ss 2 -to 8 -i in.mp4 -c:v libx264 -c:a aac out.mp4`

A sandbox that does not mount session files keeps what it makes to itself:
call `keep_file` on the finished film (when that tool is listed) so it
becomes a session file the person can open.

## Delivering

Clips play in the console chat on their own. To send one to Slack, list it in
`send_message` `files`: one message carries up to 25 MiB, about 15 seconds of
clip. Re-encode a longer film for chat first and say where the full file is:

```bash
ffmpeg -y -i film.mp4 -vf scale=-2:480 -c:v libx264 -crf 28 -preset slow \
  -c:a aac -b:a 96k film-chat.mp4
```

Report the clip paths, the total length and the cost (`cost_usd` on each
result).
