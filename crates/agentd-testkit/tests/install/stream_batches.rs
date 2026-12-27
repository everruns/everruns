//! The stream and its archive have their own pace: readers get a record
//! within a second or so, and the store gets one object for many.

use super::*;

/// The archive objects of the install's feed.
fn archives(dir: &std::path::Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .map(|entry| entry.unwrap().path())
        .map(|path| if path.is_dir() { archives(&path) } else { 1 })
        .sum()
}

#[tokio::test(flavor = "multi_thread")]
async fn readers_follow_the_stream_while_its_archive_waits() {
    use reqwest::Method;

    let (model_url, _) = model_api().await;
    let data = tempfile::tempdir().unwrap();
    let host = Arc::new(everruns_agentd::StandardHost::new());
    let mut served = start(config(data.path(), true, Auth::open()), host)
        .await
        .unwrap();
    let client = Client::new(&served, None);
    // No turn here makes one of the tapped events: a batch with event
    // pointers is archived at once.
    client
        .ready(
            Method::PUT,
            "/v1/namespaces/o1",
            json!({ "stream_events": ["agent.problem_reported"] }),
        )
        .await;
    client
        .ready(
            Method::PUT,
            "/v1/namespaces/o1/secrets/acme-key",
            json!({
                "value": "key",
                "bind": { "model": "Acme", "provider_type": "openai", "base_url": model_url, "api": "chat_completions" }
            }),
        )
        .await;
    client
        .ready(
            Method::PUT,
            "/v1/namespaces/o1/agents/helper",
            json!({
                "name": "helper",
                "instructions": "Answer.",
                "model": { "provider": "Acme", "model": "acme-large" }
            }),
        )
        .await;
    let created = client
        .ready(
            Method::POST,
            "/v1/namespaces/o1/sessions",
            json!({ "agent_id": "helper" }),
        )
        .await;
    let session = created["id"].as_str().unwrap().to_owned();

    const TURNS: usize = 8;
    let mut cursor = String::new();
    let mut seen = Vec::new();
    for turn in 0..TURNS {
        let (status, waited) = client
            .call(
                Method::POST,
                &format!("/v1/sessions/{session}/messages?wait=true"),
                Some(json!({ "text": "ping" })),
            )
            .await;
        assert_eq!(status, 200, "{waited}");
        assert_eq!(waited["status"], "completed", "{waited}");
        // Far below the archive's minute.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let mut usage = 0;
        while usage == 0 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "turn {turn}: its usage waits for the archive"
            );
            let (status, page) = client
                .call(
                    Method::GET,
                    &format!("/v1/stream?namespace=o1&wait=1&after={cursor}"),
                    None,
                )
                .await;
            assert_eq!(status, 200, "{page}");
            cursor = page["cursor"].as_str().unwrap().to_owned();
            for record in page["data"].as_array().unwrap() {
                usage += usize::from(record["type"] == "Usage");
                seen.push(record.clone());
            }
        }
        assert_eq!(usage, 1, "one model call per turn");
    }
    let objects = archives(&data.path().join("store/feed"));
    assert!(
        objects < TURNS,
        "{} records reached the reader and {objects} objects the store",
        seen.len()
    );

    // A stop loses nothing that was read, and the stream goes on from the
    // same cursor: records once each, in order.
    served.shutdown().await;
    drop(served);
    let host = Arc::new(everruns_agentd::StandardHost::new());
    let mut served = start(config(data.path(), true, Auth::open()), host)
        .await
        .unwrap();
    let client = Client::new(&served, None);
    let position = |record: &Value| {
        (
            record["incarnation"].as_u64().unwrap(),
            record["index"].as_u64().unwrap(),
            record["ordinal"].as_u64().unwrap(),
        )
    };
    let read = seen.iter().map(position).collect::<Vec<_>>();
    assert!(read.is_sorted(), "{read:?}");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut again = Vec::new();
    let mut from_start = String::new();
    while again.len() < read.len() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "read {} of {} records again",
            again.len(),
            read.len()
        );
        let (status, page) = client
            .call(
                Method::GET,
                &format!("/v1/stream?namespace=o1&wait=1&after={from_start}"),
                None,
            )
            .await;
        if status != 200 {
            tokio::time::sleep(Duration::from_millis(250)).await;
            continue;
        }
        from_start = page["cursor"].as_str().unwrap().to_owned();
        again.extend(page["data"].as_array().unwrap().iter().map(position));
    }
    assert_eq!(again[..read.len()], read[..]);
    served.shutdown().await;
}
