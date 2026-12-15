#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
// Wire-level tests for OpenRouter request decoration.
//
// These exercise the full path: `OpenRouterChatDriver` builds an Open Responses
// request through the core driver, and its attached `OpenRouterRequestExtension`
// layers OpenRouter's `models` / `route` / `provider` / `plugins` / `session_id`
// fields onto the outgoing body. A wiremock server captures the request so we can
// assert the exact JSON sent.

// Every mock answers with `Connection: close`. The drivers share one process-wide
// HTTP client, and wiremock recycles a dropped server's port to the next test, so a
// pooled keep-alive connection driven by another test's runtime could otherwise
// serve this test and fail mid-stream (see anthropic_computer_toolset_wire.rs).

use everruns_contracts::driver_registry::{LlmCallConfig, Message, MessageRole};
use everruns_contracts::model::ReasoningEffort;
use everruns_contracts::{BearerAuth, ChatDriver, Provider, ProviderEndpoint};
use everruns_drivers::openrouter::OpenRouterChatDriver;
use everruns_drivers::openrouter::options::{
    OpenRouterDataCollection, OpenRouterMaxPrice, OpenRouterPluginConfig,
    OpenRouterProviderRouting, OpenRouterProviderSort, OpenRouterProviderSortBy,
    OpenRouterProviderSortOptions, OpenRouterRoute, OpenRouterRoutingConfig, OpenRouterServerTool,
    OpenRouterServerToolKind, OpenRouterSortPartition, OpenRouterWebSearchPlugin,
    insert_routing_option,
};
use serde_json::json;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

fn base_config(model: &str) -> LlmCallConfig {
    LlmCallConfig::new(model)
}

#[tokio::test]
async fn summary_policy_resolves_presets_but_excludes_tools_and_model_fallbacks() {
    let mut source = base_config("anthropic/claude-sonnet-5.5");
    source.driver_options.insert(
        "openrouter/routing".into(),
        json!({
            "models":[source.model, "backup-model"], "route":"fallback",
            "provider":{"only":["private"], "order":["private"], "ignore":["public"],
                "data_collection":"deny", "zdr":false, "require_parameters":true,
                "sort":"price", "max_price":{"prompt":2.0}, "quantizations":["fp8"],
                "enforce_distillable_text":true, "future_field":"do-not-copy"},
            "capacity_strategy":"byok_only",
            "presets":[{"kind":"zdr_only"}],
            "plugins":{"web":{}}, "server_tools":[{"kind":"datetime"}]
        }),
    );
    source
        .driver_options
        .insert("unknown/options".into(), json!({"token":"fixture-secret"}));
    source
        .extra_headers
        .push(("x-private".into(), "fixture-secret".into()));
    let driver = provider("https://configured.example/v1".into()).into_boxed_driver();
    let summary = driver
        .history_summary_config(&ProviderEndpoint::default(), &source, &source.model)
        .unwrap();
    assert_eq!(summary.driver_options.len(), 1);
    assert!(summary.extra_headers.is_empty());
    let body = capture_request_body(&summary).await;
    assert_eq!(
        body["provider"],
        json!({"only":["private"], "order":["private"],
        "ignore":["public"], "data_collection":"deny", "zdr":false, "allow_fallbacks":false})
    );
    for field in ["models", "route", "plugins", "tools"] {
        assert!(
            body.get(field).is_none(),
            "{field} must not reach a summary"
        );
    }

    source.driver_options.insert(
        "openrouter/routing".into(),
        json!({
            "presets":[{"kind":"zdr_only"}, {"kind":"no_data_collection"}]
        }),
    );
    let summary = driver
        .history_summary_config(&ProviderEndpoint::default(), &source, &source.model)
        .unwrap();
    assert_eq!(
        capture_request_body(&summary).await["provider"],
        json!({"zdr":true, "data_collection":"deny"})
    );
}

#[test]
fn malformed_summary_policy_fails_before_dispatch_instead_of_dropping_the_policy() {
    let driver = OpenRouterChatDriver::new();
    let mut source = base_config("primary");
    for routing in [
        json!({"provider":{"data_collection":"invalid"}}),
        json!({"capacity_strategy":"byok_only"}),
        json!({"models":["different-primary"], "provider":{"zdr":true}}),
    ] {
        source
            .driver_options
            .insert("openrouter/routing".into(), routing);
        assert!(
            driver
                .history_summary_config(&ProviderEndpoint::default(), &source, &source.model)
                .is_err()
        );
    }
}

#[tokio::test]
async fn terra_uses_responses_function_tools_with_its_exact_wire_id() {
    let mut config = base_config("openai/gpt-6.1-terra");
    config.tools = vec![everruns_contracts::ToolDefinition::function(
        "lookup_status",
        "Read the fixture status",
        json!({"type":"object","properties":{},"additionalProperties":false}),
    )];
    config.reasoning_effort = Some(ReasoningEffort::Medium);
    let body = capture_request_body(&config).await;
    assert_eq!(body["model"], "openai/gpt-6.1-terra");
    assert!(
        body["input"].is_array(),
        "Responses input, never Chat Completions messages"
    );
    assert!(body.get("messages").is_none());
    assert_eq!(body["tools"][0]["type"], "function");
    assert_eq!(body["tools"][0]["name"], "lookup_status");
    assert_eq!(body["reasoning"]["effort"], "medium");
}

fn provider(api_url: String) -> Provider {
    Provider::new("openrouter-test", OpenRouterChatDriver::new())
        .base_url(api_url)
        .auth(BearerAuth::new("test-key"))
}

async fn capture_request_body(config: &LlmCallConfig) -> serde_json::Value {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("connection", "close")
                .set_body_string(""),
        )
        .mount(&server)
        .await;

    let api_url = format!("{}/v1/responses", server.uri());
    let driver = provider(api_url);

    let messages = vec![Message::text(MessageRole::User, "hello")];
    let _ = driver.chat_completion_stream(messages, config).await;

    let requests = server
        .received_requests()
        .await
        .expect("mock server recorded requests");
    assert_eq!(requests.len(), 1);
    requests[0].body_json().expect("request body is JSON")
}

#[tokio::test]
async fn sends_routing_controls_and_keeps_session_id_out_of_the_root() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("connection", "close")
                .set_body_string(""),
        )
        .mount(&server)
        .await;

    let api_url = format!("{}/v1/responses", server.uri());
    let driver = provider(api_url);

    let mut config = base_config("openai/gpt-5-mini");
    config
        .metadata
        .insert("session_id".to_string(), "session_abc123".to_string());
    insert_routing_option(
        &mut config.driver_options,
        &OpenRouterRoutingConfig {
            models: vec![
                "openai/gpt-5-mini".to_string(),
                "anthropic/claude-sonnet-5.5".to_string(),
            ],
            route: Some(OpenRouterRoute::Fallback),
            provider: Some(OpenRouterProviderRouting {
                order: vec!["openai".to_string()],
                allow_fallbacks: Some(false),
                require_parameters: Some(true),
                data_collection: Some(OpenRouterDataCollection::Deny),
                zdr: Some(true),
                sort: Some(OpenRouterProviderSort::Advanced(
                    OpenRouterProviderSortOptions {
                        by: OpenRouterProviderSortBy::Latency,
                        partition: Some(OpenRouterSortPartition::None),
                    },
                )),
                max_price: Some(OpenRouterMaxPrice {
                    prompt: Some(1.0),
                    completion: Some(2.0),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        },
    );

    let messages = vec![Message::text(MessageRole::User, "hello")];
    let _ = driver.chat_completion_stream(messages, &config).await;

    let requests = server
        .received_requests()
        .await
        .expect("mock server recorded requests");
    assert_eq!(requests.len(), 1, "exactly one request should be sent");
    let body: serde_json::Value = requests[0].body_json().expect("request body is JSON");

    assert_eq!(
        body["models"],
        json!(["openai/gpt-5-mini", "anthropic/claude-sonnet-5.5"])
    );
    assert_eq!(body["route"], "fallback");
    assert_eq!(
        body["provider"],
        json!({
            "order": ["openai"],
            "allow_fallbacks": false,
            "require_parameters": true,
            "data_collection": "deny",
            "zdr": true,
            "sort": { "by": "latency", "partition": "none" },
            "max_price": { "prompt": 1.0, "completion": 2.0 }
        })
    );
    // OpenRouter serves a root `session_id` (or `x-session-id`) through its
    // router-side tool deferral, which drops parallel calls and their
    // arguments. The id travels only in `metadata`.
    assert!(body.get("session_id").is_none());
    assert!(requests[0].headers.get("x-session-id").is_none());
    assert_eq!(body["metadata"]["session_id"], "session_abc123");
}

#[tokio::test]
async fn sends_openrouter_attribution_headers_from_metadata() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("connection", "close")
                .set_body_string(""),
        )
        .mount(&server)
        .await;

    let api_url = format!("{}/v1/responses", server.uri());
    let driver = provider(api_url);

    let mut config = base_config("openai/gpt-5-mini");
    config.metadata.insert(
        "openrouter.http_referer".to_string(),
        "https://app.example".to_string(),
    );
    config
        .metadata
        .insert("openrouter.x_title".to_string(), "Example App".to_string());
    config
        .metadata
        .insert("custom_key".to_string(), "custom_value".to_string());

    let messages = vec![Message::text(MessageRole::User, "hello")];
    let _ = driver.chat_completion_stream(messages, &config).await;

    let requests = server
        .received_requests()
        .await
        .expect("mock server recorded requests");
    assert_eq!(requests.len(), 1, "exactly one request should be sent");
    assert_eq!(
        requests[0]
            .headers
            .get("http-referer")
            .and_then(|v| v.to_str().ok()),
        Some("https://app.example")
    );
    assert_eq!(
        requests[0]
            .headers
            .get("x-title")
            .and_then(|v| v.to_str().ok()),
        Some("Example App")
    );
    let body: serde_json::Value = requests[0].body_json().expect("request body is JSON");
    let metadata = body["metadata"]
        .as_object()
        .expect("metadata object remains");
    assert_eq!(metadata.get("custom_key"), Some(&json!("custom_value")));
    assert!(
        !metadata.contains_key("openrouter.http_referer")
            && !metadata.contains_key("openrouter.x_title"),
        "attribution keys are header-only and should not be mirrored in body metadata: {metadata:?}"
    );
}

#[tokio::test]
async fn skips_blank_openrouter_attribution_metadata() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("connection", "close")
                .set_body_string(""),
        )
        .mount(&server)
        .await;

    let api_url = format!("{}/v1/responses", server.uri());
    let driver = provider(api_url);

    let mut config = base_config("openai/gpt-5-mini");
    config
        .metadata
        .insert("openrouter.http_referer".to_string(), "  ".to_string());
    config
        .metadata
        .insert("openrouter.x_title".to_string(), "\t".to_string());

    let messages = vec![Message::text(MessageRole::User, "hello")];
    let _ = driver.chat_completion_stream(messages, &config).await;

    let requests = server
        .received_requests()
        .await
        .expect("mock server recorded requests");
    assert_eq!(requests.len(), 1, "exactly one request should be sent");
    assert!(requests[0].headers.get("http-referer").is_none());
    assert!(requests[0].headers.get("x-title").is_none());
}

#[tokio::test]
async fn excludes_reasoning_by_default() {
    let config = base_config("nvidia/nemotron-3-super-120b-a12b:free");

    let body = capture_request_body(&config).await;

    assert_eq!(body["reasoning"], json!({ "exclude": true }));
}

#[tokio::test]
async fn excludes_reasoning_with_explicit_effort() {
    let mut config = base_config("nvidia/nemotron-3-super-120b-a12b:free");
    config.reasoning_effort = Some(ReasoningEffort::High);

    let body = capture_request_body(&config).await;

    assert_eq!(
        body["reasoning"],
        json!({
            "effort": "high",
            "exclude": true
        })
    );
}

#[tokio::test]
async fn sends_reasoning_none_to_disable_openrouter_reasoning() {
    let mut config = base_config("nvidia/nemotron-3-super-120b-a12b:free");
    config.reasoning_effort = Some(ReasoningEffort::None);

    let body = capture_request_body(&config).await;

    assert_eq!(
        body["reasoning"],
        json!({
            "effort": "none",
            "exclude": true
        })
    );
}

#[tokio::test]
async fn omits_parallel_tool_calls_when_unset() {
    // EVE-598: OpenRouter wraps the Open Responses driver, so the body carries
    // `parallel_tool_calls` from the Responses serialization. Omitted when None.
    let config = base_config("openai/gpt-5-mini");

    let body = capture_request_body(&config).await;

    assert!(body.get("parallel_tool_calls").is_none());
}

#[tokio::test]
async fn forwards_parallel_tool_calls_when_set() {
    // EVE-598: the operator setting reaches the OpenRouter wire and `decorate`
    // does not strip it.
    let mut config = base_config("openai/gpt-5-mini");
    config.parallel_tool_calls = Some(false);

    let body = capture_request_body(&config).await;

    assert_eq!(body["parallel_tool_calls"], false);
}

#[tokio::test]
async fn retries_after_openrouter_rate_limit_reset() {
    use futures::StreamExt;
    use std::time::{SystemTime, UNIX_EPOCH};

    let reset_ms = (SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_secs()
        + 1)
        * 1000;
    let rate_limit_body = json!({
        "error": {
            "message": "Rate limit exceeded: free-models-per-min.",
            "code": 429,
            "metadata": {
                "headers": {
                    "X-RateLimit-Limit": "16",
                    "X-RateLimit-Remaining": "0",
                    "X-RateLimit-Reset": reset_ms.to_string()
                }
            }
        }
    });
    let success_body =
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"ok\"}\n\ndata: [DONE]\n\n";

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("connection", "close")
                .set_body_json(rate_limit_body),
        )
        .up_to_n_times(1)
        .expect(1)
        .named("OpenRouter first rate-limit response")
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("connection", "close")
                .insert_header("content-type", "text/event-stream")
                .set_body_string(success_body),
        )
        .expect(1)
        .named("OpenRouter retry success response")
        .mount(&server)
        .await;

    let api_url = format!("{}/v1/responses", server.uri());
    let driver = provider(api_url);
    let messages = vec![Message::text(MessageRole::User, "hello")];
    let mut stream = driver
        .chat_completion_stream(messages, &base_config("openai/gpt-4o-mini"))
        .await
        .expect("OpenRouter driver should retry after reset and start the stream");

    let mut text = String::new();
    while let Some(event) = stream.next().await {
        match event.expect("stream item") {
            everruns_contracts::driver_registry::LlmStreamEvent::TextDelta(delta) => {
                text.push_str(&delta)
            }
            everruns_contracts::driver_registry::LlmStreamEvent::Error(error) => {
                panic!("retry success stream should not emit an error: {error}")
            }
            _ => {}
        }
    }

    assert_eq!(text, "ok");
    let requests = server
        .received_requests()
        .await
        .expect("mock server recorded requests");
    assert_eq!(requests.len(), 2, "rate-limited request should be retried");
}

#[tokio::test]
async fn rejects_invalid_routing_before_dispatch() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("connection", "close")
                .set_body_string(""),
        )
        .mount(&server)
        .await;

    let api_url = format!("{}/v1/responses", server.uri());
    let driver = provider(api_url);

    // Primary model absent from the fallback list.
    let mut mismatch = base_config("openai/gpt-5-mini");
    insert_routing_option(
        &mut mismatch.driver_options,
        &OpenRouterRoutingConfig {
            models: vec!["anthropic/claude-sonnet-5.5".to_string()],
            route: Some(OpenRouterRoute::Fallback),
            ..Default::default()
        },
    );
    let err = match driver
        .chat_completion_stream(vec![Message::text(MessageRole::User, "hi")], &mismatch)
        .await
    {
        Ok(_) => panic!("invalid OpenRouter routing should fail before dispatch"),
        Err(err) => err,
    };
    assert!(err.to_string().contains("models[0]"));

    // Fallback route with no models.
    let mut empty_fallback = base_config("openai/gpt-5-mini");
    insert_routing_option(
        &mut empty_fallback.driver_options,
        &OpenRouterRoutingConfig {
            models: vec![],
            route: Some(OpenRouterRoute::Fallback),
            ..Default::default()
        },
    );
    let err = match driver
        .chat_completion_stream(
            vec![Message::text(MessageRole::User, "hi")],
            &empty_fallback,
        )
        .await
    {
        Ok(_) => panic!("empty OpenRouter fallback routing should fail before dispatch"),
        Err(err) => err,
    };
    assert!(err.to_string().contains("requires at least one model"));

    let requests = server
        .received_requests()
        .await
        .expect("mock server recorded requests");
    assert!(
        requests.is_empty(),
        "invalid routing must be rejected before request dispatch"
    );
}

#[tokio::test]
async fn includes_plugins_in_request() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("connection", "close")
                .set_body_string(""),
        )
        .mount(&server)
        .await;

    let api_url = format!("{}/v1/responses", server.uri());
    let driver = provider(api_url);

    let mut config = base_config("openai/gpt-5-mini");
    insert_routing_option(
        &mut config.driver_options,
        &OpenRouterRoutingConfig {
            plugins: Some(OpenRouterPluginConfig {
                web: Some(OpenRouterWebSearchPlugin {
                    max_results: Some(5),
                    search_prompt: None,
                }),
                file: None,
            }),
            ..Default::default()
        },
    );

    let messages = vec![Message::text(MessageRole::User, "search the web")];
    let _ = driver.chat_completion_stream(messages, &config).await;

    let requests = server
        .received_requests()
        .await
        .expect("mock server recorded requests");
    assert_eq!(requests.len(), 1);
    let body: serde_json::Value = requests[0].body_json().expect("request body is JSON");

    let plugins = body["plugins"]
        .as_array()
        .expect("plugins array should be present");
    assert_eq!(plugins.len(), 1);
    assert_eq!(plugins[0]["id"], "web");
    assert_eq!(plugins[0]["max_results"], 5);
}

#[tokio::test]
async fn server_tools_are_appended_to_tools_array() {
    let mut config = base_config("openai/gpt-5-mini");
    insert_routing_option(
        &mut config.driver_options,
        &OpenRouterRoutingConfig {
            server_tools: vec![
                OpenRouterServerTool::with_parameters(
                    OpenRouterServerToolKind::WebSearch,
                    json!({ "max_results": 3 }),
                ),
                OpenRouterServerTool::new(OpenRouterServerToolKind::Datetime),
            ],
            ..Default::default()
        },
    );

    let body = capture_request_body(&config).await;

    let tools = body["tools"]
        .as_array()
        .expect("tools array should be present");
    // Provider-executed server tools serialize as `openrouter:<name>` entries.
    let types: Vec<&str> = tools.iter().filter_map(|t| t["type"].as_str()).collect();
    assert!(types.contains(&"openrouter:web_search"));
    assert!(types.contains(&"openrouter:datetime"));

    let web = tools
        .iter()
        .find(|t| t["type"] == "openrouter:web_search")
        .expect("web_search entry present");
    assert_eq!(web["parameters"]["max_results"], 3);

    let datetime = tools
        .iter()
        .find(|t| t["type"] == "openrouter:datetime")
        .expect("datetime entry present");
    // Tools without parameters omit the field entirely.
    assert!(datetime.get("parameters").is_none());
}

#[tokio::test]
async fn max_price_preset_reaches_provider_in_usd_per_million() {
    use everruns_drivers::openrouter::options::OpenRouterRoutingPreset;
    let mut config = base_config("openai/gpt-5-mini");
    insert_routing_option(
        &mut config.driver_options,
        &OpenRouterRoutingConfig {
            presets: vec![OpenRouterRoutingPreset::MaxPrice {
                prompt_usd_per_million: Some(5.0),
                completion_usd_per_million: Some(15.0),
            }],
            ..Default::default()
        },
    );
    let body = capture_request_body(&config).await;
    assert_eq!(
        body["provider"],
        json!({"max_price":{"prompt":5.0,"completion":15.0}})
    );
    assert!(body.get("presets").is_none());
    assert!(body.get("capacity_strategy").is_none());
}

/// The Open Responses driver hands back the body it sent when asked, after
/// OpenRouter's extension decorated it: the JSON the provider received.
#[tokio::test]
async fn captured_request_body_is_the_decorated_body_on_the_wire() {
    for capture in [true, false] {
        let server = MockServer::start().await;
        let completed = json!({
            "type": "response.completed",
            "response": {"id": "resp_c", "status": "completed", "output": [],
                         "usage": {"input_tokens": 1, "output_tokens": 1}}
        });
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("connection", "close")
                    .set_body_raw(
                        format!("event: response.completed\ndata: {completed}\n\n"),
                        "text/event-stream",
                    ),
            )
            .mount(&server)
            .await;
        let mut config = base_config("openai/gpt-6.1-sol");
        config.capture_request = capture;

        let response = provider(format!("{}/v1/responses", server.uri()))
            .chat_completion(vec![Message::text(MessageRole::User, "hello")], &config)
            .await
            .expect("completion should succeed");

        let requests = server.received_requests().await.unwrap();
        let sent: serde_json::Value = requests.last().unwrap().body_json().unwrap();
        assert_eq!(response.metadata.request_body, capture.then_some(sent));
    }
}

// Native web search (`everruns/web_search`): the `web_search` function tool is
// swapped for `openrouter:web_search` on the native engine only for models
// OpenRouter runs their vendor's own search for, so OpenRouter's fallback
// engine never answers in the search plan's place.

fn native_search_config(
    model: &str,
    native: everruns_contracts::native_web_search::NativeWebSearch,
) -> LlmCallConfig {
    let mut config = base_config(model);
    config.tools = vec![
        everruns_contracts::ToolDefinition::function(
            "web_search",
            "Search the web",
            json!({ "type": "object", "properties": { "query": { "type": "string" } } }),
        ),
        everruns_contracts::ToolDefinition::function(
            "lookup",
            "look something up",
            json!({ "type": "object", "properties": {} }),
        ),
    ];
    let (key, value) = native.to_driver_option();
    config.driver_options.insert(key, value);
    config
}

fn tool_types(body: &serde_json::Value) -> Vec<String> {
    body["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .map(|tool| match tool["name"].as_str() {
            Some(name) => format!("{}:{name}", tool["type"].as_str().unwrap_or_default()),
            None => tool["type"].as_str().unwrap_or_default().to_string(),
        })
        .collect()
}

#[tokio::test]
async fn native_search_sends_the_native_engine_instead_of_the_function_tool() {
    use everruns_contracts::native_web_search::NativeWebSearch;
    let native = NativeWebSearch {
        provider: "auto".into(),
        blocked_domains: vec!["pinterest.com".into()],
        max_uses: Some(4),
        ..Default::default()
    };
    let body =
        capture_request_body(&native_search_config("anthropic/claude-opus-5-5", native)).await;

    assert_eq!(
        tool_types(&body),
        ["function:lookup", "openrouter:web_search"]
    );
    assert_eq!(
        body["tools"][1]["parameters"],
        json!({ "engine": "native", "excluded_domains": ["pinterest.com"], "max_uses": 4 })
    );
    assert!(!body.to_string().contains("everruns/web_search"));
}

#[tokio::test]
async fn native_search_keeps_the_function_tool_when_openrouter_would_fall_back() {
    use everruns_contracts::native_web_search::NativeWebSearch;
    let cases = [
        // No native search: OpenRouter would answer with Exa.
        ("mistralai/mistral-large", NativeWebSearch::default()),
        ("openai/gpt-4o", NativeWebSearch::default()),
        // OpenAI cannot exclude domains; Google takes no domain filters.
        (
            "openai/gpt-5.2",
            NativeWebSearch {
                blocked_domains: vec!["pinterest.com".into()],
                ..Default::default()
            },
        ),
        (
            "google/gemini-3-pro",
            NativeWebSearch {
                allowed_domains: vec!["docs.rs".into()],
                ..Default::default()
            },
        ),
    ];
    for (model, native) in cases {
        let body = capture_request_body(&native_search_config(model, native)).await;
        assert_eq!(
            tool_types(&body),
            ["function:web_search", "function:lookup"],
            "{model}"
        );
    }
}

#[tokio::test]
async fn configured_openrouter_web_search_answers_for_native_search() {
    let mut config = native_search_config("openai/gpt-5.2", Default::default());
    insert_routing_option(
        &mut config.driver_options,
        &OpenRouterRoutingConfig {
            server_tools: vec![OpenRouterServerTool::with_parameters(
                OpenRouterServerToolKind::WebSearch,
                json!({ "max_results": 3 }),
            )],
            ..Default::default()
        },
    );
    let body = capture_request_body(&config).await;

    // One web search entry: the agent's own OpenRouter Server Tools one.
    assert_eq!(
        tool_types(&body),
        ["function:lookup", "openrouter:web_search"]
    );
    assert_eq!(body["tools"][1]["parameters"], json!({ "max_results": 3 }));
}

#[tokio::test]
async fn no_native_request_leaves_the_function_tool_alone() {
    let mut config = native_search_config("openai/gpt-5.2", Default::default());
    config
        .driver_options
        .remove(everruns_contracts::native_web_search::NATIVE_WEB_SEARCH_OPTION);
    let body = capture_request_body(&config).await;
    assert_eq!(
        tool_types(&body),
        ["function:web_search", "function:lookup"]
    );
}

#[tokio::test]
async fn daily_quota_fails_without_short_retries() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(429).set_body_json(json!({
            "error": {
                "message": "Rate limit exceeded: free-models-per-day-high-balance.",
                "code": 429,
                "metadata": {
                    "limit_source": "openrouter_free_tier_daily",
                    "headers": {"X-RateLimit-Reset": "1791849600000"}
                }
            }
        })))
        .mount(&server)
        .await;
    let driver = provider(format!("{}/v1/responses", server.uri()));
    let outcome = driver
        .chat_completion_stream(
            vec![Message::text(MessageRole::User, "hello")],
            &base_config("example/model:free"),
        )
        .await;
    let error = match outcome {
        Err(error) => error,
        Ok(_) => panic!("exhausted daily quota must fail"),
    };
    let requests = server.received_requests().await.expect("recorded requests");
    assert_eq!(
        requests.len(),
        1,
        "daily quota cannot recover in short backoff"
    );
    assert_eq!(
        error.llm_error_kind(),
        Some(everruns_contracts::LlmErrorKind::QuotaExhausted)
    );
}
