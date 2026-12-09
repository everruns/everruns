use super::*;
use serde_json::json;
fn row(sequence: i32, bytes: usize) -> Value {
    json!({"id":format!("event-{sequence}"),"sequence":sequence,"event_type":"llm.generation","ts":"2026-12-08T00:00:00Z","context":{},"data":{"output":"x".repeat(bytes)}})
}
#[tokio::test]
async fn a_seventeen_mib_event_keeps_its_complete_payload_through_spooled_http_read() {
    let event = row(1, 17 << 20);
    let size = serde_json::to_vec(&event).unwrap().len();
    let body = serde_json::to_string(&json!({"events":[event],"more":false})).unwrap();
    let response = reqwest::Response::from(
        axum::http::Response::builder()
            .header("content-length", body.len().to_string())
            .header("x-everruns-feed-max-row-bytes", size.to_string())
            .body(body)
            .unwrap(),
    );
    let slots = Arc::new(tokio::sync::Semaphore::new(2));
    let page = read_with_slots(response, slots.clone()).await.unwrap();
    assert_eq!(
        page["events"][0]["data"]["output"].as_str().unwrap().len(),
        17 << 20
    );
    assert_eq!(page["more"], false);
    assert_eq!(slots.available_permits(), 2);
}
#[test]
fn oversized_multirow_pages_are_refused_before_the_second_payload_is_decoded() {
    let first = serde_json::to_string(&row(1, SESSION_EVENTS_MAX_BYTES + 1)).unwrap();
    // Invalid JSON after the second element starts proves that no attempt
    // is made to materialize or parse that payload after a jumbo first row.
    let body = format!("{{\"events\":[{first}, {{not-json]}}");
    let error = decode(body.as_bytes(), None).unwrap_err().to_string();
    assert!(error.contains("row/byte shape"), "{error}");
    let rows = json!({"events":[row(1,3<<20),row(2,3<<20)],"more":false});
    assert!(
        decode(serde_json::to_vec(&rows).unwrap().as_slice(), None)
            .unwrap_err()
            .to_string()
            .contains("byte shape")
    );
}
#[test]
fn manifest_row_bounds_and_trailing_bytes_are_checked() {
    let body = serde_json::to_vec(&json!({"events":[row(1,100)],"more":false})).unwrap();
    assert!(
        decode(body.as_slice(), Some(10))
            .unwrap_err()
            .to_string()
            .contains("manifest")
    );
    let mut trailing = body;
    trailing.extend_from_slice(b" false");
    assert!(decode(trailing.as_slice(), None).is_err());
    assert!(decode(b"{\"events\":[],\"events\":[]}".as_slice(), None).is_err());
}
#[test]
fn legacy_short_bare_pages_request_an_extra_page_instead_of_losing_later_rows() {
    let body = serde_json::to_vec(&vec![row(1, 100)]).unwrap();
    assert!(decode(body.as_slice(), None).unwrap().more);
    assert!(!decode(b"[]".as_slice(), None).unwrap().more);
}
#[tokio::test]
async fn broken_lengths_and_malformed_pages_release_their_spool_slots() {
    let slots = Arc::new(tokio::sync::Semaphore::new(2));
    for body in ["{}", "{\"events\":[", "[] trailing"] {
        let response = reqwest::Response::from(axum::http::Response::new(body));
        assert!(read_with_slots(response, slots.clone()).await.is_err());
    }
    let response = reqwest::Response::from(
        axum::http::Response::builder()
            .header("content-length", "100")
            .body("[]")
            .unwrap(),
    );
    assert!(
        read(response)
            .await
            .unwrap_err()
            .to_string()
            .contains("length mismatch")
    );
    assert_eq!(slots.available_permits(), 2);
}

#[tokio::test]
async fn cancelling_a_streamed_body_releases_the_spool_slot() {
    let slots = Arc::new(tokio::sync::Semaphore::new(2));
    let started = Arc::new(tokio::sync::Notify::new());
    let notification = started.clone();
    let body = futures::stream::once(async move {
        notification.notify_one();
        std::future::pending::<Result<bytes::Bytes, io::Error>>().await
    });
    let response =
        reqwest::Response::from(axum::http::Response::new(reqwest::Body::wrap_stream(body)));
    let task = tokio::spawn(read_with_slots(response, slots.clone()));
    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .unwrap();
    assert_eq!(slots.available_permits(), 1);
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert_eq!(slots.available_permits(), 2);
}

#[tokio::test]
async fn a_full_spool_disk_fails_without_acknowledging_or_decoding_a_partial_body() {
    struct FullDisk;
    impl tokio::io::AsyncWrite for FullDisk {
        fn poll_write(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            _: &[u8],
        ) -> std::task::Poll<io::Result<usize>> {
            std::task::Poll::Ready(Err(io::Error::from_raw_os_error(libc::ENOSPC)))
        }
        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }
    let response =
        reqwest::Response::from(axum::http::Response::new("{\"events\":[],\"more\":false}"));
    let error = copy_body(response, &mut FullDisk, None).await.unwrap_err();
    assert_eq!(
        error.downcast_ref::<io::Error>().unwrap().raw_os_error(),
        Some(libc::ENOSPC)
    );
}
