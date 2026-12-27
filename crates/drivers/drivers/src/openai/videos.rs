//! Video generation APIs as a [`VideosDriver`]: Meta's Model API
//! (`/v1/videos`, Muse Video 2) and OpenRouter (`/api/v1/videos`).
//!
//! Both are jobs: a JSON submit returns a job id at once, `GET` on the job
//! reports its status, and `GET .../content` returns the MP4. They differ in
//! field names (Meta `ratio`, `reference_images`, `previous_video`;
//! OpenRouter `aspect_ratio`, `input_references`, `previous_job_id`) and
//! status words (OpenRouter `pending`, `cancelled`, `expired`). Shapes were
//! probed live on both on 2026-12-18.
//!
//! THREAT[TM-LLM-047]: the driver never dials. Every URL it builds is the
//! configured base plus a fixed path and a job id it checked, and requests go
//! through the host's [`ImagesTransport`] (ACLs, DNS pinning, no redirects).
//! The key is never sent to a URL a response named.

use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use everruns_contracts::images::{ImagesHttpBody, ImagesHttpRequest, ImagesTransport};
use everruns_contracts::videos::{
    MediaInput, VideoJob, VideoJobError, VideoRequest, VideoStatus, VideoUsage, VideosDriver,
    VideosDriverError,
};
use futures::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};

use super::images::{DEFAULT_META_BASE_URL, DEFAULT_OPENROUTER_BASE_URL};

/// Submits and polls are small JSON calls.
const CALL_TIMEOUT_MS: u64 = 60_000;
/// A 30 s clip is about 50 MB.
const DOWNLOAD_TIMEOUT_MS: u64 = 300_000;
/// Error bodies are echoed into tool errors; cap them so a hostile endpoint
/// cannot flood the transcript.
const MAX_ERROR_BODY_CHARS: usize = 2048;

/// Which video API an account speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dialect {
    Meta,
    OpenRouter,
}

/// The video API for one account.
#[derive(Clone)]
pub struct VideosApiDriver {
    transport: Arc<dyn ImagesTransport>,
    dialect: Dialect,
    api_key: String,
    base_url: String,
    headers: Vec<(String, String)>,
}

impl std::fmt::Debug for VideosApiDriver {
    /// Never renders the key.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideosApiDriver")
            .field("dialect", &self.dialect)
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

impl VideosApiDriver {
    /// Provider types with a video API.
    pub const PROVIDER_TYPES: &'static [&'static str] = &["meta", "openrouter"];

    /// A driver for `provider_type` (`meta` or `openrouter`) at `base_url`,
    /// or that provider's default root. `None` for providers without a
    /// video API.
    pub fn new(
        transport: Arc<dyn ImagesTransport>,
        provider_type: &str,
        api_key: impl Into<String>,
        base_url: Option<String>,
    ) -> Option<Self> {
        let (dialect, default_base) = match provider_type {
            "meta" => (Dialect::Meta, DEFAULT_META_BASE_URL),
            "openrouter" => (Dialect::OpenRouter, DEFAULT_OPENROUTER_BASE_URL),
            _ => return None,
        };
        let base_url = base_url
            .filter(|url| !url.trim().is_empty())
            .unwrap_or_else(|| default_base.to_string());
        Some(Self {
            transport,
            dialect,
            api_key: api_key.into(),
            base_url: normalize_base(&base_url),
            headers: Vec::new(),
        })
    }

    /// Extra provider request headers (provider settings), sent on every call.
    pub fn with_headers(mut self, headers: impl IntoIterator<Item = (String, String)>) -> Self {
        self.headers = headers.into_iter().collect();
        self
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<Vec<u8>>,
        timeout_ms: u64,
        stream: bool,
    ) -> Result<ImagesHttpRequest, VideosDriverError> {
        let url = format!("{}/{}", self.base_url, path);
        reqwest::Url::parse(&url)
            .map_err(|error| VideosDriverError(format!("invalid video API URL: {error}")))?;
        let mut headers = vec![(
            "authorization".to_string(),
            format!("Bearer {}", self.api_key),
        )];
        if body.is_some() {
            headers.push(("content-type".to_string(), "application/json".to_string()));
        }
        headers.extend(self.headers.iter().cloned());
        Ok(ImagesHttpRequest {
            method: method.to_string(),
            url,
            headers,
            body: body.unwrap_or_default(),
            stream,
            timeout_ms,
        })
    }

    async fn call_json(&self, request: ImagesHttpRequest) -> Result<Value, VideosDriverError> {
        let response = self
            .transport
            .send(request)
            .await
            .map_err(|e| VideosDriverError(e.0))?;
        let body = collect(response.body, 1024 * 1024).await?;
        if !(200..300).contains(&response.status) {
            return Err(status_error(response.status, &body));
        }
        serde_json::from_slice(&body).map_err(|error| {
            VideosDriverError(format!("failed to decode video API response: {error}"))
        })
    }

    fn submit_body(&self, request: &VideoRequest) -> Result<Value, VideosDriverError> {
        match self.dialect {
            Dialect::Meta => Ok(meta_body(request)),
            Dialect::OpenRouter => openrouter_body(request),
        }
    }
}

fn normalize_base(base_url: &str) -> String {
    let mut normalized = base_url.trim().trim_end_matches('/');
    for suffix in ["/videos", "/chat/completions", "/responses", "/images"] {
        if let Some(prefix) = normalized.strip_suffix(suffix) {
            normalized = prefix;
            break;
        }
    }
    normalized.to_string()
}

/// Job ids go into URL paths, so only plain id characters pass.
fn check_job_id(job_id: &str) -> Result<&str, VideosDriverError> {
    if job_id.is_empty()
        || job_id.len() > 128
        || !job_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(VideosDriverError(format!("invalid video job id: {job_id}")));
    }
    Ok(job_id)
}

fn data_url(media_type: &str, data: &[u8]) -> String {
    format!(
        "data:{media_type};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(data)
    )
}

/// Meta: `{ "image_url": ... }`, `{ "video_url": ... }` or `{ "video_id": ... }`.
fn meta_media(kind: &str, input: &MediaInput) -> Value {
    match input {
        MediaInput::Data { media_type, data } => {
            json!({ format!("{kind}_url"): data_url(media_type, data) })
        }
        MediaInput::VideoId(id) => json!({ "video_id": id }),
    }
}

fn meta_body(request: &VideoRequest) -> Value {
    let mut object = serde_json::Map::new();
    object.insert("model".into(), json!(request.model));
    object.insert("prompt".into(), json!(request.prompt));
    if let Some(duration) = request.duration_secs {
        object.insert("duration".into(), json!(duration));
    }
    if let Some(ratio) = &request.ratio {
        object.insert("ratio".into(), json!(ratio));
    }
    if let Some(resolution) = &request.resolution {
        object.insert("resolution".into(), json!(resolution));
    }
    for (field, kind, inputs) in [
        ("reference_images", "image", &request.reference_images),
        ("reference_videos", "video", &request.reference_videos),
        ("reference_audios", "audio", &request.reference_audios),
    ] {
        if !inputs.is_empty() {
            let items: Vec<Value> = inputs.iter().map(|input| meta_media(kind, input)).collect();
            object.insert(field.into(), Value::Array(items));
        }
    }
    if let Some(previous) = &request.previous_video {
        object.insert("previous_video".into(), meta_media("video", previous));
    }
    if let Some(id) = &request.safety_identifier {
        object.insert("safety_identifier".into(), json!(id));
    }
    Value::Object(object)
}

fn openrouter_body(request: &VideoRequest) -> Result<Value, VideosDriverError> {
    let mut object = serde_json::Map::new();
    object.insert("model".into(), json!(request.model));
    object.insert("prompt".into(), json!(request.prompt));
    if let Some(duration) = request.duration_secs {
        object.insert("duration".into(), json!(duration));
    }
    if let Some(ratio) = &request.ratio {
        object.insert("aspect_ratio".into(), json!(ratio));
    }
    if let Some(resolution) = &request.resolution {
        object.insert("resolution".into(), json!(resolution));
    }
    let mut references = Vec::new();
    for (kind, inputs) in [
        ("image", &request.reference_images),
        ("video", &request.reference_videos),
        ("audio", &request.reference_audios),
    ] {
        for input in inputs {
            match input {
                MediaInput::Data { media_type, data } => references.push(json!({
                    "type": format!("{kind}_url"),
                    format!("{kind}_url"): { "url": data_url(media_type, data) },
                })),
                MediaInput::VideoId(_) => {
                    return Err(VideosDriverError(
                        "OpenRouter takes an earlier clip only as previous_video; pass the session file to edit it".into(),
                    ));
                }
            }
        }
    }
    if !references.is_empty() {
        object.insert("input_references".into(), Value::Array(references));
    }
    match &request.previous_video {
        Some(MediaInput::VideoId(id)) => {
            object.insert("previous_job_id".into(), json!(id));
            object.insert("task".into(), json!("extend"));
        }
        Some(MediaInput::Data { .. }) => {
            return Err(VideosDriverError(
                "OpenRouter continues only clips it made: pass the earlier clip's video_id as previous_video".into(),
            ));
        }
        None => {}
    }
    if let Some(id) = &request.safety_identifier {
        object.insert("user".into(), json!(id));
    }
    Ok(Value::Object(object))
}

#[derive(Deserialize)]
struct ApiJob {
    id: String,
    status: String,
    #[serde(default)]
    progress: Option<Value>,
    #[serde(default)]
    seconds: Option<Value>,
    #[serde(default)]
    size: Option<String>,
    #[serde(default)]
    error: Option<Value>,
    #[serde(default)]
    usage: Option<Value>,
}

fn number(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

fn decode_job(value: Value) -> Result<VideoJob, VideosDriverError> {
    let job: ApiJob = serde_json::from_value(value)
        .map_err(|error| VideosDriverError(format!("failed to decode video job: {error}")))?;
    check_job_id(&job.id)?;
    let status = match job.status.as_str() {
        "queued" | "pending" => VideoStatus::Queued,
        "in_progress" | "processing" | "running" => VideoStatus::InProgress,
        "completed" | "succeeded" => VideoStatus::Completed,
        _ => VideoStatus::Failed,
    };
    let error = match (&job.error, status) {
        (Some(Value::Object(error)), _) => Some(VideoJobError {
            code: error
                .get("code")
                .and_then(Value::as_str)
                .map(str::to_string),
            message: error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("video job failed")
                .to_string(),
            retryable: error.get("retryable").and_then(Value::as_bool),
        }),
        (Some(Value::String(message)), _) => Some(VideoJobError {
            code: None,
            message: message.clone(),
            retryable: None,
        }),
        (_, VideoStatus::Failed) => Some(VideoJobError {
            code: Some(job.status.clone()),
            message: format!("video job ended with status {}", job.status),
            retryable: None,
        }),
        _ => None,
    };
    let usage = job.usage.as_ref().map(|usage| VideoUsage {
        output_video_seconds: number(usage.get("output_video_seconds")).unwrap_or_default(),
        input_video_seconds: number(usage.get("input_video_seconds")).unwrap_or_default(),
        cost_usd: number(usage.get("cost")),
    });
    Ok(VideoJob {
        id: job.id,
        status,
        progress: number(job.progress.as_ref()).map(|p| p.clamp(0.0, 100.0) as u8),
        seconds: number(job.seconds.as_ref()),
        size: job.size,
        error,
        usage,
    })
}

fn status_error(status: u16, body: &[u8]) -> VideosDriverError {
    if (300..400).contains(&status) {
        return VideosDriverError(format!(
            "video API returned redirect {status}; redirects are not followed for video providers"
        ));
    }
    let body: String = String::from_utf8_lossy(body)
        .chars()
        .take(MAX_ERROR_BODY_CHARS)
        .collect();
    VideosDriverError(format!("video API returned {status}: {body}"))
}

/// Read a body, refusing more than `max_bytes`.
async fn collect(body: ImagesHttpBody, max_bytes: usize) -> Result<Vec<u8>, VideosDriverError> {
    match body {
        ImagesHttpBody::Full(bytes) if bytes.len() > max_bytes => Err(too_large(max_bytes)),
        ImagesHttpBody::Full(bytes) => Ok(bytes),
        ImagesHttpBody::Stream(mut stream) => {
            let mut bytes = Vec::new();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(VideosDriverError)?;
                if bytes.len() + chunk.len() > max_bytes {
                    return Err(too_large(max_bytes));
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(bytes)
        }
    }
}

fn too_large(max_bytes: usize) -> VideosDriverError {
    VideosDriverError(format!(
        "the video is larger than the {} MB limit",
        max_bytes / (1024 * 1024)
    ))
}

#[async_trait]
impl VideosDriver for VideosApiDriver {
    async fn submit(&self, request: VideoRequest) -> Result<VideoJob, VideosDriverError> {
        let body = serde_json::to_vec(&self.submit_body(&request)?).map_err(|error| {
            VideosDriverError(format!("failed to encode video request: {error}"))
        })?;
        let http = self.request("POST", "videos", Some(body), CALL_TIMEOUT_MS, false)?;
        decode_job(self.call_json(http).await?)
    }

    async fn get(&self, job_id: &str) -> Result<VideoJob, VideosDriverError> {
        let job_id = check_job_id(job_id)?;
        let http = self.request(
            "GET",
            &format!("videos/{job_id}"),
            None,
            CALL_TIMEOUT_MS,
            false,
        )?;
        decode_job(self.call_json(http).await?)
    }

    async fn download(&self, job_id: &str, max_bytes: usize) -> Result<Vec<u8>, VideosDriverError> {
        let job_id = check_job_id(job_id)?;
        // OpenRouter lists `unsigned_urls` on its own origin; the same
        // path is built here rather than following a URL from a response.
        let path = match self.dialect {
            Dialect::Meta => format!("videos/{job_id}/content"),
            Dialect::OpenRouter => format!("videos/{job_id}/content?index=0"),
        };
        let http = self.request("GET", &path, None, DOWNLOAD_TIMEOUT_MS, true)?;
        let response = self
            .transport
            .send(http)
            .await
            .map_err(|e| VideosDriverError(e.0))?;
        if !(200..300).contains(&response.status) {
            let body = collect(response.body, 64 * 1024).await.unwrap_or_default();
            return Err(status_error(response.status, &body));
        }
        collect(response.body, max_bytes).await
    }
}

#[cfg(test)]
#[path = "videos_tests.rs"]
mod tests;
