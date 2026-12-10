// OpenRouter request decoration
//
// OpenRouter accepts the OpenAI-compatible Open Responses request shape plus a
// handful of vendor extensions. Rather than teach the vendor-neutral core driver
// about OpenRouter, this module implements `OpenResponsesRequestExtension` and
// layers those extra top-level fields onto the serialized request body:
//   - `models` / `route` / `provider` — model-fallback and provider routing
//   - `plugins` — web-search / file-reader activations
//   - server tools — provider-executed tools appended to the `tools` array as
//     `{"type":"openrouter:<name>"}` entries
//   - `session_id` — OpenRouter session grouping (the Everruns session id)
//   - `reasoning.exclude` — keep provider reasoning private by default
//   - `cache_control` — Anthropic automatic prompt caching (see below)
//   - `HTTP-Referer` / `X-Title` — app attribution headers

use std::borrow::Cow;
use web_time::{SystemTime, UNIX_EPOCH};

use crate::openrouter::options::{
    OPENROUTER_HTTP_REFERER_METADATA_KEY, OPENROUTER_ROUTING_OPTION_KEY,
    OPENROUTER_X_TITLE_METADATA_KEY, OpenRouterCapacityStrategy, OpenRouterPluginConfig,
    OpenRouterRoutingConfig, OpenRouterServerToolKind,
};
use everruns_contracts::OpenResponsesRequestExtension;
use everruns_contracts::driver_registry::{LlmCallConfig, PromptCacheStrategy};
use everruns_contracts::error::{AgentLoopError, BillingPressureReason, LlmErrorKind, Result};
use everruns_contracts::http_transport::header::{HeaderMap, HeaderName, HeaderValue, RETRY_AFTER};
use everruns_contracts::llm_retry::{RateLimitInfo, RateLimitType};
use everruns_contracts::native_web_search::{NativeWebSearch, WEB_SEARCH_FUNCTION_TOOL};
use serde_json::{Value, json};

const HTTP_REFERER_HEADER: HeaderName = HeaderName::from_static("http-referer");
const X_TITLE_HEADER: HeaderName = HeaderName::from_static("x-title");
const X_RATE_LIMIT_REMAINING_HEADER: HeaderName = HeaderName::from_static("x-ratelimit-remaining");
const X_RATE_LIMIT_RESET_HEADER: HeaderName = HeaderName::from_static("x-ratelimit-reset");

/// Layers OpenRouter-specific fields onto an Open Responses request body.
#[derive(Debug, Default, Clone)]
pub struct OpenRouterRequestExtension;

impl OpenResponsesRequestExtension for OpenRouterRequestExtension {
    fn decorate(&self, body: &mut Value, config: &LlmCallConfig) -> Result<()> {
        let Some(obj) = body.as_object_mut() else {
            // The base driver always serializes the request as a JSON object;
            // anything else is not something we can decorate.
            return Ok(());
        };

        // Never forward the Everruns session id as OpenRouter's `session_id`
        // (body field or `x-session-id` header). Since about 2026-12-08 a
        // request carrying one is served through OpenRouter's router-side tool
        // deferral: the model runs hidden `tool_search`/`tool_exec` rounds,
        // only the last call comes back, and its arguments are often empty
        // (`read_file {}`), so the agent's tools fail and the turn ends without
        // its work. The same request without the id returns every parallel
        // call with its arguments (Muse Spark 1.3 and DeepSeek V4.1 Flash,
        // streaming and not). The id stays in `metadata`, which does not
        // trigger it; OpenRouter's dashboard no longer groups by session.
        obj.remove("session_id");
        remove_attribution_metadata(obj);

        apply_private_reasoning_policy(obj, config);
        apply_anthropic_cache_control(obj, config);

        let routing = effective_routing(config)?;
        apply_native_web_search(obj, config, routing.as_ref());
        let Some(routing) = routing else {
            return Ok(());
        };

        routing
            .validate_for_primary_model(&config.model)
            .map_err(AgentLoopError::llm)?;

        // Apply routing presets, then capacity strategy. Avoid cloning when both
        // are no-ops by resolving to an owned `effective` config only as needed.
        let effective = resolve_effective_routing(&routing)?;

        if !effective.models.is_empty() {
            obj.insert("models".to_string(), json!(effective.models));
        }
        if let Some(route) = effective.route {
            obj.insert("route".to_string(), to_value(&route)?);
        }
        if let Some(provider) = effective.provider.as_ref().filter(|p| !p.is_empty()) {
            obj.insert("provider".to_string(), to_value(provider)?);
        }
        if let Some(plugins) = effective
            .plugins
            .as_ref()
            .filter(|p| !p.is_empty())
            .and_then(plugins_to_wire)
        {
            obj.insert("plugins".to_string(), Value::Array(plugins));
        }

        // Server tools (beta) are provider-executed tools the model may invoke.
        // They ride in the SAME `tools` array as client function tools, so we
        // append rather than overwrite — the base driver may have already
        // populated `tools` from `config.tools`.
        if !effective.server_tools.is_empty() {
            let tools_entry = obj
                .entry("tools")
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Some(arr) = tools_entry.as_array_mut() {
                for server_tool in &effective.server_tools {
                    let mut entry = serde_json::Map::new();
                    entry.insert("type".to_string(), json!(server_tool.kind.wire_type()));
                    if let Some(parameters) = &server_tool.parameters {
                        entry.insert("parameters".to_string(), parameters.clone());
                    }
                    arr.push(Value::Object(entry));
                }
            }
        }

        Ok(())
    }

    fn decorate_headers(&self, headers: &mut HeaderMap, config: &LlmCallConfig) -> Result<()> {
        insert_metadata_header(
            headers,
            HTTP_REFERER_HEADER,
            config.metadata.get(OPENROUTER_HTTP_REFERER_METADATA_KEY),
        )?;
        insert_metadata_header(
            headers,
            X_TITLE_HEADER,
            config.metadata.get(OPENROUTER_X_TITLE_METADATA_KEY),
        )?;

        Ok(())
    }

    fn update_rate_limit_info(
        &self,
        info: &mut RateLimitInfo,
        headers: &HeaderMap,
        error_body: &str,
    ) {
        let body = serde_json::from_str::<Value>(error_body).ok();
        let body_headers = body
            .as_ref()
            .and_then(|value| value.get("error"))
            .and_then(|error| error.get("metadata"))
            .and_then(|metadata| metadata.get("headers"))
            .and_then(Value::as_object);

        let remaining = header_str(headers, &X_RATE_LIMIT_REMAINING_HEADER).or_else(|| {
            body_headers.and_then(|headers| json_header_value(headers, "x-ratelimit-remaining"))
        });
        let reset = header_str(headers, &X_RATE_LIMIT_RESET_HEADER).or_else(|| {
            body_headers.and_then(|headers| json_header_value(headers, "x-ratelimit-reset"))
        });

        apply_rate_limit_values(info, remaining, reset);
    }

    fn classify_error(
        &self,
        status: u16,
        headers: &HeaderMap,
        error_body: &str,
    ) -> Option<LlmErrorKind> {
        classify_billing_pressure(status, headers, error_body)
    }
}

/// Only the native web search swap of [`OpenRouterRequestExtension`], for a
/// driver that sends its own Responses body to OpenRouter and wants the model
/// vendor's search without the rest (routing, attribution, cache control).
#[derive(Debug, Default, Clone)]
pub struct OpenRouterNativeWebSearchExtension;

impl OpenResponsesRequestExtension for OpenRouterNativeWebSearchExtension {
    fn decorate(&self, body: &mut Value, config: &LlmCallConfig) -> Result<()> {
        if let Some(obj) = body.as_object_mut() {
            apply_native_web_search(obj, config, None);
        }
        Ok(())
    }
}

/// Native web search (`everruns/web_search`): swap the `web_search` function
/// tool for `openrouter:web_search` on its native engine when OpenRouter runs
/// the model vendor's own search for this model and can apply the agent's
/// domain filters. Otherwise the function tool stays and the search plan's
/// next provider answers; OpenRouter's own fallback engine never does (see
/// `NativeWebSearch::openrouter_parameters`).
///
/// An `openrouter:web_search` the agent configured through OpenRouter Server
/// Tools wins: the function tool is dropped and that entry answers.
fn apply_native_web_search(
    obj: &mut serde_json::Map<String, Value>,
    config: &LlmCallConfig,
    routing: Option<&OpenRouterRoutingConfig>,
) {
    let Some(native) = NativeWebSearch::requested(config) else {
        return;
    };
    let Some(parameters) = native.openrouter_parameters(&config.model) else {
        return;
    };
    let Some(tools) = obj.get_mut("tools").and_then(Value::as_array_mut) else {
        return;
    };
    let is_function = |tool: &Value| {
        tool.get("type").and_then(Value::as_str) == Some("function")
            && tool.get("name").and_then(Value::as_str) == Some(WEB_SEARCH_FUNCTION_TOOL)
    };
    // A tool deferred behind tool search is not a top-level entry; leave it.
    let Some(index) = tools.iter().position(is_function) else {
        return;
    };
    tools.remove(index);
    let configured = routing.is_some_and(|routing| {
        routing
            .server_tools
            .iter()
            .any(|tool| tool.kind == OpenRouterServerToolKind::WebSearch)
    });
    if !configured {
        tools.push(json!({
            "type": OpenRouterServerToolKind::WebSearch.wire_type(),
            "parameters": parameters,
        }));
    }
}

fn classify_billing_pressure(
    status: u16,
    headers: &HeaderMap,
    error_body: &str,
) -> Option<LlmErrorKind> {
    if status != 402 {
        return None;
    }
    // Every OpenRouter 402 is a billing refusal. Only the in-flight cap is
    // temporary; a missing or unknown reason (the "requires more credits ...
    // can only afford Y" body carries none) is a credit shortfall.
    let body = serde_json::from_str::<Value>(error_body).ok();
    let metadata = body
        .as_ref()
        .and_then(|body| body.get("error")?.get("metadata"));
    let reason = match metadata
        .and_then(|metadata| metadata.get("reason"))
        .and_then(Value::as_str)
    {
        Some("in_flight_budget_exhausted") => BillingPressureReason::InFlightBudgetExhausted,
        _ => BillingPressureReason::InsufficientCredits,
    };
    let retry_after_secs = header_str(headers, &RETRY_AFTER)
        .and_then(parse_retry_after_secs)
        .or_else(|| {
            metadata?
                .get("headers")
                .and_then(Value::as_object)
                .and_then(|headers| json_header_value(headers, "retry-after"))
                .and_then(parse_retry_after_secs)
        });
    Some(LlmErrorKind::BillingPressure {
        reason,
        retry_after_secs,
    })
}

fn parse_retry_after_secs(value: &str) -> Option<u64> {
    value.trim().parse().ok()
}

fn apply_rate_limit_values(info: &mut RateLimitInfo, remaining: Option<&str>, reset: Option<&str>) {
    if let Some(remaining) = remaining
        && let Ok(parsed) = remaining.parse::<u32>()
    {
        info.requests_remaining = Some(parsed);
        if parsed == 0 {
            info.limit_type = Some(RateLimitType::Requests);
        }
    }

    if let Some(reset) = reset {
        info.requests_reset = Some(reset.to_string());
        if info.retry_after_secs.is_none() {
            info.retry_after_secs = parse_reset(reset);
        }
    }
}

fn header_str<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn json_header_value<'a>(
    headers: &'a serde_json::Map<String, Value>,
    wanted: &str,
) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(wanted))
        .and_then(|(_, value)| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn parse_reset(value: &str) -> Option<u64> {
    let reset = value.trim().parse::<u64>().ok()?;
    let now = unix_epoch_secs()?;
    reset_wait_secs(reset, now)
}

fn unix_epoch_secs() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_secs())
}

fn reset_wait_secs(reset: u64, now_secs: u64) -> Option<u64> {
    let reset_secs = if reset >= 1_000_000_000_000 {
        reset.div_ceil(1000)
    } else {
        reset
    };
    reset_secs
        .checked_sub(now_secs)
        .filter(|seconds| *seconds > 0)
}

fn remove_attribution_metadata(obj: &mut serde_json::Map<String, Value>) {
    let Some(Value::Object(metadata)) = obj.get_mut("metadata") else {
        return;
    };

    metadata.remove(OPENROUTER_HTTP_REFERER_METADATA_KEY);
    metadata.remove(OPENROUTER_X_TITLE_METADATA_KEY);
    if metadata.is_empty() {
        obj.remove("metadata");
    }
}

fn insert_metadata_header(
    headers: &mut HeaderMap,
    name: HeaderName,
    value: Option<&String>,
) -> Result<()> {
    let Some(value) = value
        .map(String::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    else {
        return Ok(());
    };

    let header_value = HeaderValue::from_str(value).map_err(|e| {
        AgentLoopError::llm(format!(
            "Invalid OpenRouter attribution header '{}': {}",
            name, e
        ))
    })?;
    headers.insert(name, header_value);
    Ok(())
}

fn apply_private_reasoning_policy(
    obj: &mut serde_json::Map<String, Value>,
    config: &LlmCallConfig,
) {
    let mut reasoning = match obj.remove("reasoning") {
        Some(Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    };

    // OpenRouter may return reasoning tokens even when no effort is requested.
    // Keep that reasoning internal unless a future explicit visible-reasoning
    // option asks for summaries.
    reasoning.remove("summary");
    reasoning.insert("exclude".to_string(), Value::Bool(true));

    // Unlike the direct providers, OpenRouter treats `effort: "none"` as a
    // meaningful instruction that disables reasoning, rather than a field to
    // omit. Send whatever effort was set, including `none`; only an unset
    // effort leaves the field out.
    if let Some(effort) = config.reasoning_effort {
        reasoning.insert(
            "effort".to_string(),
            Value::String(effort.as_str().to_string()),
        );
    }

    obj.insert("reasoning".to_string(), Value::Object(reasoning));
}

/// Claude models cache nothing unless the request marks content, and
/// OpenRouter's Responses API does not take per-block `cache_control`. A
/// top-level `cache_control` turns on Anthropic's automatic caching instead:
/// OpenRouter places the breakpoint on the last cacheable block and moves it
/// forward as the conversation grows, which is the incremental caching the
/// direct Anthropic driver gets from its message breakpoints. Only the `auto`
/// strategy asks for it, since automatic caching always covers the
/// conversation. Other vendors on OpenRouter cache implicitly and are left
/// alone; the `prompt_cache_key` the base driver sends keeps routing sticky.
fn apply_anthropic_cache_control(obj: &mut serde_json::Map<String, Value>, config: &LlmCallConfig) {
    let Some(cache) = config.prompt_cache.as_ref().filter(|cache| cache.enabled) else {
        return;
    };
    if cache.strategy != PromptCacheStrategy::Auto || !config.model.starts_with("anthropic/") {
        return;
    }
    let mut control = json!({ "type": "ephemeral" });
    if let Some(ttl) = cache.retention.anthropic_ttl() {
        control["ttl"] = json!(ttl);
    }
    obj.insert("cache_control".to_string(), control);
}

/// Apply routing presets, then the capacity strategy, returning the resolved
/// config used to build the wire request. Borrows the original when both steps
/// are no-ops (the common case) and only allocates when a step changes routing.
/// Resolve the typed routing config stashed opaquely in `driver_options`.
/// A missing or empty routing option means "no routing" (this preserves the old
/// builder behavior of dropping empty routing configs instead of sending them).
fn effective_routing(config: &LlmCallConfig) -> Result<Option<OpenRouterRoutingConfig>> {
    let Some(raw) = config.driver_options.get(OPENROUTER_ROUTING_OPTION_KEY) else {
        return Ok(None);
    };
    let routing: OpenRouterRoutingConfig =
        serde_json::from_value(raw.clone()).map_err(|e| AgentLoopError::llm(e.to_string()))?;
    Ok((!routing.is_empty()).then_some(routing))
}

/// THREAT[TM-LLM-059]: summaries carry raw history. Resolve supported policy
/// presets with normal request precedence, then select fields explicitly so
/// tools, model fallback, arbitrary options and future fields cannot ride along.
pub(super) fn inherit_summary_policy(
    source: &LlmCallConfig,
    summary: &mut LlmCallConfig,
) -> Result<()> {
    use crate::openrouter::options::{OpenRouterProviderRouting, insert_routing_option};
    let Some(routing) = effective_routing(source)? else {
        return Ok(());
    };
    routing
        .validate_for_primary_model(&source.model)
        .map_err(AgentLoopError::llm)?;
    let effective = resolve_effective_routing(&routing)?;
    if let Some(provider) = &effective.provider {
        let policy = OpenRouterProviderRouting {
            order: provider.order.clone(),
            only: provider.only.clone(),
            ignore: provider.ignore.clone(),
            allow_fallbacks: provider.allow_fallbacks,
            data_collection: provider.data_collection,
            zdr: provider.zdr,
            ..Default::default()
        };
        if !policy.is_empty() {
            insert_routing_option(
                &mut summary.driver_options,
                &OpenRouterRoutingConfig {
                    provider: Some(policy),
                    ..Default::default()
                },
            );
        }
    }
    Ok(())
}

fn resolve_effective_routing(
    routing: &OpenRouterRoutingConfig,
) -> Result<Cow<'_, OpenRouterRoutingConfig>> {
    let after_presets: Cow<'_, OpenRouterRoutingConfig> = if routing.presets.is_empty() {
        Cow::Borrowed(routing)
    } else {
        Cow::Owned(routing.apply_presets().map_err(AgentLoopError::llm)?)
    };
    match after_presets.capacity_strategy {
        None | Some(OpenRouterCapacityStrategy::SharedCapacity) => Ok(after_presets),
        _ => Ok(Cow::Owned(
            after_presets
                .apply_capacity_strategy()
                .map_err(AgentLoopError::llm)?,
        )),
    }
}

fn to_value<T: serde::Serialize>(value: &T) -> Result<Value> {
    serde_json::to_value(value)
        .map_err(|e| AgentLoopError::llm(format!("Failed to serialize OpenRouter field: {}", e)))
}

/// Convert an [`OpenRouterPluginConfig`] into the wire-format `plugins` array.
///
/// Each active plugin becomes a JSON object with an `"id"` field plus any
/// plugin-specific options. Plugins whose struct is `None` are omitted.
/// Returns `None` when no plugins are enabled so the field is skipped entirely.
fn plugins_to_wire(config: &OpenRouterPluginConfig) -> Option<Vec<Value>> {
    let mut items: Vec<Value> = Vec::new();

    if let Some(web) = &config.web {
        let mut obj = serde_json::Map::new();
        obj.insert("id".to_string(), json!("web"));
        if let Some(max_results) = web.max_results {
            obj.insert("max_results".to_string(), json!(max_results));
        }
        if let Some(ref prompt) = web.search_prompt {
            obj.insert("search_prompt".to_string(), json!(prompt));
        }
        items.push(Value::Object(obj));
    }

    if config.file.is_some() {
        items.push(json!({"id": "file"}));
    }

    if items.is_empty() { None } else { Some(items) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openrouter::options::{
        OpenRouterFilePlugin, OpenRouterWebSearchPlugin, insert_routing_option,
    };

    #[test]
    fn claude_models_get_automatic_caching_with_the_requested_ttl() {
        use everruns_contracts::driver_registry::{PromptCacheConfig, PromptCacheRetention};
        let decorate = |model: &str, cache: Option<PromptCacheConfig>| {
            let mut config = LlmCallConfig::new(model);
            config.prompt_cache = cache;
            let mut body = json!({ "model": model });
            OpenRouterRequestExtension
                .decorate(&mut body, &config)
                .unwrap();
            body.get("cache_control").cloned()
        };
        let cache = PromptCacheConfig {
            enabled: true,
            ..Default::default()
        };

        assert_eq!(
            decorate("anthropic/claude-sonnet-5.5", Some(cache.clone())),
            Some(json!({ "type": "ephemeral" }))
        );
        let mut hour = cache.clone();
        hour.retention = PromptCacheRetention::OneHour;
        assert_eq!(
            decorate("anthropic/claude-sonnet-5.5", Some(hour)),
            Some(json!({ "type": "ephemeral", "ttl": "1h" }))
        );

        // Explicit caches only the stable prefix; automatic caching cannot.
        let mut explicit = cache.clone();
        explicit.strategy = PromptCacheStrategy::Explicit;
        assert_eq!(
            decorate("anthropic/claude-sonnet-5.5", Some(explicit)),
            None
        );
        // Implicit-caching vendors and caching off are left alone.
        assert_eq!(decorate("openai/gpt-6.1-sol", Some(cache.clone())), None);
        assert_eq!(decorate("anthropic/claude-sonnet-5.5", None), None);
        let mut off = cache;
        off.enabled = false;
        assert_eq!(decorate("anthropic/claude-sonnet-5.5", Some(off)), None);
    }

    #[test]
    fn billing_classifier_treats_every_402_as_billing_pressure() {
        let body = |reason: &str, retry_after: &str| {
            json!({
                "error": {
                    "metadata": {
                        "reason": reason,
                        "headers": {"rEtRy-AfTeR": retry_after},
                    }
                }
            })
            .to_string()
        };
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, HeaderValue::from_static("7"));

        assert_eq!(
            classify_billing_pressure(402, &headers, &body("in_flight_budget_exhausted", "120")),
            Some(LlmErrorKind::BillingPressure {
                reason: BillingPressureReason::InFlightBudgetExhausted,
                retry_after_secs: Some(7),
            })
        );
        headers.remove(RETRY_AFTER);
        assert_eq!(
            classify_billing_pressure(402, &headers, &body("insufficient_credits", "120")),
            Some(LlmErrorKind::BillingPressure {
                reason: BillingPressureReason::InsufficientCredits,
                retry_after_secs: Some(120),
            })
        );

        assert_eq!(
            classify_billing_pressure(403, &headers, &body("in_flight_budget_exhausted", "120")),
            None
        );
        assert_eq!(
            classify_billing_pressure(402, &headers, &body("in_flight_budget_exhausted", "x")),
            Some(LlmErrorKind::BillingPressure {
                reason: BillingPressureReason::InFlightBudgetExhausted,
                retry_after_secs: None,
            })
        );
        // A 402 with an unknown, missing, or unparseable reason is still a
        // credit shortfall, never an unclassified error.
        let affordability = json!({"error": {
            "message": "This request requires more credits, or fewer max_tokens. You requested up to 32000 tokens, but can only afford 1234.",
            "code": 402,
        }})
        .to_string();
        for error_body in [
            body("unknown", "120"),
            affordability,
            "not json".to_string(),
        ] {
            let expected_retry = error_body.contains("unknown").then_some(120);
            assert_eq!(
                classify_billing_pressure(402, &headers, &error_body),
                Some(LlmErrorKind::BillingPressure {
                    reason: BillingPressureReason::InsufficientCredits,
                    retry_after_secs: expected_retry,
                }),
                "{error_body}"
            );
        }
    }
    fn base_config(model: &str) -> LlmCallConfig {
        LlmCallConfig::new(model)
    }

    #[test]
    fn decoration_preserves_the_request_and_complete_plugin_contract() {
        let web = |max_results, search_prompt: Option<&str>| OpenRouterWebSearchPlugin {
            max_results,
            search_prompt: search_prompt.map(str::to_owned),
        };
        for (plugins, expected_plugins) in [
            (None, None),
            (Some(OpenRouterPluginConfig::default()), None),
            (
                Some(OpenRouterPluginConfig {
                    web: Some(web(None, None)),
                    file: None,
                }),
                Some(json!([{"id":"web"}])),
            ),
            (
                Some(OpenRouterPluginConfig {
                    web: Some(web(Some(3), Some("find docs"))),
                    file: None,
                }),
                Some(json!([{"id":"web","max_results":3,"search_prompt":"find docs"}])),
            ),
            (
                Some(OpenRouterPluginConfig {
                    web: None,
                    file: Some(OpenRouterFilePlugin {}),
                }),
                Some(json!([{"id":"file"}])),
            ),
            (
                Some(OpenRouterPluginConfig {
                    web: Some(web(Some(1), None)),
                    file: Some(OpenRouterFilePlugin {}),
                }),
                Some(json!([{"id":"web","max_results":1},{"id":"file"}])),
            ),
        ] {
            let mut config = base_config("vendor/model");
            insert_routing_option(
                &mut config.driver_options,
                &OpenRouterRoutingConfig {
                    plugins,
                    ..Default::default()
                },
            );
            let mut body = json!({"model":"vendor/model","input":[{"role":"user","content":"hello"}],"tools":[{"type":"function","name":"lookup"}],"stream":true});
            OpenRouterRequestExtension
                .decorate(&mut body, &config)
                .unwrap();
            let mut expected = json!({"model":"vendor/model","input":[{"role":"user","content":"hello"}],"tools":[{"type":"function","name":"lookup"}],"stream":true,"reasoning":{"exclude":true}});
            if let Some(plugins) = expected_plugins {
                expected["plugins"] = plugins;
            }
            assert_eq!(body, expected);
        }
    }

    #[test]
    fn reset_wait_handles_seconds_milliseconds_rounding_and_expiry() {
        for (reset, now, expected) in [
            (0, 1_700_000_000, None),
            (1_699_999_999, 1_700_000_000, None),
            (1_700_000_000, 1_700_000_000, None),
            (1_700_000_001, 1_700_000_000, Some(1)),
            (1_700_000_060, 1_700_000_000, Some(60)),
            (1_700_000_000_000, 1_700_000_000, None),
            (1_700_000_000_001, 1_700_000_000, Some(1)),
            (1_700_000_000_999, 1_700_000_000, Some(1)),
            (1_700_000_060_000, 1_700_000_000, Some(60)),
            (999_999_999_999, 999_999_999, Some(999_000_000_000)),
            (1_000_000_000_000, 999_999_999, Some(1)),
            (u64::MAX, 0, Some(18_446_744_073_709_552)),
        ] {
            assert_eq!(
                reset_wait_secs(reset, now),
                expected,
                "reset={reset}, now={now}"
            );
        }
    }

    #[test]
    fn rate_limit_sources_obey_precedence_and_preserve_existing_retry_budget() {
        let body = r#"{"error":{"metadata":{"headers":{"X-RateLimit-Remaining":" 0 ","X-RateLimit-Reset":" 1 "}}}}"#;
        for transport in [None, Some(" "), Some("7")] {
            let mut headers = HeaderMap::new();
            if let Some(value) = transport {
                headers.insert(
                    X_RATE_LIMIT_REMAINING_HEADER,
                    HeaderValue::from_str(value).unwrap(),
                );
                headers.insert(X_RATE_LIMIT_RESET_HEADER, HeaderValue::from_static(" "));
            }
            let mut info = RateLimitInfo {
                retry_after_secs: Some(9),
                tokens_remaining: Some(32),
                tokens_reset: Some("10s".into()),
                limit_type: Some(RateLimitType::InputTokens),
                ..Default::default()
            };
            OpenRouterRequestExtension.update_rate_limit_info(&mut info, &headers, body);
            assert_eq!(
                info.requests_remaining,
                Some(if transport == Some("7") { 7 } else { 0 })
            );
            assert_eq!(info.requests_reset.as_deref(), Some("1"));
            assert_eq!(info.retry_after_secs, Some(9));
            assert_eq!(info.tokens_remaining, Some(32));
            assert_eq!(info.tokens_reset.as_deref(), Some("10s"));
            assert_eq!(
                info.limit_type,
                Some(if transport == Some("7") {
                    RateLimitType::InputTokens
                } else {
                    RateLimitType::Requests
                })
            );
        }
        // Both supported timestamp encodings must reach the retry policy through either source.
        for millis in [false, true] {
            for in_body in [false, true] {
                let before = unix_epoch_secs().unwrap();
                let reset = if millis {
                    (before + 60) * 1000
                } else {
                    before + 60
                };
                let value = reset.to_string();
                let mut headers = HeaderMap::new();
                let body = if in_body {
                    json!({"error":{"metadata":{"headers":{"x-RaTeLiMiT-remaining":"0","x-RaTeLiMiT-reset":value}}}}).to_string()
                } else {
                    headers.insert(X_RATE_LIMIT_REMAINING_HEADER, HeaderValue::from_static("0"));
                    headers.insert(
                        X_RATE_LIMIT_RESET_HEADER,
                        HeaderValue::from_str(&value).unwrap(),
                    );
                    String::new()
                };
                let mut info = RateLimitInfo::default();
                OpenRouterRequestExtension.update_rate_limit_info(&mut info, &headers, &body);
                let after = unix_epoch_secs().unwrap();
                let wait = info
                    .retry_after_secs
                    .expect("future reset reaches retry policy");
                assert!(((before + 60).saturating_sub(after)..=60).contains(&wait));
                assert_eq!(info.requests_remaining, Some(0));
                assert_eq!(info.requests_reset, Some(value));
                assert_eq!(info.limit_type, Some(RateLimitType::Requests));
                assert_eq!(info.tokens_remaining, None);
                assert_eq!(info.tokens_reset, None);
            }
        }
    }

    #[test]
    fn absent_blank_or_malformed_rate_metadata_cannot_invent_a_retry() {
        for body in [
            "",
            "not JSON",
            "null",
            r#"{"error":{}}"#,
            r#"{"error":{"metadata":{"headers":{"X-RateLimit-Remaining":0,"X-RateLimit-Reset":1}}}}"#,
            r#"{"error":{"metadata":{"headers":{"X-RateLimit-Remaining":" ","X-RateLimit-Reset":"\t"}}}}"#,
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(X_RATE_LIMIT_REMAINING_HEADER, HeaderValue::from_static(" "));
            headers.insert(X_RATE_LIMIT_RESET_HEADER, HeaderValue::from_static("\t"));
            let mut info = RateLimitInfo::default();
            OpenRouterRequestExtension.update_rate_limit_info(&mut info, &headers, body);
            assert_eq!(info.requests_remaining, None);
            assert_eq!(info.requests_reset, None);
            assert_eq!(info.retry_after_secs, None);
            assert_eq!(info.limit_type, None);
            assert_eq!(info.tokens_remaining, None);
            assert_eq!(info.tokens_reset, None);
        }
    }

    #[test]
    fn native_search_extension_swaps_only_the_search_tool() {
        use everruns_contracts::native_web_search::NativeWebSearch;
        let search_tool = everruns_contracts::ToolDefinition::function(
            "web_search",
            "Search the web",
            json!({"type": "object"}),
        );
        let mut config = base_config("anthropic/claude-opus-5-5");
        config.tools = vec![search_tool.clone()];
        config.metadata.insert("session_id".into(), "s_1".into());
        let (key, value) = NativeWebSearch {
            provider: "auto".into(),
            ..Default::default()
        }
        .to_driver_option();
        config.driver_options.insert(key, value);
        let mut body = json!({
            "model": "anthropic/claude-opus-5-5",
            "tools": [
                {"type": "function", "name": "web_search", "parameters": {}},
                {"type": "function", "name": "lookup", "parameters": {}}
            ]
        });
        OpenRouterNativeWebSearchExtension
            .decorate(&mut body, &config)
            .unwrap();
        assert_eq!(body["tools"][0]["name"], "lookup");
        assert_eq!(body["tools"][1]["type"], "openrouter:web_search");
        assert_eq!(body["tools"][1]["parameters"]["engine"], "native");
        // Nothing else of the full extension: no session id, no routing.
        assert!(body.get("session_id").is_none());
        assert_eq!(body.as_object().unwrap().len(), 2);

        // A model OpenRouter has no vendor search for keeps the function tool.
        let mut config = base_config("mistralai/mistral-large-4");
        config.tools = vec![search_tool];
        config
            .driver_options
            .extend([NativeWebSearch::default().to_driver_option()]);
        let mut body = json!({"tools": [{"type": "function", "name": "web_search"}]});
        OpenRouterNativeWebSearchExtension
            .decorate(&mut body, &config)
            .unwrap();
        assert_eq!(body["tools"][0]["type"], "function");
    }
}
