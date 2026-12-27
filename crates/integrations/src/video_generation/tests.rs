//! `video_generation` capability and `generate_video` tests. Provider
//! replies replay the shapes probed live on Meta and OpenRouter on
//! 2026-12-18.

use super::capability::parse_config;
use super::tools::{
    GenerateVideoArgs, api_model_id, build_request, clip_cost, resolve_video_model, safe_file_stem,
};
use super::*;
use async_trait::async_trait;
use base64::Engine;
use everruns_contracts::error::Result;
use everruns_contracts::runtime::background::{
    BackgroundEventSink, BackgroundExecutableTool, BackgroundProgress,
};
use everruns_contracts::runtime::capabilities::Capability;
use everruns_contracts::runtime::connection_services::{
    ProviderCredentialStore, ProviderCredentials,
};
use everruns_contracts::runtime::session_files::SessionFileSystem;
use everruns_contracts::runtime::tool_context::ToolContext;
use everruns_contracts::runtime::tools::{Tool, ToolExecutionResult};
use everruns_contracts::runtime::{
    EgressRequest, EgressResponse, EgressResult, EgressService, EgressStreamResponse,
};
use everruns_contracts::typed_id::SessionId;
use everruns_contracts::videos::{MediaInput, VideoJob, VideoStatus, VideoUsage};
use everruns_core::host::InMemorySessionFileStore;
use futures::StreamExt;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Providers(Vec<&'static str>);

#[async_trait]
impl ProviderCredentialStore for Providers {
    async fn get_default_provider_credentials(
        &self,
        provider_type: &str,
    ) -> Result<Option<ProviderCredentials>> {
        Ok(self
            .0
            .contains(&provider_type)
            .then(|| ProviderCredentials {
                api_key: format!("key-{provider_type}"),
                base_url: None,
            }))
    }
}

/// Plays canned replies in order and records each request.
#[derive(Default)]
struct ScriptedEgress {
    replies: Mutex<VecDeque<(u16, Vec<u8>)>>,
    seen: Mutex<Vec<EgressRequest>>,
}

impl ScriptedEgress {
    fn new(replies: Vec<(u16, Vec<u8>)>) -> Arc<Self> {
        Arc::new(Self {
            replies: Mutex::new(replies.into()),
            seen: Mutex::new(Vec::new()),
        })
    }

    fn next(&self, request: EgressRequest) -> (u16, Vec<u8>) {
        assert!(request.dns_pinning_required, "video calls must pin DNS");
        self.seen.lock().unwrap().push(request);
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected request")
    }

    fn requests(&self) -> Vec<(String, String)> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .map(|request| (request.method.to_string(), request.url.clone()))
            .collect()
    }
}

#[async_trait]
impl EgressService for ScriptedEgress {
    async fn send(&self, request: EgressRequest) -> EgressResult<EgressResponse> {
        let (status, body) = self.next(request);
        Ok(EgressResponse {
            status,
            headers: Default::default(),
            body,
        })
    }

    async fn send_stream(&self, request: EgressRequest) -> EgressResult<EgressStreamResponse> {
        let (status, body) = self.next(request);
        Ok(EgressStreamResponse {
            status,
            headers: Default::default(),
            body: futures::stream::iter(vec![Ok(body)]).boxed(),
        })
    }
}

fn json_reply(value: Value) -> (u16, Vec<u8>) {
    (200, serde_json::to_vec(&value).unwrap())
}

const CLIP: &[u8] = b"\x00\x00\x00\x18ftypmp42fake-mp4";

fn context(
    providers: Vec<&'static str>,
    egress: Arc<ScriptedEgress>,
) -> (ToolContext, Arc<InMemorySessionFileStore>) {
    let files = Arc::new(InMemorySessionFileStore::new());
    let context = ToolContext::with_file_store(SessionId::new(), files.clone())
        .with_provider_credential_store(Arc::new(Providers(providers)))
        .with_egress_service(egress);
    (context, files)
}

fn tool() -> GenerateVideoTool {
    GenerateVideoTool::new(json!({})).with_poll(Duration::from_millis(1))
}

fn ok_result(result: ToolExecutionResult) -> Value {
    match result {
        ToolExecutionResult::Success(value) => value,
        other => panic!("expected success, got {other:?}"),
    }
}

fn error_text(result: ToolExecutionResult) -> String {
    match result {
        ToolExecutionResult::ToolError(message) => message,
        other => panic!("expected a tool error, got {other:?}"),
    }
}

#[tokio::test]
async fn renders_on_meta_and_saves_the_clip() {
    let egress = ScriptedEgress::new(vec![
        json_reply(
            json!({"type": "video", "id": "video_abc", "status": "queued", "progress": 0, "size": "1280x720", "seconds": "4"}),
        ),
        json_reply(json!({"id": "video_abc", "status": "in_progress", "progress": 40})),
        json_reply(json!({
            "id": "video_abc", "status": "completed", "progress": 100, "size": "1280x720", "seconds": "4",
            "usage": {"output_video_seconds": 4, "input_video_seconds": 0, "input_images": 0}
        })),
        (200, CLIP.to_vec()),
    ]);
    let (ctx, files) = context(vec!["meta", "openrouter"], egress.clone());
    let result = ok_result(
        tool()
            .execute_with_context(
                json!({"prompt": "A lighthouse at dusk", "duration": 4, "filename_prefix": "shot-01"}),
                &ctx,
            )
            .await,
    );
    assert_eq!(result["status"], "completed");
    assert_eq!(result["video_id"], "video_abc");
    assert_eq!(
        result["session_file"],
        "/workspace/.outputs/videos/shot-01.mp4"
    );
    assert_eq!(result["media_type"], "video/mp4");
    assert_eq!(result["provider"], "meta");
    assert_eq!(result["model"], "muse-video-2.0");
    assert_eq!(result["cost_usd"], 0.32);
    assert_eq!(result["count"], 1);

    let saved = files
        .read_file(ctx.session_id, "/.outputs/videos/shot-01.mp4")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.encoding, "base64");
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(saved.content.unwrap())
            .unwrap(),
        CLIP
    );

    assert_eq!(
        egress.requests(),
        vec![
            ("POST".into(), "https://api.meta.ai/v1/videos".into()),
            (
                "GET".into(),
                "https://api.meta.ai/v1/videos/video_abc".into()
            ),
            (
                "GET".into(),
                "https://api.meta.ai/v1/videos/video_abc".into()
            ),
            (
                "GET".into(),
                "https://api.meta.ai/v1/videos/video_abc/content".into()
            ),
        ]
    );
    let submitted: Value = serde_json::from_slice(&egress.seen.lock().unwrap()[0].body).unwrap();
    assert_eq!(submitted["model"], "muse-video-2.0");
    assert_eq!(submitted["duration"], 4);
    assert!(submitted.get("ratio").is_none());
}

#[tokio::test]
async fn continues_a_clip_with_session_references_on_meta() {
    let egress = ScriptedEgress::new(vec![
        json_reply(
            json!({"id": "video_next", "status": "completed", "seconds": "4",
            "usage": {"output_video_seconds": 4, "input_video_seconds": 4}}),
        ),
        (200, CLIP.to_vec()),
    ]);
    let (ctx, files) = context(vec!["meta"], egress.clone());
    files
        .write_file(ctx.session_id, "/sheets/cat.png", "iVBORw0KGgo=", "base64")
        .await
        .unwrap();
    let result = ok_result(
        tool()
            .execute_with_context(
                json!({
                    "prompt": "Continue. Inspector Whiskers from @Image1 lights a match.",
                    "previous_video": "video_prev",
                    "reference_images": ["/workspace/sheets/cat.png"],
                    "ratio": "9:16"
                }),
                &ctx,
            )
            .await,
    );
    // Four seconds out plus four seconds of the earlier clip in.
    assert_eq!(result["cost_usd"], 0.64);
    assert_eq!(result["previous_video"], "video_prev");
    assert_eq!(
        result["session_file"],
        "/workspace/.outputs/videos/video_next.mp4"
    );

    let submitted: Value = serde_json::from_slice(&egress.seen.lock().unwrap()[0].body).unwrap();
    assert_eq!(
        submitted["previous_video"],
        json!({"video_id": "video_prev"})
    );
    assert_eq!(submitted["ratio"], "9:16");
    assert!(
        submitted["reference_images"][0]["image_url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );
}

#[tokio::test]
async fn openrouter_serves_when_meta_is_missing() {
    let egress = ScriptedEgress::new(vec![
        json_reply(
            json!({"id": "gen-vid-1", "status": "pending", "polling_url": "https://openrouter.ai/api/v1/videos/gen-vid-1"}),
        ),
        json_reply(
            json!({"id": "gen-vid-1", "status": "completed", "usage": {"cost": 0.32, "is_byok": false},
            "unsigned_urls": ["https://openrouter.ai/api/v1/videos/gen-vid-1/content?index=0"]}),
        ),
        (200, CLIP.to_vec()),
    ]);
    let (ctx, _) = context(vec!["openrouter"], egress.clone());
    let result = ok_result(
        tool()
            .execute_with_context(json!({"prompt": "Rain on a window"}), &ctx)
            .await,
    );
    assert_eq!(result["provider"], "openrouter");
    assert_eq!(result["model"], "meta/muse-video-2");
    assert_eq!(result["cost_usd"], 0.32);
    let requests = egress.requests();
    assert_eq!(requests[0].1, "https://openrouter.ai/api/v1/videos");
    assert_eq!(
        requests[2].1,
        "https://openrouter.ai/api/v1/videos/gen-vid-1/content?index=0"
    );
}

#[tokio::test]
async fn a_slow_render_hands_back_its_job_id_and_is_collected_later() {
    // Still rendering when the wait runs out: no download, the id comes back.
    let tool = tool();
    let egress = ScriptedEgress::new(vec![json_reply(
        json!({"id": "video_slow", "status": "queued", "progress": 0}),
    )]);
    let (ctx, _) = context(vec!["meta"], egress.clone());
    let cancel = tokio_util::sync::CancellationToken::new();
    cancel.cancel();
    let mut cancelled = ctx.clone();
    cancelled.cancellation = Some(cancel);
    let message = error_text(
        tool.execute_with_context(json!({"prompt": "A long take"}), &cancelled)
            .await,
    );
    assert!(
        message.contains("video_slow") && message.contains("job_id"),
        "{message}"
    );

    // Collect it with job_id alone: one GET, then the download.
    let egress = ScriptedEgress::new(vec![
        json_reply(json!({"id": "video_slow", "status": "completed", "seconds": 10})),
        (200, CLIP.to_vec()),
    ]);
    let (ctx, _) = context(vec!["meta", "openrouter"], egress.clone());
    let result = ok_result(
        tool.execute_with_context(json!({"job_id": "video_slow"}), &ctx)
            .await,
    );
    assert_eq!(result["video_id"], "video_slow");
    assert_eq!(result["prompt"], Value::Null);
    assert_eq!(result["cost_usd"], 0.8);
    assert_eq!(egress.requests()[0].0, "GET");

    // job_id with a prompt would pay twice: refused before any request.
    let egress = ScriptedEgress::new(vec![]);
    let (ctx, _) = context(vec!["meta"], egress.clone());
    let message = error_text(
        tool.execute_with_context(json!({"job_id": "video_slow", "prompt": "again"}), &ctx)
            .await,
    );
    assert!(message.contains("job_id alone"), "{message}");
    assert!(egress.requests().is_empty());
}

#[tokio::test]
async fn blocked_clips_say_why() {
    let egress = ScriptedEgress::new(vec![json_reply(json!({
        "id": "video_bad", "status": "failed",
        "error": {"code": "content_policy_violation", "message": "The request was blocked", "retryable": false}
    }))]);
    let (ctx, _) = context(vec!["meta"], egress);
    let message = error_text(
        tool()
            .execute_with_context(json!({"prompt": "something"}), &ctx)
            .await,
    );
    assert!(message.contains("content_policy_violation"), "{message}");
    assert!(message.contains("Rephrase"), "{message}");
}

#[tokio::test]
async fn bad_arguments_fail_before_any_request() {
    let egress = ScriptedEgress::new(vec![]);
    let (ctx, _) = context(vec!["meta"], egress.clone());
    for (args, expected) in [
        (json!({}), "prompt is required"),
        (json!({"prompt": "x", "duration": 31}), "between 4 and 30"),
        (
            json!({"prompt": "x", "ratio": "2:1"}),
            "ratio must be one of",
        ),
        (
            json!({"prompt": "x", "reference_images": ["/a.gif"]}),
            "Unsupported image",
        ),
        (
            json!({"prompt": "x", "reference_videos": ["/missing.mp4"]}),
            "not found",
        ),
        (
            json!({"prompt": "x", "reference_audios": vec!["/a.mp3"; 6]}),
            "at most 5",
        ),
    ] {
        let message = error_text(tool().execute_with_context(args.clone(), &ctx).await);
        assert!(message.contains(expected), "{args}: {message}");
    }
    let message = error_text(
        tool()
            .execute_with_context(json!({"prompt": "x", "seed": 1}), &ctx)
            .await,
    );
    assert!(message.contains("Invalid arguments"), "{message}");
    assert!(egress.requests().is_empty());
}

#[tokio::test]
async fn openrouter_continues_only_its_own_clips() {
    let egress = ScriptedEgress::new(vec![]);
    let (ctx, files) = context(vec!["openrouter"], egress.clone());
    files
        .write_file(ctx.session_id, "/clip.mp4", "AAAA", "base64")
        .await
        .unwrap();
    let message = error_text(
        tool()
            .execute_with_context(
                json!({"prompt": "go on", "previous_video": "/workspace/clip.mp4"}),
                &ctx,
            )
            .await,
    );
    assert!(message.contains("video_id"), "{message}");
    assert!(egress.requests().is_empty());
}

#[tokio::test]
async fn no_provider_explains_what_to_add() {
    let (ctx, _) = context(vec!["openai"], ScriptedEgress::new(vec![]));
    let message = error_text(
        tool()
            .execute_with_context(json!({"prompt": "x"}), &ctx)
            .await,
    );
    assert!(message.contains("Meta provider"), "{message}");
}

#[tokio::test]
async fn job_ids_pick_the_account_that_made_them() {
    let config = parse_config(&json!({})).unwrap();
    let (ctx, _) = context(vec!["meta", "openrouter"], ScriptedEgress::new(vec![]));
    let pick = |job: Option<&'static str>| {
        let ctx = ctx.clone();
        let config = config.clone();
        async move {
            resolve_video_model(&ctx, None, &config, job)
                .await
                .ok()
                .unwrap()
                .provider_type
        }
    };
    assert_eq!(pick(None).await, "meta");
    assert_eq!(pick(Some("video_1")).await, "meta");
    assert_eq!(pick(Some("gen-vid-1")).await, "openrouter");
    assert_eq!(
        api_model_id("openrouter", "muse-video-2.0"),
        "meta/muse-video-2"
    );
    assert_eq!(api_model_id("meta", "muse-video-2.0"), "muse-video-2.0");
}

#[derive(Default)]
struct RecordingSink {
    statuses: Mutex<Vec<String>>,
}

#[async_trait]
impl BackgroundEventSink for RecordingSink {
    async fn status(&self, message: &str) -> Result<()> {
        self.statuses.lock().unwrap().push(message.to_string());
        Ok(())
    }

    async fn output(&self, _stream: &str, _delta: &str) -> Result<()> {
        Ok(())
    }

    async fn progress(&self, _progress: BackgroundProgress) -> Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn runs_detached_through_spawn_background() {
    let tool = tool();
    assert_eq!(tool.hints().supports_background, Some(true));
    assert!(tool.as_background_executable().is_some());

    let egress = ScriptedEgress::new(vec![
        json_reply(json!({"id": "video_bg", "status": "queued"})),
        json_reply(json!({"id": "video_bg", "status": "completed", "seconds": 4})),
        (200, CLIP.to_vec()),
    ]);
    let (ctx, _) = context(vec!["meta"], egress);
    let sink = Arc::new(RecordingSink::default());
    let outcome = tool
        .execute_background(json!({"prompt": "Waves"}), ctx, sink.clone())
        .await
        .unwrap();
    assert_eq!(
        outcome.summary,
        "Saved /workspace/.outputs/videos/video_bg.mp4"
    );
    assert_eq!(outcome.result["video_id"], "video_bg");
    assert!(
        sink.statuses
            .lock()
            .unwrap()
            .iter()
            .any(|status| status.contains("video_bg"))
    );
}

#[tokio::test]
async fn image_tools_run_detached_too() {
    use crate::image_generation::{EditImageTool, ImageGenerationCapability};
    let capability = ImageGenerationCapability::new();
    for tool in capability.tools() {
        assert_eq!(
            tool.hints().supports_background,
            Some(true),
            "{}",
            tool.name()
        );
        assert!(tool.as_background_executable().is_some(), "{}", tool.name());
    }
    // A failure stays a failure in the background.
    let (ctx, _) = context(vec![], ScriptedEgress::new(vec![]));
    let error = capability.tools()[0]
        .as_background_executable()
        .unwrap()
        .execute_background(
            json!({"prompt": "x"}),
            ctx,
            Arc::new(RecordingSink::default()),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, ToolExecutionResult::ToolError(_)));
    let _ = std::any::type_name::<EditImageTool>();
}

#[test]
fn costs_prefer_the_provider_charge() {
    let job = |usage: Option<VideoUsage>, seconds: Option<f64>| VideoJob {
        id: "video_x".into(),
        status: VideoStatus::Completed,
        progress: None,
        seconds,
        size: None,
        error: None,
        usage,
    };
    assert_eq!(
        clip_cost(&job(
            Some(VideoUsage {
                output_video_seconds: 10.0,
                input_video_seconds: 0.0,
                cost_usd: Some(0.5)
            }),
            None
        )),
        Some(0.5)
    );
    assert_eq!(clip_cost(&job(None, Some(10.0))), Some(0.8));
    assert_eq!(clip_cost(&job(None, None)), None);
}

#[test]
fn file_names_stay_in_their_folder() {
    assert_eq!(safe_file_stem("shot-01"), "shot-01");
    assert_eq!(safe_file_stem("shot-01.mp4"), "shot-01");
    assert_eq!(safe_file_stem("../../etc/passwd"), "-..-etc-passwd");
    assert_eq!(safe_file_stem("..."), "video");
    assert_eq!(safe_file_stem(""), "video");
}

#[tokio::test]
async fn video_ids_are_not_read_as_paths() {
    let config = parse_config(&json!({"default_ratio": "1:1", "default_duration": 6})).unwrap();
    let (ctx, _) = context(vec!["meta"], ScriptedEgress::new(vec![]));
    let resolved = resolve_video_model(&ctx, None, &config, None)
        .await
        .ok()
        .unwrap();
    let args: GenerateVideoArgs = serde_json::from_value(json!({
        "prompt": "Restyle @Video1",
        "reference_videos": ["video_123"]
    }))
    .unwrap();
    let request = build_request(&ctx, &args, &config, &resolved)
        .await
        .ok()
        .unwrap();
    assert_eq!(
        request.reference_videos,
        vec![MediaInput::VideoId("video_123".into())]
    );
    assert_eq!(request.ratio.as_deref(), Some("1:1"));
    assert_eq!(request.duration_secs, Some(6));
}

#[test]
fn config_is_checked() {
    let capability = VideoGenerationCapability::new();
    assert!(capability.validate_config(&json!({})).is_ok());
    assert!(capability.validate_config(&Value::Null).is_ok());
    assert!(
        capability
            .validate_config(
                &json!({"model": "", "default_ratio": "21:9", "default_duration": 30, "unknown": 1})
            )
            .is_ok()
    );
    assert!(
        capability
            .validate_config(&json!({"default_ratio": "2:1"}))
            .is_err()
    );
    assert!(
        capability
            .validate_config(&json!({"default_duration": 3}))
            .is_err()
    );
    assert_eq!(
        parse_config(&json!({})).unwrap().model(),
        DEFAULT_VIDEO_MODEL
    );
}

#[tokio::test]
async fn ships_its_skill_and_a_short_prompt() {
    let capability = VideoGenerationCapability::new();
    assert_eq!(capability.dependencies(), vec!["skills"]);
    let skills = capability.contribute_skills();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].name, "video-generation");
    for needle in [
        "previous_video",
        "job_id",
        "ffmpeg",
        "keep_file",
        "@Image1",
        "dev.meta.ai",
    ] {
        assert!(
            skills[0].instructions.contains(needle),
            "skill misses {needle}"
        );
    }
    let ctx = everruns_contracts::runtime::capabilities::SystemPromptContext::without_file_store(
        SessionId::new(),
    );
    let prompt = capability
        .system_prompt_contribution(&ctx, &Value::Null)
        .await
        .unwrap();
    assert!(prompt.len() <= 600, "prompt is {} bytes", prompt.len());
    let names: Vec<String> = capability
        .tools()
        .iter()
        .map(|t| t.name().to_string())
        .collect();
    assert_eq!(names, vec!["generate_video"]);
}
