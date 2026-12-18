use super::*;

#[test]
fn finished_count_includes_failed_turns() {
    let mut view = json!({"turns_completed": 1});
    assert!(wait_complete(&view, 1).is_err());
    view["last_turn_succeeded"] = json!(false);
    assert!(wait_complete(&view, 1).is_err());
    view["last_turn_succeeded"] = json!(true);
    assert!(wait_complete(&view, 1).unwrap());
    assert!(!wait_complete(&view, 2).unwrap());
    assert!(wait_complete(&view, 0).is_err());
}

#[test]
fn steady_and_peak_do_not_drift_with_turn_duration() {
    let start = Instant::now();
    let pace = Pace {
        start,
        interval: 360.0,
        phase: 0.5,
    };
    assert_eq!(pace.deadline(2).duration_since(start).as_secs(), 360);
    assert_eq!(pace.deadline(12).duration_since(start).as_secs(), 3720);
    assert_eq!(pace.deadline(16).duration_since(start).as_secs(), 4200);
    assert_eq!(pace.due(2).duration_since(start).as_secs(), 180);
    assert_eq!(pace.due(11).duration_since(start).as_secs(), 3420);
    assert_eq!(pace.due(12).duration_since(start).as_secs(), 3660);
    assert_eq!(pace.due(16).duration_since(start).as_secs(), 4140);
}

#[test]
fn gaps_duplicates_and_lag_cannot_hide_behind_a_clean_connection() {
    let progress = Progress::default();
    let mut stream = Delivery::default();
    for (seq, lag) in [(1, 40), (2, 1500), (2, 42), (4, 10)] {
        stream.record(seq, lag, &progress);
    }
    let report = progress.delivery_report();
    assert_eq!(report["duplicates"], 1);
    assert_eq!(report["missing"], 1);
    assert_eq!(report["p99_ms"], 1500);
}

#[tokio::test]
async fn a_stream_changes_gateway_and_resumes_from_the_last_event() {
    use axum::{Router, http::Uri, routing::get};
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let app = Router::new()
        .route("/a/v1/sessions/s/sse", get(|| async {
            "event: connected\ndata: {\"sequence\":0}\n\nevent: turn.started\nid: event_1\ndata: {\"sequence\":1,\"id\":\"event_1\",\"ts\":\"2026-01-01T00:00:00Z\",\"text\":\"event:\"}\n\n"
        }))
        .route("/b/v1/sessions/s/sse", get(move |uri: Uri| async move {
            let _ = tx.send(uri);
            "event: disconnecting\ndata: {}\n\n"
        }));
    let server = tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    let client = client(&format!("http://{addr}/a,http://{addr}/b"), true, None);
    let progress = Arc::new(Progress::default());
    let task = follow(&client, "s", 1, progress.clone());
    let next = tokio::time::timeout(Duration::from_secs(4), rx.recv()).await;
    task.abort();
    server.abort();
    let url = next.expect("must change gateway").unwrap();
    assert_eq!(url.query(), Some("since_id=event_1"));
    assert_eq!(progress.streamed.load(Ordering::Relaxed), 1);
}

/// A poll the node holds past the client's timeout is a timeout (the
/// session polls again); a refused connection is not.
#[tokio::test]
async fn a_wait_past_the_client_timeout_is_not_yet_and_other_errors_are_errors() {
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = silent.local_addr().unwrap();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = silent.accept().await {
            held.push(socket); // accepted, never answered
        }
    });
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let slow = http
        .get(format!("http://{addr}/v1/sessions/s/wait?turns=1"))
        .timeout(Duration::from_millis(100))
        .send()
        .await
        .unwrap_err();
    assert!(is_timeout(&anyhow::Error::new(slow)));

    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gone = closed.local_addr().unwrap();
    drop(closed);
    let refused = http
        .get(format!("http://{gone}/"))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .unwrap_err();
    assert!(!is_timeout(&anyhow::Error::new(refused)));
}

#[test]
fn pilot_streams_sample_the_whole_mix() {
    for agent in ["sim", "mix"] {
        let plans = Plans::new(agent, scenario_list("mix")).unwrap();
        let all = (0..5000).map(|i| plans.get(i).1).collect::<HashSet<_>>();
        let sample = stream_sample(5000, 0.2);
        let selected = (0..5000).filter(|i| sample[*i]).collect::<Vec<_>>();
        assert_eq!(selected.len(), 1000);
        assert_eq!(
            selected
                .into_iter()
                .map(|i| plans.get(i).1)
                .collect::<HashSet<_>>(),
            all
        );
    }
}

#[test]
fn stream_diagnostics_do_not_echo_errors() {
    use reqwest::StatusCode;
    for (body, kind) in [
        ("unknown since_id private", "404_cursor"),
        ("no session private", "404_session"),
        ("session private not found", "404_placement"),
        ("private", "404"),
    ] {
        assert_eq!(stream_failure(&StatusCode::NOT_FOUND, body), kind);
    }
}
