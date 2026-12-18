//! Video generation service contract.
//!
//! A [`VideosDriver`] renders clips for one bound account. Video APIs are
//! jobs: a submit returns at once, the caller polls until the job ends, then
//! downloads the MP4. The shipped implementation in `everruns-drivers`
//! speaks Meta's Model API (`/v1/videos`) and OpenRouter's video API.
//!
//! Drivers never dial the network themselves: they hand requests to an
//! [`ImagesTransport`](crate::images::ImagesTransport), the same egress-backed
//! transport image drivers use, so a provider key only reaches its configured
//! origin (THREAT[TM-LLM-047]).

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// One input clip, image or sound, as the request names it.
#[derive(Clone, PartialEq, Eq)]
pub enum MediaInput {
    /// Bytes sent inline as a base64 data URL.
    Data {
        /// Media type, for example `image/png` or `video/mp4`.
        media_type: String,
        /// Raw bytes.
        data: Vec<u8>,
    },
    /// A clip this provider made earlier, by its job id. Sent without an
    /// upload.
    VideoId(String),
}

impl std::fmt::Debug for MediaInput {
    /// Never renders the bytes.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MediaInput::Data { media_type, data } => f
                .debug_struct("Data")
                .field("media_type", media_type)
                .field("bytes", &data.len())
                .finish(),
            MediaInput::VideoId(id) => f.debug_tuple("VideoId").field(id).finish(),
        }
    }
}

/// One clip to render.
#[derive(Debug, Clone, Default)]
pub struct VideoRequest {
    /// Model id as the provider expects it.
    pub model: String,
    /// What happens in the clip. Inputs are named `@Image1`, `@Video1`,
    /// `@Audio1`, counting from 1 per kind in list order.
    pub prompt: String,
    /// Clip length in whole seconds.
    pub duration_secs: Option<u8>,
    /// Aspect ratio, such as `16:9`.
    pub ratio: Option<String>,
    /// Output resolution, such as `720p`.
    pub resolution: Option<String>,
    /// Reference images (characters, places, a style, the first frame).
    pub reference_images: Vec<MediaInput>,
    /// Clips to edit, restyle or copy motion from.
    pub reference_videos: Vec<MediaInput>,
    /// Voices or music to match or reuse.
    pub reference_audios: Vec<MediaInput>,
    /// A clip to continue from its final frame.
    pub previous_video: Option<MediaInput>,
    /// Stable, privacy-preserving id of the end user behind the request.
    pub safety_identifier: Option<String>,
}

/// Where a job stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoStatus {
    /// Waiting to start.
    Queued,
    /// Rendering.
    InProgress,
    /// Finished; the clip can be downloaded.
    Completed,
    /// Ended without a clip (failed, cancelled or expired).
    Failed,
}

impl VideoStatus {
    /// Whether the job has ended, with or without a clip.
    pub fn is_terminal(self) -> bool {
        matches!(self, VideoStatus::Completed | VideoStatus::Failed)
    }
}

/// Why a job ended without a clip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoJobError {
    /// Provider error code, such as `content_policy_violation`.
    pub code: Option<String>,
    /// Message from the provider.
    pub message: String,
    /// Whether sending the same request again may succeed.
    pub retryable: Option<bool>,
}

/// Seconds a provider billed or reported.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct VideoUsage {
    /// Seconds of generated video.
    pub output_video_seconds: f64,
    /// Seconds of input video (reference clips and the previous clip).
    pub input_video_seconds: f64,
    /// Charged amount in USD, when the provider reports one (OpenRouter).
    pub cost_usd: Option<f64>,
}

/// A video job as the provider last reported it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoJob {
    /// Provider job id; with [`VideosDriver::get`] it collects the clip
    /// later, and Meta takes it as `previous_video`.
    pub id: String,
    /// Where the job stands.
    pub status: VideoStatus,
    /// Percent done (0 to 100), when the provider reports it.
    pub progress: Option<u8>,
    /// Clip length in seconds, when known.
    pub seconds: Option<f64>,
    /// Output size such as `1280x720`, when known.
    pub size: Option<String>,
    /// Why the job failed.
    pub error: Option<VideoJobError>,
    /// Reported usage.
    pub usage: Option<VideoUsage>,
}

/// Error from a videos driver. The message is shown to the agent, so it
/// never carries credentials.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct VideosDriverError(pub String);

/// Renders clips for one bound account.
#[async_trait]
pub trait VideosDriver: Send + Sync {
    /// Start a job. Returns at once with the queued job.
    async fn submit(&self, request: VideoRequest) -> Result<VideoJob, VideosDriverError>;

    /// The job's current state.
    async fn get(&self, job_id: &str) -> Result<VideoJob, VideosDriverError>;

    /// The finished clip's MP4 bytes, refusing clips over `max_bytes`.
    async fn download(&self, job_id: &str, max_bytes: usize) -> Result<Vec<u8>, VideosDriverError>;
}
