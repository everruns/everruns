//! Video generation for Framework applications.
//!
//! The `videos` feature registers the `video_generation` capability: agents
//! that list it get `generate_video`, which renders clips of 4 to 30 seconds
//! with sound on Muse Video 2, and the bundled `video-generation` skill on
//! planning shots, keeping characters consistent and joining clips. Provider
//! keys come from the environment, as for [`images`](crate::images):
//!
//! | Provider | Variables |
//! |---|---|
//! | Meta | `META_API_KEY` or `LLAMA_API_KEY` |
//! | OpenRouter | `OPENROUTER_API_KEY` |
//!
//! Meta is used when both are set. Clips cost $0.08 per second of video in
//! and out.
//!
//! ```rust
//! use everruns::{Agent, CapabilityRef, Model};
//!
//! let agent = Agent::builder()
//!     .name("director")
//!     // A real app picks a chat model here, e.g. GPT-6.2 Sol.
//!     .model(Model::simulated("Here is your clip."))
//!     .instructions("Make short films, one clip per shot.")
//!     .capability(CapabilityRef::with_config(
//!         "video_generation",
//!         serde_json::json!({
//!             "default_ratio": "16:9",
//!             "default_duration": 6,
//!             "output_dir": "/workspace/videos"
//!         }),
//!     ))
//!     // The default workspace is read-only; let the videos folder be written.
//!     .allow_workspace_write("/workspace/videos")
//!     .unwrap()
//!     .build()
//!     .unwrap();
//! # let _ = agent;
//! ```
//!
//! Clips are written to the session filesystem under `output_dir` (default
//! `/workspace/.outputs/videos`, which the workspace policy keeps read-only,
//! so name a visible folder).

pub use everruns_integrations::video_generation::{
    DEFAULT_VIDEO_MODEL, VideoGenerationCapability as VideoGeneration,
};
