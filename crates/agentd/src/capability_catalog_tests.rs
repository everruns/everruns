//! A linked node loads the controller's catalog with its link token.
use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn controller(
    status: &'static str,
    body: serde_json::Value,
) -> (String, tokio::task::JoinHandle<String>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = format!("http://{}/api", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut chunk = [0; 1024];
        while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            let read = stream.read(&mut chunk).await.unwrap();
            assert!(read > 0 && request.len() + read <= 8192);
            request.extend_from_slice(&chunk[..read]);
        }
        let body = serde_json::to_vec(&body).unwrap();
        stream
            .write_all(
                format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes(),
            )
            .await
            .unwrap();
        stream.write_all(&body).await.unwrap();
        String::from_utf8(request).unwrap()
    });
    (root, task)
}

#[tokio::test]
async fn loads_the_authenticated_controller_catalog() {
    let endpoint = |name: &str| {
        serde_json::json!({
            "name":name,"url":format!("http://operator.example/api/v1/injected/{name}")
        })
    };
    let body = serde_json::json!({"version":1,"hooks":{
        "turn_discovery":endpoint("turn_mcp"),
        "credentials":endpoint("runtime_credentials"),
        "authority":endpoint("runtime_authority")
    }});
    let (root, request) = controller("200 OK", body.clone()).await;
    let catalog = fetch_from_controller(&root, "node-token")
        .await
        .unwrap()
        .expect("catalog");
    let request = request.await.unwrap();
    assert!(request.starts_with("GET /api/v1/injected/runtime-catalog HTTP/1.1\r\n"));
    assert!(
        request
            .to_ascii_lowercase()
            .contains("authorization: bearer node-token\r\n")
    );
    assert_eq!(serde_json::to_value(&catalog.hooks).unwrap(), body["hooks"]);
}

#[tokio::test]
async fn a_controller_without_a_catalog_is_not_an_error() {
    let (root, request) = controller("404 Not Found", serde_json::json!({})).await;
    assert!(
        fetch_from_controller(&root, "node-token")
            .await
            .unwrap()
            .is_none()
    );
    request.await.unwrap();
}

#[tokio::test]
async fn refuses_a_failing_or_invalid_controller_catalog() {
    for (status, body, expected) in [
        (
            "500 Internal Server Error",
            serde_json::json!({}),
            "controller runtime catalog unavailable",
        ),
        ("200 OK", serde_json::json!({"version":2}), ""),
        ("200 OK", serde_json::json!("not a catalog"), "invalid"),
    ] {
        let (root, request) = controller(status, body).await;
        let error = fetch_from_controller(&root, "node-token")
            .await
            .err()
            .unwrap();
        assert!(error.to_string().contains(expected), "{error}");
        request.await.unwrap();
    }
}

#[tokio::test]
async fn requires_a_token_before_contacting_the_controller() {
    let error = fetch_from_controller("http://127.0.0.1:0/api", "")
        .await
        .err()
        .unwrap();
    assert!(
        error.to_string().contains("requires a link token"),
        "{error}"
    );
}
