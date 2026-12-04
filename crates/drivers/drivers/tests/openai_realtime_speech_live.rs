//! Opt-in provider check for cascaded OpenAI speech. The fake socket tests
//! cover event handling; this verifies the current Realtime endpoint accepts
//! the request and returns playable PCM. No audio or credential is retained.
//!
//! Run with `EVERRUNS_OPENAI_SPEECH_LIVE=1` and `OPENAI_API_KEY` set.

use std::time::Duration;

use everruns_contracts::runtime_provider::{BearerAuth, ProviderEndpoint};
use everruns_contracts::voice::{SpeechDriver, SpeechRequest};
use everruns_drivers::openai::OpenAISpeechDriver;

#[tokio::test]
async fn realtime_speech_returns_pcm_from_openai() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var("EVERRUNS_OPENAI_SPEECH_LIVE").as_deref() != Ok("1") {
        return Ok(());
    }
    let key = std::env::var("OPENAI_API_KEY")?;
    let endpoint = ProviderEndpoint::from_parts("https://api.openai.com/v1", BearerAuth::new(key));
    let request = SpeechRequest {
        model: "gpt-realtime-2.1-mini".into(),
        voice: "coral".into(),
        text: "Hello.".into(),
        instructions: None,
        safety_identifier: None,
    };
    let bytes = tokio::time::timeout(Duration::from_secs(75), async {
        let mut stream = OpenAISpeechDriver::new()
            .synthesize(&endpoint, &request)
            .await?;
        let mut bytes = 0;
        while let Some(frame) = stream.recv().await {
            let frame = frame?;
            assert_eq!(frame.len() % 2, 0, "PCM frames must contain whole samples");
            bytes += frame.len();
        }
        Ok::<_, Box<dyn std::error::Error>>(bytes)
    })
    .await??;
    assert!(bytes > 0, "OpenAI returned no speech audio");
    Ok(())
}
