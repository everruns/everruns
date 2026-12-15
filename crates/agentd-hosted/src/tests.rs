//! Embedded product hosts use the explicit CP root and authenticated catalog.
use super::*;
use everruns_agentd::Host;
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
async fn embedded_host_loads_authenticated_catalog_and_product_adapters() {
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
    let host = configured_host_for_controller(&root, "embedded-operator-token")
        .await
        .unwrap();
    let request = request.await.unwrap();
    assert!(request.starts_with("GET /api/v1/injected/runtime-catalog HTTP/1.1\r\n"));
    assert!(
        request
            .to_ascii_lowercase()
            .contains("authorization: bearer embedded-operator-token\r\n")
    );
    let catalog = host.capability_catalog().unwrap();
    assert_eq!(serde_json::to_value(&catalog.hooks).unwrap(), body["hooks"]);
    assert!(host.capability_registry().get("slack").is_some());
    assert!(host.lease_cleanup().is_some());
    assert!(host.decision_model_executor().is_some());
}

#[tokio::test]
async fn embedded_host_keeps_the_deployments_own_base_host() {
    // A deployment (SaaS agentd) builds its own host with its drivers and
    // tools; the product composition must add to it, not replace it.
    let base = everruns_agentd::StandardHost::new().tool(|| {
        everruns::FunctionTool::new(
            "deployment_tool",
            "A tool only this deployment offers.",
            serde_json::json!({"type":"object"}),
            |_| async { Ok::<_, String>(serde_json::json!({})) },
        )
    });
    let body = serde_json::json!({"version":1,"hooks":{}});
    let (root, request) = controller("200 OK", body).await;
    let host = configured_host_for_controller_with(base, &root, "embedded-operator-token")
        .await
        .unwrap();
    request.await.unwrap();
    let tools = host.inner.tool_definitions();
    assert!(
        tools
            .iter()
            .any(|tool| tool.to_string().contains("deployment_tool"))
    );
    assert!(host.capability_registry().get("slack").is_some());
    assert!(host.lease_cleanup().is_some());
    assert!(host.decision_model_executor().is_some());
}

#[tokio::test]
async fn embedded_host_refuses_missing_or_invalid_controller_catalog() {
    for (status, body, expected) in [
        (
            "404 Not Found",
            serde_json::json!({}),
            "controller runtime catalog unavailable",
        ),
        (
            "200 OK",
            serde_json::json!({"version":2}),
            "unsupported or oversized capability catalog",
        ),
    ] {
        let (root, request) = controller(status, body).await;
        let error = configured_host_for_controller(&root, "embedded-operator-token")
            .await
            .err()
            .unwrap();
        assert!(error.to_string().contains(expected), "{error}");
        request.await.unwrap();
    }
}

#[tokio::test]
async fn embedded_host_requires_a_token_before_contacting_the_controller() {
    let error = configured_host_for_controller("http://127.0.0.1:0/api", "")
        .await
        .err()
        .unwrap();
    assert!(
        error.to_string().contains("requires a link token"),
        "{error}"
    );
}
