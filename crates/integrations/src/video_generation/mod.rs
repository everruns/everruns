#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
//! Video generation integration.
//!
//! Provides the `video_generation` capability with the `generate_video` tool:
//! clips from Muse Video 2 on a Meta or OpenRouter provider, kept as session
//! files, plus a bundled `video-generation` skill on prompting, continuing
//! clips and joining them into a longer film. Hosts add it from
//! [`CAPABILITY_PLUGINS`].
//!
//! Part of the [Everruns](https://everruns.com) ecosystem.
//!
//! ```rust
//! use everruns_contracts::runtime::capabilities::Capability;
//! use everruns_integrations::video_generation::VideoGenerationCapability;
//!
//! assert_eq!(VideoGenerationCapability::new().id(), "video_generation");
//! ```
//!
//! Requests go through the typed videos driver in `everruns-drivers`, sent
//! over the host egress service so provider keys only reach validated
//! origins.

mod capability;
mod tools;

pub use capability::{CAPABILITY_PLUGINS, DEFAULT_VIDEO_MODEL, VideoGenerationCapability};
pub use tools::GenerateVideoTool;

#[cfg(test)]
mod tests;
