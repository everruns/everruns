#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use everruns_contracts::images::{ImagesDriverError, ImagesHttpResponse};
use std::collections::VecDeque;
use std::sync::Mutex;

/// Records requests and answers each with the next canned response.
struct FakeTransport {
    seen: Mutex<Vec<ImagesHttpRequest>>,
    replies: Mutex<VecDeque<(u16, Vec<u8>)>>,
}

impl FakeTransport {
    fn new(replies: Vec<(u16, Vec<u8>)>) -> Arc<Self> {
        Arc::new(Self {
            seen: Mutex::new(Vec::new()),
            replies: Mutex::new(replies.into()),
        })
    }

    fn json(status: u16, body: Value) -> Arc<Self> {
        Self::new(vec![(status, serde_json::to_vec(&body).unwrap())])
    }

    fn last(&self) -> ImagesHttpRequest {
        self.seen.lock().unwrap().last().cloned().unwrap()
    }

    fn last_body(&self) -> Value {
        serde_json::from_slice(&self.last().body).unwrap()
    }
}

#[async_trait]
impl ImagesTransport for FakeTransport {
    async fn send(
        &self,
        request: ImagesHttpRequest,
    ) -> Result<ImagesHttpResponse, ImagesDriverError> {
        let stream = request.stream;
        self.seen.lock().unwrap().push(request);
        let (status, body) = self.replies.lock().unwrap().pop_front().unwrap();
        let body = if stream {
            let (a, b) = body.split_at(body.len() / 2);
            let chunks = vec![Ok(a.to_vec()), Ok(b.to_vec())];
            ImagesHttpBody::Stream(futures::stream::iter(chunks).boxed())
        } else {
            ImagesHttpBody::Full(body)
        };
        Ok(ImagesHttpResponse { status, body })
    }
}

fn driver(transport: Arc<FakeTransport>, provider: &str) -> VideosApiDriver {
    VideosApiDriver::new(transport, provider, "sk-test", None).unwrap()
}

fn png() -> MediaInput {
    MediaInput::Data {
        media_type: "image/png".into(),
        data: vec![1, 2, 3],
    }
}

fn queued(id: &str) -> Value {
    json!({"id": id, "status": "queued", "progress": 0, "size": "1280x720", "seconds": "4"})
}

#[test]
fn only_meta_and_openrouter_have_a_video_api() {
    let transport = FakeTransport::new(vec![]);
    assert!(VideosApiDriver::new(transport.clone(), "openai", "k", None).is_none());
    assert!(VideosApiDriver::new(transport.clone(), "meta", "k", None).is_some());
    assert!(VideosApiDriver::new(transport, "openrouter", "k", None).is_some());
}

#[test]
fn debug_hides_the_key() {
    let driver = driver(FakeTransport::new(vec![]), "meta");
    assert!(!format!("{driver:?}").contains("sk-test"));
    let input = MediaInput::Data {
        media_type: "video/mp4".into(),
        data: vec![9; 10],
    };
    assert_eq!(
        format!("{input:?}"),
        "Data { media_type: \"video/mp4\", bytes: 10 }"
    );
}

#[tokio::test]
async fn meta_submit_uses_meta_field_names() {
    let transport = FakeTransport::json(200, queued("video_abc"));
    let job = driver(transport.clone(), "meta")
        .submit(VideoRequest {
            model: "muse-video-2.0".into(),
            prompt: "A cat in the rain, @Image1".into(),
            duration_secs: Some(8),
            ratio: Some("9:16".into()),
            reference_images: vec![png()],
            previous_video: Some(MediaInput::VideoId("video_prev".into())),
            safety_identifier: Some("user-hash".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(job.id, "video_abc");
    assert_eq!(job.status, VideoStatus::Queued);
    assert_eq!(job.seconds, Some(4.0));
    assert_eq!(job.progress, Some(0));

    let request = transport.last();
    assert_eq!(request.method, "POST");
    assert_eq!(request.url, "https://api.meta.ai/v1/videos");
    assert!(
        request
            .headers
            .contains(&("authorization".into(), "Bearer sk-test".into()))
    );
    let body = transport.last_body();
    assert_eq!(body["model"], "muse-video-2.0");
    assert_eq!(body["duration"], 8);
    assert_eq!(body["ratio"], "9:16");
    assert_eq!(
        body["reference_images"][0]["image_url"],
        "data:image/png;base64,AQID"
    );
    assert_eq!(body["previous_video"], json!({"video_id": "video_prev"}));
    assert_eq!(body["safety_identifier"], "user-hash");
    assert!(body.get("aspect_ratio").is_none());
}

#[tokio::test]
async fn openrouter_submit_uses_openrouter_field_names() {
    let transport = FakeTransport::json(
        200,
        json!({"id": "gen-vid-1", "status": "pending", "polling_url": "https://openrouter.ai/api/v1/videos/gen-vid-1"}),
    );
    let job = driver(transport.clone(), "openrouter")
        .submit(VideoRequest {
            model: "meta/muse-video-2".into(),
            prompt: "Continue".into(),
            ratio: Some("16:9".into()),
            reference_images: vec![png()],
            previous_video: Some(MediaInput::VideoId("gen-vid-0".into())),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(job.status, VideoStatus::Queued);
    assert_eq!(transport.last().url, "https://openrouter.ai/api/v1/videos");
    let body = transport.last_body();
    assert_eq!(body["aspect_ratio"], "16:9");
    assert_eq!(body["input_references"][0]["type"], "image_url");
    assert_eq!(
        body["input_references"][0]["image_url"]["url"],
        "data:image/png;base64,AQID"
    );
    assert_eq!(body["previous_job_id"], "gen-vid-0");
    assert_eq!(body["task"], "extend");
    assert!(body.get("ratio").is_none());
}

#[tokio::test]
async fn openrouter_refuses_inputs_it_cannot_take() {
    let transport = FakeTransport::new(vec![]);
    let driver = driver(transport.clone(), "openrouter");
    let error = driver
        .submit(VideoRequest {
            model: "meta/muse-video-2".into(),
            previous_video: Some(MediaInput::Data {
                media_type: "video/mp4".into(),
                data: vec![0],
            }),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(error.0.contains("previous_video"), "{error}");
    let error = driver
        .submit(VideoRequest {
            model: "meta/muse-video-2".into(),
            reference_videos: vec![MediaInput::VideoId("gen-vid-0".into())],
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(error.0.contains("session file"), "{error}");
    assert!(transport.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn get_decodes_completed_jobs_with_usage() {
    let transport = FakeTransport::json(
        200,
        json!({
            "id": "video_abc", "status": "completed", "seconds": "4", "size": "1280x720",
            "usage": {"output_video_seconds": 4, "input_video_seconds": 4, "input_images": 1}
        }),
    );
    let job = driver(transport.clone(), "meta")
        .get("video_abc")
        .await
        .unwrap();
    assert_eq!(transport.last().method, "GET");
    assert_eq!(
        transport.last().url,
        "https://api.meta.ai/v1/videos/video_abc"
    );
    assert!(transport.last().body.is_empty());
    assert_eq!(job.status, VideoStatus::Completed);
    let usage = job.usage.unwrap();
    assert_eq!(usage.output_video_seconds, 4.0);
    assert_eq!(usage.input_video_seconds, 4.0);
    assert_eq!(usage.cost_usd, None);
}

#[tokio::test]
async fn openrouter_usage_carries_cost() {
    let transport = FakeTransport::json(
        200,
        json!({"id": "gen-vid-1", "status": "completed", "usage": {"cost": 0.32, "is_byok": false}}),
    );
    let job = driver(transport, "openrouter")
        .get("gen-vid-1")
        .await
        .unwrap();
    assert_eq!(job.usage.unwrap().cost_usd, Some(0.32));
}

#[tokio::test]
async fn failed_jobs_carry_the_provider_error() {
    let transport = FakeTransport::json(
        200,
        json!({
            "id": "video_bad", "status": "failed",
            "error": {"code": "content_policy_violation", "message": "blocked", "retryable": false}
        }),
    );
    let job = driver(transport, "meta").get("video_bad").await.unwrap();
    assert_eq!(job.status, VideoStatus::Failed);
    let error = job.error.unwrap();
    assert_eq!(error.code.as_deref(), Some("content_policy_violation"));
    assert_eq!(error.message, "blocked");
    assert_eq!(error.retryable, Some(false));

    let transport = FakeTransport::json(200, json!({"id": "gen-vid-2", "status": "expired"}));
    let job = driver(transport, "openrouter")
        .get("gen-vid-2")
        .await
        .unwrap();
    assert_eq!(job.status, VideoStatus::Failed);
    assert_eq!(job.error.unwrap().code.as_deref(), Some("expired"));
}

#[tokio::test]
async fn job_ids_are_checked_before_they_reach_a_url() {
    let transport = FakeTransport::new(vec![]);
    let driver = driver(transport.clone(), "meta");
    for bad in ["", "../admin", "a/b", "id?x=1", &"x".repeat(129)] {
        assert!(driver.get(bad).await.is_err(), "{bad}");
        assert!(driver.download(bad, 10).await.is_err(), "{bad}");
    }
    assert!(transport.seen.lock().unwrap().is_empty());

    // A response naming a hostile id is refused too.
    let transport = FakeTransport::json(200, json!({"id": "../x", "status": "queued"}));
    let error = driver_with(transport).get("video_ok").await.unwrap_err();
    assert!(error.0.contains("invalid video job id"));
}

fn driver_with(transport: Arc<FakeTransport>) -> VideosApiDriver {
    driver(transport, "meta")
}

#[tokio::test]
async fn download_builds_the_content_path_and_caps_size() {
    let clip = vec![7u8; 1000];
    let transport = FakeTransport::new(vec![(200, clip.clone())]);
    let bytes = driver(transport.clone(), "meta")
        .download("video_abc", 1000)
        .await
        .unwrap();
    assert_eq!(bytes, clip);
    let request = transport.last();
    assert_eq!(
        request.url,
        "https://api.meta.ai/v1/videos/video_abc/content"
    );
    assert!(request.stream);

    let transport = FakeTransport::new(vec![(200, clip.clone())]);
    driver(transport.clone(), "openrouter")
        .download("gen-vid-1", 1000)
        .await
        .unwrap();
    assert_eq!(
        transport.last().url,
        "https://openrouter.ai/api/v1/videos/gen-vid-1/content?index=0"
    );

    let transport = FakeTransport::new(vec![(200, clip)]);
    let error = driver(transport, "meta")
        .download("video_abc", 999)
        .await
        .unwrap_err();
    assert!(error.0.contains("limit"), "{error}");
}

#[tokio::test]
async fn errors_are_reported_and_capped() {
    let transport = FakeTransport::json(
        400,
        json!({"error": {"message": "`duration` must be at most 30; you asked for 31."}}),
    );
    let error = driver(transport, "meta")
        .submit(VideoRequest {
            model: "muse-video-2.0".into(),
            duration_secs: Some(31),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(
        error.0.contains("400") && error.0.contains("at most 30"),
        "{error}"
    );

    let transport = FakeTransport::new(vec![(500, vec![b'x'; 10_000])]);
    let error = driver(transport, "meta")
        .get("video_abc")
        .await
        .unwrap_err();
    assert!(error.0.len() < 2200);

    let transport = FakeTransport::new(vec![(302, Vec::new())]);
    let error = driver(transport, "meta")
        .download("video_abc", 10)
        .await
        .unwrap_err();
    assert!(error.0.contains("redirect"), "{error}");
}

#[test]
fn custom_base_urls_are_normalized() {
    let transport = FakeTransport::new(vec![]);
    let driver = VideosApiDriver::new(
        transport,
        "meta",
        "k",
        Some("https://proxy.example/v1/videos/".into()),
    )
    .unwrap();
    assert_eq!(driver.base_url, "https://proxy.example/v1");
}
