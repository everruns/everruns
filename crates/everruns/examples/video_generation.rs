//! Direct a two-shot film: a character sheet, a first clip, then a second
//! clip that continues it, saved next to you.
//!
//! The agent runs on GPT-6.2 Sol. It draws the character with Muse Image 2
//! (`image_generation`) and renders both shots with Muse Video 2
//! (`video_generation`), continuing the first clip with `previous_video`.
//! Clips land in the session workspace, here a real directory, so they are
//! MP4 files you can play. Two 4-second shots cost about $1 (the second shot
//! also pays for the first as input).
//!
//! ```text
//! META_API_KEY=... cargo run -p everruns --features openai,videos,local \
//!   --example video_generation -- [OUT_DIR]
//! ```
// `LocalConfig` gives the session a real-disk workspace. It rides the legacy
// facade lane until hosted workspaces move to `SqliteHosting` (EVE-1298).
#![allow(deprecated)]

use std::path::PathBuf;

use everruns::{Agent, CapabilityRef, Engine, LocalConfig, OpenAI, WorkspacePolicy};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("everruns-video-generation"));

    let agent = Agent::builder()
        .name("director")
        .instructions(
            "You direct very short films. First call generate_image once for a character \
             sheet (front, side and back views of the character on a plain background, \
             model muse-image-2.0, size 1536x1024). Then call generate_video for shot 1 \
             with that sheet in reference_images, duration 4 and filename_prefix shot-01. \
             Then call generate_video for shot 2 with previous_video set to shot 1's \
             video_id, the same reference_images, duration 4 and filename_prefix shot-02. \
             Name the character from @Image1 in both prompts. Finish with one sentence per shot.",
        )
        .provider(OpenAI::from_env()?)
        .model("gpt-6.2-sol")
        .capability(CapabilityRef::with_config(
            "image_generation",
            serde_json::json!({
                "model": "muse-image-2.0",
                // Hidden folders stay read-only under the workspace policy.
                "output_dir": "/workspace/sheets"
            }),
        ))
        .capability(CapabilityRef::with_config(
            "video_generation",
            serde_json::json!({
                "default_ratio": "16:9",
                "default_duration": 4,
                "output_dir": "/workspace/videos"
            }),
        ))
        .local(LocalConfig::new(&out))
        // The capabilities write the sheet and the clips into the workspace.
        .workspace_policy(WorkspacePolicy::read_write())
        .build()?;

    let session = Engine::new().create(agent);
    let turn = session
        .send_and_wait(
            "A noir short: Inspector Whiskers, a grey tabby cat in a trench coat and fedora, \
             walks down a rain-soaked alley at night under a flickering streetlight. In the \
             second shot he stops, lights a match, and studies a muddy paw print. No speech.",
        )
        .await?;
    if !turn.success {
        return Err(format!("turn failed: {}", turn.error.unwrap_or_default()).into());
    }
    println!("{}", turn.response);

    let mut clips: Vec<PathBuf> = walk(&out)
        .into_iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "mp4"))
        .collect();
    clips.sort();
    if clips.len() < 2 {
        return Err(format!(
            "expected two clips under {}, found {clips:?}",
            out.display()
        )
        .into());
    }
    for clip in &clips {
        let bytes = std::fs::read(clip)?;
        // An MP4 opens with an `ftyp` box.
        assert_eq!(bytes.get(4..8), Some(&b"ftyp"[..]), "not an MP4");
        println!("saved {} ({} KB)", clip.display(), bytes.len() / 1024);
    }
    Ok(())
}

/// Every file under `root`.
fn walk(root: &std::path::Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files
}
