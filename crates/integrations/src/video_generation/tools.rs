//! `generate_video`: submit a clip, wait for it, save it as a session file.
//!
//! A call either submits a new job or, with `job_id`, collects one that is
//! already running. It polls until the job ends or the wait limit passes;
//! past the limit it returns `status: "rendering"` with the job id, so a
//! slow render never holds a turn for long and is never paid for twice.
//! Through `spawn_background` the same call runs detached with a longer
//! wait (`BackgroundExecutableTool`).

use super::capability::{
    DEFAULT_OUTPUT_DIR, MAX_DURATION, MIN_DURATION, RATIOS, VideoGenerationConfig, check_duration,
    parse_config,
};
use crate::image_generation::outputs::{
    add_workspace_prefix, background_outcome, normalize_workspace_path,
};
use crate::image_generation::resolve::EgressImagesTransport;
use async_trait::async_trait;
use base64::Engine;
use everruns_contracts::runtime::background::{
    BackgroundEventSink, BackgroundExecutableTool, BackgroundOutcome, BackgroundProgress,
};
use everruns_contracts::runtime::connection_services::ProviderCredentialStore;
use everruns_contracts::runtime::session_file::SessionFile;
use everruns_contracts::runtime::tool_context::ToolContext;
use everruns_contracts::runtime::tool_narration::{
    ToolNarrationContext, ToolNarrationPhase, narrate_labeled_action,
};
use everruns_contracts::runtime::tools::{Tool, ToolExecutionResult};
use everruns_contracts::tool_types::{ToolCall, ToolHints};
use everruns_contracts::typed_id::ImageId;
use everruns_contracts::videos::{MediaInput, VideoJob, VideoRequest, VideoStatus, VideosDriver};
use everruns_drivers::openai::videos::VideosApiDriver;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

const TOOL_NAME: &str = "generate_video";
/// A 30 s clip is about 50 MB; the cap leaves room for busy scenes.
const MAX_CLIP_BYTES: usize = 200 * 1024 * 1024;
/// All inputs of one request together. They travel base64 inside a JSON body.
const MAX_INPUT_BYTES: usize = 64 * 1024 * 1024;
const MAX_REFERENCE_IMAGES: usize = 20;
const MAX_REFERENCE_VIDEOS: usize = 5;
const MAX_REFERENCE_AUDIOS: usize = 5;
/// Foreground calls wait this long, then hand back the job id.
const FOREGROUND_WAIT: Duration = Duration::from_secs(10 * 60);
/// Background runs wait longer: nothing waits on them.
const BACKGROUND_WAIT: Duration = Duration::from_secs(45 * 60);
/// Muse Video 2 list price per second of video in and out (dev.meta.ai,
/// 2026-12-18). OpenRouter reports its own charge.
const PRICE_PER_SECOND: f64 = 0.08;

pub struct GenerateVideoTool {
    config: Value,
    credentials: Option<Arc<dyn ProviderCredentialStore>>,
    /// Poll interval; tests shorten it.
    poll: Duration,
}

impl GenerateVideoTool {
    pub(crate) fn new(config: Value) -> Self {
        Self {
            config,
            credentials: None,
            poll: Duration::from_secs(5),
        }
    }

    pub(crate) fn with_credentials(
        mut self,
        credentials: Option<Arc<dyn ProviderCredentialStore>>,
    ) -> Self {
        self.credentials = credentials;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_poll(mut self, poll: Duration) -> Self {
        self.poll = poll;
        self
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GenerateVideoArgs {
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub duration: Option<u8>,
    #[serde(default)]
    pub ratio: Option<String>,
    #[serde(default)]
    pub reference_images: Vec<String>,
    #[serde(default)]
    pub reference_videos: Vec<String>,
    #[serde(default)]
    pub reference_audios: Vec<String>,
    #[serde(default)]
    pub previous_video: Option<String>,
    #[serde(default)]
    pub job_id: Option<String>,
    #[serde(default)]
    pub filename_prefix: Option<String>,
    #[serde(default)]
    pub output_dir: Option<String>,
}

/// The account a call renders on.
#[derive(Clone)]
pub(crate) struct ResolvedVideoModel {
    pub provider_type: &'static str,
    pub api_key: String,
    pub base_url: Option<String>,
    pub api_model: String,
}

/// Where progress goes: the turn's tool progress, or a background run's sink.
#[async_trait]
trait Progress: Send + Sync {
    async fn report(&self, message: &str, percent: Option<u8>);
}

struct TurnProgress<'a>(&'a ToolContext);

#[async_trait]
impl Progress for TurnProgress<'_> {
    async fn report(&self, message: &str, percent: Option<u8>) {
        self.0
            .emit_progress_counted(
                TOOL_NAME,
                message,
                percent.map(|percent| (u64::from(percent), 100)),
            )
            .await;
    }
}

struct SinkProgress(Arc<dyn BackgroundEventSink>);

#[async_trait]
impl Progress for SinkProgress {
    async fn report(&self, message: &str, percent: Option<u8>) {
        // Progress is advisory: a sink failure never fails the render.
        let _ = self.0.status(message).await;
        let _ = self
            .0
            .progress(BackgroundProgress {
                current: percent.map(u64::from),
                total: percent.map(|_| 100),
                unit: percent.map(|_| "%".to_string()),
                label: Some(message.to_string()),
                steps: Vec::new(),
            })
            .await;
    }
}

#[async_trait]
impl Tool for GenerateVideoTool {
    fn narrate(
        &self,
        call: &ToolCall,
        phase: ToolNarrationPhase,
        locale: Option<&str>,
        _ctx: ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(narrate_labeled_action(
            &call.arguments,
            phase,
            locale,
            (
                "Rendering video",
                "Rendered video",
                "Could not render video",
            ),
            (
                "Створюю відео",
                "Створив відео",
                "Не вдалося створити відео",
            ),
            &[],
        ))
    }

    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn display_name(&self) -> Option<&str> {
        Some("Generate Video")
    }

    fn description(&self) -> &str {
        "Render one video clip with sound (4-30 s, 720p MP4) from a prompt and optional reference images, clips and audio, or continue an earlier clip. Saves the clip as a session file. With job_id alone, collects a clip still rendering."
    }

    fn parameters_schema(&self) -> Value {
        let paths = |description: &str, max: usize| {
            json!({
                "type": "array",
                "items": { "type": "string" },
                "maxItems": max,
                "description": description
            })
        };
        json!({
            "type": "object",
            "properties": {
                "prompt": {
                    "type": "string",
                    "description": "What is seen and heard in this clip. Name inputs as @Image1, @Video1, @Audio1, counting from 1 per kind in list order, and say what each is for."
                },
                "duration": {
                    "type": "integer",
                    "minimum": MIN_DURATION,
                    "maximum": MAX_DURATION,
                    "description": "Clip length in seconds. Defaults to the configured length (10). Billed per second."
                },
                "ratio": {
                    "type": "string",
                    "enum": RATIOS,
                    "description": "Aspect ratio. Defaults to the configured ratio (16:9). Keep one ratio across clips you will join."
                },
                "reference_images": paths("Session image paths or image artifact ids: characters, products, places, a style or the first frame.", MAX_REFERENCE_IMAGES),
                "reference_videos": paths("Session video paths (or earlier video_ids on Meta) to edit, restyle or copy motion from.", MAX_REFERENCE_VIDEOS),
                "reference_audios": paths("Session audio paths: voices or music to match.", MAX_REFERENCE_AUDIOS),
                "previous_video": {
                    "type": "string",
                    "description": "Continue this clip from its last frame: an earlier result's video_id (or, on Meta, a session video path). Its seconds count as input."
                },
                "job_id": {
                    "type": "string",
                    "description": "Collect a clip that an earlier call left rendering. Pass it alone: nothing is submitted again."
                },
                "filename_prefix": {
                    "type": "string",
                    "description": "File name for the clip, without extension, such as shot-01. Defaults to the video id."
                },
                "output_dir": {
                    "type": "string",
                    "description": "Session folder for the clip. Defaults to the configured folder (/workspace/.outputs/videos)."
                }
            },
            "additionalProperties": false
        })
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default().with_supports_background(true)
    }

    fn requires_context(&self) -> bool {
        true
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error("generate_video requires session context")
    }

    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        match self
            .render(arguments, context, &TurnProgress(context), FOREGROUND_WAIT)
            .await
        {
            Ok(result) | Err(result) => result,
        }
    }

    fn as_background_executable(&self) -> Option<&dyn BackgroundExecutableTool> {
        Some(self)
    }
}

#[async_trait]
impl BackgroundExecutableTool for GenerateVideoTool {
    async fn execute_background(
        &self,
        arguments: Value,
        context: ToolContext,
        sink: Arc<dyn BackgroundEventSink>,
    ) -> Result<BackgroundOutcome, ToolExecutionResult> {
        let result = match self
            .render(arguments, &context, &SinkProgress(sink), BACKGROUND_WAIT)
            .await
        {
            Ok(result) | Err(result) => result,
        };
        background_outcome(result)
    }
}

impl GenerateVideoTool {
    /// The whole call. `Err` carries an error result; `Ok` a success, or a
    /// job still rendering when `wait` passed.
    async fn render(
        &self,
        arguments: Value,
        context: &ToolContext,
        progress: &dyn Progress,
        wait: Duration,
    ) -> Result<ToolExecutionResult, ToolExecutionResult> {
        let args: GenerateVideoArgs = serde_json::from_value(arguments).map_err(|error| {
            ToolExecutionResult::tool_error(format!("Invalid arguments: {error}"))
        })?;
        let config = parse_config(&self.config)?;
        let resolved = resolve_video_model(
            context,
            self.credentials.as_ref(),
            &config,
            args.job_id.as_deref(),
        )
        .await?;
        let driver = build_driver(context, &resolved)?;

        let (job, prompt) = if let Some(job_id) = args.job_id.as_deref() {
            if args.prompt.is_some() || args.previous_video.is_some() {
                return Err(ToolExecutionResult::tool_error(
                    "Pass job_id alone to collect a clip; it submits nothing new.",
                ));
            }
            progress
                .report(&format!("Checking video {job_id}..."), None)
                .await;
            let job = driver
                .get(job_id)
                .await
                .map_err(|error| api_error(&error.0))?;
            (job, None)
        } else {
            let request = build_request(context, &args, &config, &resolved).await?;
            let prompt = request.prompt.clone();
            let job = driver
                .submit(request)
                .await
                .map_err(|error| api_error(&error.0))?;
            progress
                .report(&format!("Rendering video {}...", job.id), job.progress)
                .await;
            (job, Some(prompt))
        };

        let job = self.wait_for(&driver, job, context, progress, wait).await?;
        if job.status != VideoStatus::Completed {
            if job.status == VideoStatus::Failed {
                let error = job.error.clone();
                let message = error
                    .as_ref()
                    .map(|error| error.message.clone())
                    .unwrap_or_else(|| "the provider gave no reason".into());
                let code = error.as_ref().and_then(|error| error.code.clone());
                let hint = if code.as_deref() == Some("content_policy_violation") {
                    " Rephrase the prompt or change the references before trying again."
                } else {
                    ""
                };
                return Err(ToolExecutionResult::tool_error(format!(
                    "Video {} failed ({}): {message}.{hint}",
                    job.id,
                    code.unwrap_or_else(|| "failed".into())
                )));
            }
            return Ok(ToolExecutionResult::success(json!({
                "status": "rendering",
                "video_id": job.id,
                "progress": job.progress,
                "provider": resolved.provider_type,
                "model": resolved.api_model,
                "message": "Still rendering. Call generate_video with only this job_id to collect it; do not submit the prompt again.",
            })));
        }

        progress
            .report(&format!("Downloading video {}...", job.id), Some(100))
            .await;
        let bytes = driver
            .download(&job.id, MAX_CLIP_BYTES)
            .await
            .map_err(|error| api_error(&error.0))?;
        let filename = format!(
            "{}.mp4",
            safe_file_stem(args.filename_prefix.as_deref().unwrap_or(&job.id))
        );
        let output_dir = args
            .output_dir
            .as_deref()
            .or(config.output_dir.as_deref())
            .unwrap_or(DEFAULT_OUTPUT_DIR);
        let session_file = save_clip(context, output_dir, &filename, &bytes).await?;

        let seconds = job.seconds;
        Ok(ToolExecutionResult::success(json!({
            "status": "completed",
            "video_id": job.id,
            "session_file": session_file,
            "filename": filename,
            "media_type": "video/mp4",
            "size_bytes": bytes.len(),
            "seconds": seconds,
            "size": job.size,
            "provider": resolved.provider_type,
            "model": resolved.api_model,
            "prompt": prompt,
            "previous_video": args.previous_video,
            "usage": job.usage.map(|usage| json!({
                "output_video_seconds": usage.output_video_seconds,
                "input_video_seconds": usage.input_video_seconds,
            })),
            "cost_usd": clip_cost(&job),
            "count": 1,
        })))
    }

    async fn wait_for(
        &self,
        driver: &VideosApiDriver,
        mut job: VideoJob,
        context: &ToolContext,
        progress: &dyn Progress,
        wait: Duration,
    ) -> Result<VideoJob, ToolExecutionResult> {
        let started = tokio::time::Instant::now();
        let mut last_progress = job.progress;
        while !job.status.is_terminal() {
            if started.elapsed() >= wait {
                return Ok(job);
            }
            let sleep = tokio::time::sleep(self.poll);
            match context.cancellation.as_ref() {
                Some(cancel) => {
                    tokio::select! {
                        () = sleep => {}
                        () = cancel.cancelled() => {
                            return Err(ToolExecutionResult::tool_error(format!(
                                "Stopped waiting for video {}. It may still finish: collect it with job_id.",
                                job.id
                            )));
                        }
                    }
                }
                None => sleep.await,
            }
            let id = job.id.clone();
            job = match driver.get(&id).await {
                Ok(job) => job,
                // A failed poll is not a failed render: keep the id and try
                // again next round.
                Err(error) => {
                    tracing::warn!(video = %id, error = %error.0, "video poll failed");
                    continue;
                }
            };
            if job.progress != last_progress {
                last_progress = job.progress;
                progress
                    .report(&format!("Rendering video {}...", job.id), job.progress)
                    .await;
            }
        }
        Ok(job)
    }
}

/// Cost of a finished clip: the provider's charge when it reports one,
/// otherwise list price per second in and out.
pub(crate) fn clip_cost(job: &VideoJob) -> Option<f64> {
    let usage = job.usage.as_ref();
    if let Some(cost) = usage.and_then(|usage| usage.cost_usd) {
        return Some(cost);
    }
    let seconds = usage
        .map(|usage| usage.output_video_seconds + usage.input_video_seconds)
        .filter(|seconds| *seconds > 0.0)
        .or(job.seconds)?;
    Some((seconds * PRICE_PER_SECOND * 10_000.0).round() / 10_000.0)
}

fn api_error(message: &str) -> ToolExecutionResult {
    ToolExecutionResult::tool_error(format!("Video API error: {message}"))
}

const NOT_CONFIGURED: &str = "Video generation needs a Meta provider (Muse Video 2 through Meta's Model API) or an OpenRouter provider. Add one in the organization's providers.";

/// Provider types that serve a model, in preference order.
fn provider_candidates(model: &str, job_id: Option<&str>) -> &'static [&'static str] {
    // A job lives on the account that made it; ids say which.
    match job_id {
        Some(id) if id.starts_with("gen-") => return &["openrouter"],
        Some(id) if id.starts_with("video_") => return &["meta"],
        _ => {}
    }
    if model.contains('/') {
        &["openrouter"]
    } else {
        &["meta", "openrouter"]
    }
}

/// OpenRouter namespaces models by vendor; Meta does not.
pub(crate) fn api_model_id(provider_type: &str, model: &str) -> String {
    if provider_type != "openrouter" || model.contains('/') {
        return model.to_string();
    }
    if model.starts_with("muse-video-2") {
        "meta/muse-video-2".to_string()
    } else {
        format!("meta/{model}")
    }
}

pub(crate) async fn resolve_video_model(
    context: &ToolContext,
    fallback: Option<&Arc<dyn ProviderCredentialStore>>,
    config: &VideoGenerationConfig,
    job_id: Option<&str>,
) -> Result<ResolvedVideoModel, ToolExecutionResult> {
    let Some(store) = context.provider_credential_store.as_ref().or(fallback) else {
        return Err(ToolExecutionResult::tool_error(NOT_CONFIGURED));
    };
    let model = config.model();
    for provider_type in provider_candidates(model, job_id) {
        match store.get_default_provider_credentials(provider_type).await {
            Ok(Some(credentials)) => {
                return Ok(ResolvedVideoModel {
                    provider_type,
                    api_key: credentials.api_key,
                    base_url: credentials.base_url,
                    api_model: api_model_id(provider_type, model),
                });
            }
            Ok(None) => {}
            Err(error) => return Err(ToolExecutionResult::internal_error(error)),
        }
    }
    Err(ToolExecutionResult::tool_error(NOT_CONFIGURED))
}

fn build_driver(
    context: &ToolContext,
    resolved: &ResolvedVideoModel,
) -> Result<VideosApiDriver, ToolExecutionResult> {
    // THREAT[TM-LLM-047]: keys and the org-configured base URL only leave
    // through the host egress boundary; no egress service, no video traffic.
    let Some(egress) = context.egress_service.clone() else {
        return Err(ToolExecutionResult::tool_error(
            "Video generation requires the host egress service, which is not available in this environment.",
        ));
    };
    let transport = Arc::new(EgressImagesTransport {
        egress,
        network_access: context.network_access.clone(),
    });
    VideosApiDriver::new(
        transport,
        resolved.provider_type,
        resolved.api_key.clone(),
        resolved.base_url.clone(),
    )
    .ok_or_else(|| ToolExecutionResult::tool_error(NOT_CONFIGURED))
}

pub(crate) async fn build_request(
    context: &ToolContext,
    args: &GenerateVideoArgs,
    config: &VideoGenerationConfig,
    resolved: &ResolvedVideoModel,
) -> Result<VideoRequest, ToolExecutionResult> {
    let error = |message: String| ToolExecutionResult::tool_error(message);
    let prompt = args
        .prompt
        .as_deref()
        .map(str::trim)
        .filter(|prompt| !prompt.is_empty())
        .ok_or_else(|| error("prompt is required (or pass job_id to collect a clip)".into()))?;
    let duration = args.duration.or(config.default_duration);
    if let Some(duration) = duration {
        check_duration(duration).map_err(error)?;
    }
    let ratio = args.ratio.clone().or_else(|| config.default_ratio.clone());
    if let Some(ratio) = ratio.as_deref()
        && !RATIOS.contains(&ratio)
    {
        return Err(error(format!("ratio must be one of {}", RATIOS.join(", "))));
    }
    for (field, list, max) in [
        (
            "reference_images",
            &args.reference_images,
            MAX_REFERENCE_IMAGES,
        ),
        (
            "reference_videos",
            &args.reference_videos,
            MAX_REFERENCE_VIDEOS,
        ),
        (
            "reference_audios",
            &args.reference_audios,
            MAX_REFERENCE_AUDIOS,
        ),
    ] {
        if list.len() > max {
            return Err(error(format!("{field} takes at most {max} items")));
        }
    }

    let mut budget = MAX_INPUT_BYTES;
    let mut reference_images = Vec::with_capacity(args.reference_images.len());
    for reference in &args.reference_images {
        reference_images.push(read_image_reference(context, reference, &mut budget).await?);
    }
    let mut reference_videos = Vec::with_capacity(args.reference_videos.len());
    for reference in &args.reference_videos {
        reference_videos.push(read_media(context, reference, Kind::Video, &mut budget).await?);
    }
    let mut reference_audios = Vec::with_capacity(args.reference_audios.len());
    for reference in &args.reference_audios {
        reference_audios.push(read_media(context, reference, Kind::Audio, &mut budget).await?);
    }
    let previous_video = match args.previous_video.as_deref() {
        Some(reference) => Some(read_media(context, reference, Kind::Video, &mut budget).await?),
        None => None,
    };
    if resolved.provider_type == "openrouter"
        && matches!(previous_video, Some(MediaInput::Data { .. }))
    {
        return Err(error(
            "On OpenRouter, previous_video must be the video_id of a clip it rendered, not a file."
                .into(),
        ));
    }

    Ok(VideoRequest {
        model: resolved.api_model.clone(),
        prompt: prompt.to_string(),
        duration_secs: duration,
        ratio,
        resolution: None,
        reference_images,
        reference_videos,
        reference_audios,
        previous_video,
        safety_identifier: None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Image,
    Video,
    Audio,
}

impl Kind {
    fn noun(self) -> &'static str {
        match self {
            Kind::Image => "image",
            Kind::Video => "video",
            Kind::Audio => "audio",
        }
    }

    fn media_type(self, path: &str) -> Option<&'static str> {
        let lower = path.to_ascii_lowercase();
        let extension = lower.rsplit_once('.').map(|(_, ext)| ext)?;
        match (self, extension) {
            (Kind::Image, "png") => Some("image/png"),
            (Kind::Image, "jpg" | "jpeg") => Some("image/jpeg"),
            (Kind::Image, "webp") => Some("image/webp"),
            (Kind::Video, "mp4" | "m4v") => Some("video/mp4"),
            (Kind::Video, "mov") => Some("video/quicktime"),
            (Kind::Video, "webm") => Some("video/webm"),
            (Kind::Audio, "mp3") => Some("audio/mpeg"),
            (Kind::Audio, "wav") => Some("audio/wav"),
            (Kind::Audio, "m4a" | "aac") => Some("audio/mp4"),
            (Kind::Audio, "ogg" | "oga") => Some("audio/ogg"),
            (Kind::Audio, "flac") => Some("audio/flac"),
            _ => None,
        }
    }

    fn extensions(self) -> &'static str {
        match self {
            Kind::Image => "png, jpg, jpeg or webp",
            Kind::Video => "mp4, m4v, mov or webm",
            Kind::Audio => "mp3, wav, m4a, aac, ogg or flac",
        }
    }
}

/// A provider video id: no slash or dot, so never a session path.
fn is_video_id(reference: &str) -> bool {
    !reference.is_empty()
        && reference.len() <= 128
        && reference
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

async fn read_image_reference(
    context: &ToolContext,
    reference: &str,
    budget: &mut usize,
) -> Result<MediaInput, ToolExecutionResult> {
    if !reference.contains('/')
        && let Ok(image_id) = serde_json::from_value::<ImageId>(json!(reference))
    {
        let Some(image_store) = &context.image_store else {
            return Err(ToolExecutionResult::tool_error(
                "Image artifacts are not available here; pass a session file path instead.",
            ));
        };
        let image = match image_store.get_image(image_id).await {
            Ok(Some(image)) => image,
            Ok(None) => {
                return Err(ToolExecutionResult::tool_error(format!(
                    "Image artifact not found: {image_id}"
                )));
            }
            Err(error) => return Err(ToolExecutionResult::internal_error(error)),
        };
        take_budget(budget, image.data.len(), reference)?;
        return Ok(MediaInput::Data {
            media_type: image.info.content_type,
            data: image.data,
        });
    }
    read_media(context, reference, Kind::Image, budget).await
}

async fn read_media(
    context: &ToolContext,
    reference: &str,
    kind: Kind,
    budget: &mut usize,
) -> Result<MediaInput, ToolExecutionResult> {
    if kind == Kind::Video && is_video_id(reference) {
        return Ok(MediaInput::VideoId(reference.to_string()));
    }
    let Some(file_store) = &context.file_store else {
        return Err(ToolExecutionResult::internal_error_msg(
            "Session file store not available in this context",
        ));
    };
    let normalized = normalize_workspace_path(reference);
    let display = add_workspace_prefix(&normalized);
    let Some(media_type) = kind.media_type(&display) else {
        return Err(ToolExecutionResult::tool_error(format!(
            "Unsupported {} file type for {display}. Use {}.",
            kind.noun(),
            kind.extensions()
        )));
    };
    let file = match file_store.read_file(context.session_id, &normalized).await {
        Ok(Some(file)) if !file.is_directory => file,
        Ok(Some(_)) => {
            return Err(ToolExecutionResult::tool_error(format!(
                "Path is a directory, not a {} file: {display}",
                kind.noun()
            )));
        }
        Ok(None) => {
            return Err(ToolExecutionResult::tool_error(format!(
                "Session file not found: {display}"
            )));
        }
        Err(error) => return Err(ToolExecutionResult::internal_error(error)),
    };
    let Some(content) = file.content.as_deref() else {
        return Err(ToolExecutionResult::tool_error(format!(
            "Session file has no content: {display}"
        )));
    };
    let data = SessionFile::decode_content(content, &file.encoding).map_err(|error| {
        ToolExecutionResult::tool_error(format!("Could not read {display}: {error}"))
    })?;
    take_budget(budget, data.len(), &display)?;
    Ok(MediaInput::Data {
        media_type: media_type.to_string(),
        data,
    })
}

fn take_budget(budget: &mut usize, bytes: usize, name: &str) -> Result<(), ToolExecutionResult> {
    if bytes > *budget {
        return Err(ToolExecutionResult::tool_error(format!(
            "{name} does not fit: the inputs of one clip may total {} MB. Use shorter or smaller references.",
            MAX_INPUT_BYTES / (1024 * 1024)
        )));
    }
    *budget -= bytes;
    Ok(())
}

/// A file name from a caller-chosen prefix: no separators or dot runs.
pub(crate) fn safe_file_stem(prefix: &str) -> String {
    let stem: String = prefix
        .trim()
        .trim_end_matches(".mp4")
        .chars()
        .map(|ch| {
            if ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.') {
                ch
            } else {
                '-'
            }
        })
        .take(100)
        .collect();
    let stem = stem.trim_matches('.').to_string();
    if stem.is_empty() {
        "video".to_string()
    } else {
        stem
    }
}

async fn save_clip(
    context: &ToolContext,
    output_dir: &str,
    filename: &str,
    bytes: &[u8],
) -> Result<String, ToolExecutionResult> {
    let Some(file_store) = &context.file_store else {
        return Err(ToolExecutionResult::internal_error_msg(
            "Session file store not available in this context",
        ));
    };
    let dir = normalize_workspace_path(output_dir);
    let path = if dir == "/" {
        format!("/{filename}")
    } else {
        format!("{}/{filename}", dir.trim_end_matches('/'))
    };
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    match file_store
        .write_file(context.session_id, &path, &encoded, "base64")
        .await
    {
        Ok(_) => Ok(add_workspace_prefix(&path)),
        // Quota and policy errors are the model's to work around.
        Err(error) => Err(ToolExecutionResult::tool_error(format!(
            "Rendered the clip but could not save {}: {error}",
            add_workspace_prefix(&path)
        ))),
    }
}
