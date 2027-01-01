use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

#[cfg(feature = "openapi")]
use utoipa::ToSchema;

pub mod codes {
    pub const BUDGET_EXHAUSTED: &str = "budget_exhausted";
    pub const BUDGET_PAUSED: &str = "budget_paused";
    pub const MODEL_UNAVAILABLE: &str = "model_unavailable";
    pub const MODEL_NOT_CONFIGURED: &str = "model_not_configured";
    pub const REQUEST_TOO_LARGE: &str = "request_too_large";
    pub const PROVIDER_RATE_LIMITED: &str = "provider_rate_limited";
    /// Subscription/plan usage limit was reached (e.g. ChatGPT/Codex
    /// `usage_limit_reached`). Distinct from `provider_rate_limited` (a short
    /// transient throttle) because the reset is far in the future (hours) and
    /// carries a concrete `resets_at` timestamp, and distinct from
    /// `provider_quota_exhausted` (billing/credits) because it recovers on its
    /// own at the reset time without operator action.
    pub const PROVIDER_USAGE_LIMIT_REACHED: &str = "provider_usage_limit_reached";
    pub const PROVIDER_MISCONFIGURED: &str = "provider_misconfigured";
    /// Provider account is out of credits/quota (billing). Distinct from
    /// `provider_misconfigured` (bad/missing API key) so operators can tell
    /// "top up the account" apart from "fix the key".
    pub const PROVIDER_QUOTA_EXHAUSTED: &str = "provider_quota_exhausted";
    /// The provider account has not completed a confirmation the model
    /// requires (OpenRouter's 18+ age verification is the canonical case).
    /// Distinct from `provider_misconfigured` (the key is fine) and from
    /// `provider_quota_exhausted` (nothing is owed): it clears only when the
    /// account holder visits the provider's settings page, so the error
    /// carries that URL rather than pointing at support.
    pub const PROVIDER_ATTESTATION_REQUIRED: &str = "provider_attestation_required";
    pub const MODEL_REFUSAL: &str = "model_refusal";
    pub const PROVIDER_UNAVAILABLE: &str = "provider_unavailable";
    /// The run failed for a reason no other code names. The error carries
    /// `reference` (the turn ID, which the server logs with the cause) and, at
    /// standard disclosure, `retryable`.
    pub const PROCESSING_ERROR: &str = "processing_error";
    /// The provider refused the request itself (a 4xx that is neither the key,
    /// the quota, a limit nor the size), so sending it again changes nothing.
    pub const PROVIDER_REQUEST_REJECTED: &str = "provider_request_rejected";
    /// The provider answered, but the answer could not be used: it broke off
    /// or was empty.
    pub const PROVIDER_RESPONSE_INVALID: &str = "provider_response_invalid";
    /// The storage behind the run did not answer. Nothing is wrong with the
    /// message or the agent.
    pub const STORAGE_UNAVAILABLE: &str = "storage_unavailable";
    /// Provider-held session state is gone. Nothing emits this since the
    /// OpenAI Agents API backend was removed; kept so recorded events that
    /// carry the code still render.
    pub const PROVIDER_SESSION_UNAVAILABLE: &str = "provider_session_unavailable";
    pub const DEPENDENCY_UNAVAILABLE: &str = "dependency_unavailable";
    pub const INVALID_TOOL_SCHEMA: &str = "invalid_tool_schema";
    pub const MAX_ITERATIONS: &str = "max_iterations";
    pub const SOFT_LIMIT_REACHED: &str = "soft_limit_reached";
    /// A `user_prompt_submit` hook rejected the inbound user message.
    pub const BLOCKED_BY_HOOK: &str = "blocked_by_hook";
    /// Compaction could not summarize earlier history: the summary model's
    /// answer was cut off, empty, or asked for tools, even after its retry
    /// with more output room. History is unchanged; the turn did not run.
    pub const CONTEXT_SUMMARY_FAILED: &str = "context_summary_failed";
}

/// Prefix of the engine error a rejected continuity summary fails the turn
/// with. [`classify_runtime_error_message`] maps it to
/// [`codes::CONTEXT_SUMMARY_FAILED`].
pub const CONTEXT_SUMMARY_FAILED_PREFIX: &str = "Context summary failed:";

pub type UserFacingErrorFields = BTreeMap<String, Value>;

/// Message/event metadata keys used to track error disclosure decisions.
pub mod metadata_keys {
    /// Disclosure mode applied when the error surfaced ("generic" | "standard" | "detailed").
    pub const ERROR_DISCLOSURE: &str = "error_disclosure";
    /// The classified error code before disclosure was applied. Differs from
    /// `error_code` only in `generic` mode, where the displayed code collapses
    /// to `processing_error`.
    pub const SOURCE_ERROR_CODE: &str = "source_error_code";
}

/// How much detail about a run-blocking error is shown to session viewers.
///
/// Ordering matters: variants are declared least → most disclosing so that
/// per-message control overrides can be clamped with `min` against the
/// capability-configured ceiling.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub enum ErrorDisclosure {
    /// Collapse every blocking error into one generic, localizable message
    /// (`processing_error`, no fields). For public-facing agents.
    Generic,
    /// Stable error code + structured interpolation fields. Current default.
    #[default]
    Standard,
    /// Standard plus a `detail` field carrying the underlying driver error
    /// text. For trusted surfaces such as coding-agent harnesses.
    Detailed,
}

impl ErrorDisclosure {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "generic" => Some(ErrorDisclosure::Generic),
            "standard" => Some(ErrorDisclosure::Standard),
            "detailed" => Some(ErrorDisclosure::Detailed),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            ErrorDisclosure::Generic => "generic",
            ErrorDisclosure::Standard => "standard",
            ErrorDisclosure::Detailed => "detailed",
        }
    }
}

/// Maximum length of the `detail` field attached in `Detailed` mode. Provider
/// error bodies are normally short; this guards against pathological payloads
/// bloating messages and events.
const DETAIL_MAX_CHARS: usize = 1000;

/// Provider quota/billing-exhaustion patterns shared by the string classifier
/// and the driver-boundary semantic classifier (`LlmErrorKind`).
pub fn is_provider_quota_message(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("insufficient_quota")
        || lower.contains("insufficient quota")
        || lower.contains("exceeded your current quota")
        || lower.contains("credit_balance_exhausted")
        || lower.contains("credit balance is too low")
        // OpenRouter 402: "This request requires more credits, or fewer
        // max_tokens. You requested up to X tokens, but can only afford Y."
        || lower.contains("requires more credits")
        || lower.contains("can only afford")
}

/// Subscription/plan usage-limit patterns shared by the string classifier and
/// the transient-retry gate. These recover only at a future reset time (hours
/// away), so unlike an ordinary 429 they must not be retried within the driver
/// backoff window nor collapsed into the "wait a moment" rate-limit copy.
///
/// The canonical shape is the ChatGPT/Codex `429` body
/// (`{"error":{"type":"usage_limit_reached", ...}}`), but the match is kept
/// provider-agnostic so any driver surfacing the same wording is covered.
pub fn is_usage_limit_message(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("subscription_sharing_usage_limit_exceeded")
        || lower.contains("usage_limit_reached")
        || lower.contains("usage limit reached")
        || lower.contains("usage limit has been reached")
        || lower.contains("openrouter_free_tier_daily")
        || lower.contains("free-models-per-day")
}

/// Extract the absolute reset time (`resets_at`, unix seconds) from a usage-limit
/// error body when present. Prefers the absolute `resets_at` field over the
/// relative `resets_in_seconds` because this classifier is clock-free and callers
/// want a stable timestamp they can render in the viewer's timezone.
#[expect(
    clippy::expect_used,
    reason = "Built-in constant regexes must compile; invalid syntax is a programming error"
)]
pub fn parse_usage_limit_reset_at(message: &str) -> Option<i64> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r#""resets_at"\s*:\s*(?P<resets_at>\d{9,})"#).expect("valid resets_at regex")
    });
    if let Some(reset) = re.captures(message).and_then(|c| c.name("resets_at")) {
        return reset.as_str().parse::<i64>().ok();
    }
    // OpenRouter embeds its absolute reset header in the error metadata in
    // milliseconds. The usage-limit classifier keeps minute limits transient.
    static HEADER_RE: OnceLock<Regex> = OnceLock::new();
    let header_re = HEADER_RE.get_or_init(|| {
        Regex::new(r#"(?i)"X-RateLimit-Reset"\s*:\s*"?(?P<millis>\d{13,})"#)
            .expect("valid rate limit reset regex")
    });
    header_re
        .captures(message)?
        .name("millis")?
        .as_str()
        .parse::<i64>()
        .ok()
        .map(|millis| millis / 1000)
}

/// Sentence OpenRouter puts in the human-readable half of an attestation-gate
/// refusal. Matched case-insensitively as the second detection signal, so a
/// gate reported without the `metadata` block is still recognized.
const ATTESTATION_GATE_SENTENCE: &str = "requires you to complete the following before use";

/// Where the account holder clears OpenRouter attestations. Used only when the
/// provider's own message carries no URL — every observed payload does, but the
/// error is worth nothing to a reader without somewhere to go.
const ATTESTATION_CONFIRM_URL_FALLBACK: &str = "https://openrouter.ai/settings/preferences";

/// Bounds on the provider-supplied halves of an attestation gate. Both values
/// are rendered verbatim into every session viewer's transcript, so the payload
/// does not get to decide how much of it lands there. A URL longer than this,
/// or a gate type longer than `MAX_TYPE_CHARS`, is dropped rather than
/// truncated: half a URL is worse than the fallback, and a truncated gate name
/// is not a gate name.
const MAX_CONFIRM_URL_CHARS: usize = 300;
const MAX_ATTESTATION_TYPES: usize = 8;
const MAX_TYPE_CHARS: usize = 64;

/// A provider account attestation gate: the request is refused until the
/// account completes one or more confirmations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttestationRequirement {
    /// One entry per missing confirmation (e.g. `age_18plus`). Deliberately
    /// `String` rather than an enum: providers add gates without notice, and
    /// an unknown safe identifier must still reach the reader verbatim.
    pub missing_types: Vec<String>,
    /// Page where the account holder completes the confirmations.
    pub confirm_url: String,
}

impl AttestationRequirement {
    /// A requirement with nothing parsed out of the body — the reader still
    /// gets the confirmation page, which is the actionable half.
    pub fn fallback() -> Self {
        Self {
            missing_types: Vec::new(),
            confirm_url: ATTESTATION_CONFIRM_URL_FALLBACK.to_string(),
        }
    }

    /// Attach this requirement's interpolation fields to a user-facing error.
    /// `missing_types` is omitted rather than sent empty, so a consumer can
    /// tell "no list in the payload" from "an empty list".
    pub fn apply_fields(self, error: UserFacingError) -> UserFacingError {
        let error = error.with_field("confirm_url", self.confirm_url);
        if self.missing_types.is_empty() {
            error
        } else {
            error.with_field("missing_types", self.missing_types)
        }
    }
}

/// Parse an attestation gate out of a provider error body.
///
/// The canonical shape is OpenRouter's `403`:
///
/// ```json
/// {"error":{"message":"This model requires you to complete the following before
///   use: 18+ age confirmation. Confirm at https://openrouter.ai/settings/preferences.",
///   "code":403,"metadata":{"missing_attestation_types":["age_18plus"], …}}}
/// ```
///
/// Matching is driven by the body rather than the HTTP status, the same way
/// [`is_provider_quota_message`] is: a status alone cannot tell this gate apart
/// from an ordinary `403`, and a provider that reports the same gate under a
/// different status should still be recognized. A `403` carrying neither the
/// `missing_attestation_types` list nor the gate sentence does not match.
pub fn parse_attestation_requirement(message: &str) -> Option<AttestationRequirement> {
    // Bodies reach this classifier both raw and JSON-escaped, because a
    // provider error nested inside another JSON envelope arrives with `\"` and
    // `\/` intact. Undoing those two escapes first lets one parser cover both
    // shapes; text without escapes is unchanged by it.
    let message = message.replace("\\\"", "\"").replace("\\/", "/");
    let missing_types = attestation_missing_types(&message);
    let lower = message.to_ascii_lowercase();
    if !missing_types
        .as_ref()
        .is_some_and(|(_, has_declared_types)| *has_declared_types)
        && !lower.contains(ATTESTATION_GATE_SENTENCE)
    {
        return None;
    }
    Some(AttestationRequirement {
        missing_types: missing_types.map(|(types, _)| types).unwrap_or_default(),
        confirm_url: attestation_confirm_url(&message, &lower)
            .unwrap_or_else(|| ATTESTATION_CONFIRM_URL_FALLBACK.to_string()),
    })
}

/// Whether a provider error body reports an account attestation gate.
pub fn is_attestation_required_message(message: &str) -> bool {
    parse_attestation_requirement(message).is_some()
}

#[expect(
    clippy::expect_used,
    reason = "Built-in constant regexes must compile; invalid syntax is a programming error"
)]
fn attestation_missing_types(message: &str) -> Option<(Vec<String>, bool)> {
    static LIST: OnceLock<Regex> = OnceLock::new();
    static ITEM: OnceLock<Regex> = OnceLock::new();
    let list = LIST.get_or_init(|| {
        Regex::new(r#""missing_attestation_types"\s*:\s*\[(?P<types>[^\]]*)\]"#)
            .expect("valid missing_attestation_types regex")
    });
    let item =
        ITEM.get_or_init(|| Regex::new(r#""([^"]*)""#).expect("valid attestation type regex"));
    let types = list.captures(message)?.name("types")?.as_str();
    let mut declared_types = item
        .captures_iter(types)
        .map(|captures| captures[1].to_string())
        .filter(|attestation_type| !attestation_type.is_empty())
        .peekable();
    let has_declared_types = declared_types.peek().is_some();
    let safe_types = declared_types
        // THREAT[TM-WEB-018] These strings come from the provider and are
        // rendered into every session viewer's transcript, so the payload
        // decides neither their markup nor how much content arrives.
        .filter(|attestation_type| {
            attestation_type.chars().count() <= MAX_TYPE_CHARS
                && attestation_type.chars().all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.' | ':')
                })
        })
        .take(MAX_ATTESTATION_TYPES)
        .collect();
    Some((safe_types, has_declared_types))
}

/// The confirmation page URL, searched from the gate sentence onward so a URL
/// in the driver's own error prefix (an endpoint, a docs link) can never be
/// mistaken for it. `lower` is the caller's ASCII-lowercased `message`, whose
/// byte offsets line up with it exactly.
#[expect(
    clippy::expect_used,
    reason = "Built-in constant regexes must compile; invalid syntax is a programming error"
)]
fn attestation_confirm_url(message: &str, lower: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    // THREAT[TM-WEB-018] The scheme is pinned to http(s) here, not just where
    // the UI renders it: this URL is provider-controlled and this is the point
    // at which it stops being an opaque blob and becomes something a reader is
    // told to visit.
    let re = RE
        .get_or_init(|| Regex::new(r#"https?://[^\s"'\\<>)]+"#).expect("valid confirm url regex"));
    let from = lower.find(ATTESTATION_GATE_SENTENCE).unwrap_or(0);
    let url = re
        .find(&message[from..])?
        .as_str()
        .trim_end_matches(['.', ',', ';', ':']);
    (!url.is_empty() && url.chars().count() <= MAX_CONFIRM_URL_CHARS).then(|| url.to_string())
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct UserFacingError {
    pub code: String,
    #[serde(default, skip_serializing_if = "UserFacingErrorFields::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub fields: UserFacingErrorFields,
}

#[derive(Debug, Clone, Default)]
pub struct UserFacingErrorContext {
    pub provider: Option<String>,
    pub model_id: Option<String>,
    pub retry_after: Option<u64>,
}

impl UserFacingErrorContext {
    pub fn with_provider(mut self, provider: impl Into<String>) -> Self {
        self.provider = Some(provider.into());
        self
    }

    pub fn with_model_id(mut self, model_id: impl Into<String>) -> Self {
        self.model_id = Some(model_id.into());
        self
    }

    pub fn with_retry_after(mut self, retry_after: u64) -> Self {
        self.retry_after = Some(retry_after);
        self
    }
}

impl UserFacingError {
    pub fn new(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            fields: UserFacingErrorFields::new(),
        }
    }

    pub fn with_field<T: Serialize>(mut self, key: impl Into<String>, value: T) -> Self {
        let value = serde_json::to_value(value).unwrap_or(Value::Null);
        if !value.is_null() {
            self.fields.insert(key.into(), value);
        }
        self
    }

    pub fn with_optional_field<T: Serialize>(
        self,
        key: impl Into<String>,
        value: Option<T>,
    ) -> Self {
        match value {
            Some(value) => self.with_field(key, value),
            None => self,
        }
    }

    /// Add what lets someone find the cause in the server's logs: the turn ID
    /// they were logged with. Only for codes that do not name the cause
    /// themselves. Applied after disclosure, because the ID says nothing about
    /// the failure and a reader who sees no detail needs it most.
    pub fn with_reference(self, turn_id: crate::typed_id::TurnId) -> Self {
        match self.code.as_str() {
            codes::PROCESSING_ERROR | codes::STORAGE_UNAVAILABLE => {
                self.with_field("reference", turn_id.to_string())
            }
            _ => self,
        }
    }

    pub fn error_fields(&self) -> Option<UserFacingErrorFields> {
        (!self.fields.is_empty()).then_some(self.fields.clone())
    }

    pub fn apply_to_event_fields(
        &self,
        error_code: &mut Option<String>,
        error_fields: &mut Option<UserFacingErrorFields>,
    ) {
        *error_code = Some(self.code.clone());
        *error_fields = self.error_fields();
    }

    pub fn apply_to_message_metadata(&self, metadata: &mut HashMap<String, Value>) {
        metadata.insert("error_code".to_string(), Value::String(self.code.clone()));
        if let Some(fields) = self.error_fields() {
            metadata.insert(
                "error_fields".to_string(),
                serde_json::to_value(fields).unwrap_or(Value::Null),
            );
        } else {
            // Reusing a metadata map must not retain fields from an older,
            // more detailed error after disclosure has removed them.
            metadata.remove("error_fields");
        }
    }

    /// Apply an error-disclosure mode, returning the error as it should be
    /// shown to session viewers. The original (source) error stays available
    /// to the caller for tracking metadata.
    ///
    /// - `Generic` collapses to `processing_error` with no fields.
    /// - `Standard` returns the error unchanged.
    /// - `Detailed` attaches `detail` (the underlying driver error text,
    ///   truncated) as an extra interpolation field.
    pub fn apply_disclosure(&self, mode: ErrorDisclosure, detail: Option<&str>) -> UserFacingError {
        match mode {
            ErrorDisclosure::Generic => UserFacingError::new(codes::PROCESSING_ERROR),
            ErrorDisclosure::Standard => self.clone(),
            ErrorDisclosure::Detailed => {
                let detail = detail.map(str::trim).filter(|d| !d.is_empty());
                match detail {
                    Some(detail) => self
                        .clone()
                        .with_field("detail", truncate_chars(detail, DETAIL_MAX_CHARS)),
                    None => self.clone(),
                }
            }
        }
    }

    /// Record disclosure tracking metadata on a message: the mode that was
    /// applied and the pre-disclosure (source) error code.
    pub fn apply_disclosure_to_message_metadata(
        metadata: &mut HashMap<String, Value>,
        mode: ErrorDisclosure,
        source_code: &str,
    ) {
        metadata.insert(
            metadata_keys::ERROR_DISCLOSURE.to_string(),
            Value::String(mode.as_str().to_string()),
        );
        metadata.insert(
            metadata_keys::SOURCE_ERROR_CODE.to_string(),
            Value::String(source_code.to_string()),
        );
    }

    pub fn fallback_message(&self) -> String {
        self.base_fallback_message()
    }

    fn base_fallback_message(&self) -> String {
        match self.code.as_str() {
            codes::BUDGET_EXHAUSTED => budget_exhausted_message(&self.fields),
            codes::BUDGET_PAUSED => budget_paused_message(&self.fields),
            codes::SOFT_LIMIT_REACHED => string_field(&self.fields, "message")
                .unwrap_or("Soft limit reached.")
                .to_string(),
            codes::MODEL_UNAVAILABLE => {
                if let Some(model_id) = string_field(&self.fields, "model_id") {
                    format!(
                        "The model `{}` is not available. It may have been removed, renamed, or your API key may not have access to it. Please select a different model.",
                        model_id
                    )
                } else {
                    "The selected model is not available. Please select a different model."
                        .to_string()
                }
            }
            codes::MODEL_NOT_CONFIGURED => {
                "No model is configured for this chat. Choose a model or configure a default model, then try again."
                    .to_string()
            }
            codes::REQUEST_TOO_LARGE => {
                "The conversation has become too long for the model to process. Please start a new session or reduce the context size.".to_string()
            }
            codes::PROVIDER_RATE_LIMITED => rate_limited_message(&self.fields),
            codes::PROVIDER_USAGE_LIMIT_REACHED => usage_limit_reached_message(&self.fields),
            codes::PROVIDER_MISCONFIGURED => {
                "The AI provider is not set up correctly. Ask an administrator to check the provider in Models."
                    .to_string()
            }
            codes::PROVIDER_QUOTA_EXHAUSTED => quota_exhausted_message(&self.fields),
            codes::PROVIDER_ATTESTATION_REQUIRED => attestation_required_message(&self.fields),
            codes::MODEL_REFUSAL => {
                "The model declined this request.".to_string()
            }
            codes::PROVIDER_UNAVAILABLE => {
                "The AI provider is experiencing issues. Please try again shortly.".to_string()
            }
            codes::PROVIDER_SESSION_UNAVAILABLE => {
                "The AI provider no longer holds this session's remote state. Send your message again to continue in a new provider session, which starts from the recent conversation in this session's record."
                    .to_string()
            }
            codes::DEPENDENCY_UNAVAILABLE => {
                let what = string_field(&self.fields, "dependency").unwrap_or("agent or harness");
                let state = string_field(&self.fields, "state").unwrap_or("archived or deleted");
                let next = if state == "deleted" { "Start" } else { "Restore it, or start" };
                format!(
                    "This chat's {what} was {state}, so it cannot run. {next} a chat with another agent."
                )
            }
            codes::CONTEXT_SUMMARY_FAILED => {
                "The conversation history had to be summarized before this turn, but the model's summary came back cut off or empty, even after a retry with more room. Nothing was lost. Send the message again to retry, or use a model with a larger output limit for summaries."
                    .to_string()
            }
            codes::INVALID_TOOL_SCHEMA => {
                "A connected tool uses an input schema that this model provider does not support. Update the integration or choose a different model provider, then try again."
                    .to_string()
            }
            codes::PROVIDER_REQUEST_REJECTED => {
                "The AI provider did not accept this request, and sending it again will not help. Choose another model, or ask an administrator to check the model's settings."
                    .to_string()
            }
            codes::PROVIDER_RESPONSE_INVALID => {
                "The AI provider's answer broke off or came back empty. Send the message again. If it keeps happening, choose another model."
                    .to_string()
            }
            codes::STORAGE_UNAVAILABLE => with_reference_line(
                "The storage behind this chat did not answer, so the turn stopped. Send the message again shortly.",
                &self.fields,
            ),
            _ => processing_error_message(&self.fields),
        }
    }
}

fn processing_error_message(fields: &UserFacingErrorFields) -> String {
    let next = if fields.get("retryable").and_then(Value::as_bool) == Some(false) {
        "Something failed on the server, and sending the message again will not help. Ask an administrator to look at the server logs."
    } else {
        "Something failed on the server, so the turn stopped. Send the message again. If it fails again, ask an administrator to look at the server logs."
    };
    with_reference_line(next, fields)
}

fn with_reference_line(message: &str, fields: &UserFacingErrorFields) -> String {
    match string_field(fields, "reference") {
        Some(reference) => format!("{message} Reference: {reference}"),
        None => message.to_string(),
    }
}

fn rate_limited_message(fields: &UserFacingErrorFields) -> String {
    let in_flight = string_field(fields, "reason")
        == Some(crate::provider_limit::IN_FLIGHT_BUDGET_EXHAUSTED_REASON);
    let auto_retry = fields.get("auto_retry").and_then(Value::as_bool) == Some(true);
    let retry_after = fields.get("retry_after").and_then(Value::as_u64);
    let head = if in_flight {
        "The AI provider's in-flight spending limit is reached."
    } else {
        "Rate limited by the AI provider."
    };
    match (auto_retry, retry_after) {
        (true, Some(secs)) => format!("{head} Retrying automatically in about {secs}s."),
        (true, None) => format!("{head} Retrying automatically shortly."),
        (false, _) => format!("{head} Please wait a moment."),
    }
}

fn quota_exhausted_message(fields: &UserFacingErrorFields) -> String {
    let requested = fields.get("requested_max_tokens").and_then(Value::as_u64);
    let affordable = fields.get("affordable_tokens").and_then(Value::as_u64);
    let message = match (requested, affordable) {
        (Some(requested), Some(affordable)) => format!(
            "The AI provider account is out of credits for this request: it asked for up to {requested} output tokens, but the balance covers {affordable}. Add credits or lower the max output tokens to continue."
        ),
        _ => "The AI provider account is out of credits or quota. Add credits or raise the provider account limits to continue."
            .to_string(),
    };
    // Set by the engine when it scheduled checks for credits (credit_shortfall).
    if bool_field(fields, "credit_wait") {
        format!(
            "{message} The work continues automatically once credits are back (checked for about 13 hours, less often as time goes on)."
        )
    } else {
        message
    }
}

pub fn classify_runtime_error_message(
    error: &str,
    context: &UserFacingErrorContext,
) -> UserFacingError {
    let normalized = trim_error_chain_prefixes(error).trim();
    let lower = normalized.to_ascii_lowercase();

    if let Some(fields) = parse_budget_exhausted_fields(normalized) {
        return UserFacingError {
            code: codes::BUDGET_EXHAUSTED.to_string(),
            fields,
        };
    }

    // "Budget ..." is the wording before usage policies; old event logs keep it.
    if normalized.starts_with("Budget exhausted.") || normalized.starts_with("Usage limit reached.")
    {
        return UserFacingError::new(codes::BUDGET_EXHAUSTED);
    }

    if normalized.starts_with("Budget exhausted (") {
        return UserFacingError::new(codes::BUDGET_EXHAUSTED);
    }

    if let Some(fields) = parse_budget_paused_fields(normalized) {
        return UserFacingError {
            code: codes::BUDGET_PAUSED.to_string(),
            fields,
        };
    }

    if normalized.starts_with("Budget paused.")
        || normalized.starts_with("Budget paused with ")
        || normalized.starts_with("Usage policy asks before continuing")
    {
        return UserFacingError::new(codes::BUDGET_PAUSED);
    }

    if normalized.starts_with("Budget paused (") || normalized.starts_with("Soft limit reached.") {
        return if normalized.starts_with("Soft limit reached.") {
            UserFacingError::new(codes::SOFT_LIMIT_REACHED).with_field("message", normalized)
        } else {
            UserFacingError::new(codes::BUDGET_PAUSED)
        };
    }

    if let Some(model_id) = normalized.strip_prefix("Model not available: ") {
        return UserFacingError::new(codes::MODEL_UNAVAILABLE).with_field("model_id", model_id);
    }

    if normalized.starts_with("Model not configured") || lower.contains("no model configured") {
        return UserFacingError::new(codes::MODEL_NOT_CONFIGURED);
    }

    // Before the context-length check: the message names history, not overflow.
    if normalized.contains(CONTEXT_SUMMARY_FAILED_PREFIX) {
        return UserFacingError::new(codes::CONTEXT_SUMMARY_FAILED)
            .with_optional_field("provider", context.provider.clone())
            .with_optional_field("model_id", context.model_id.clone());
    }

    if normalized.starts_with("Request too large:")
        || lower.contains("context length")
        || lower.contains("maximum context length")
    {
        return UserFacingError::new(codes::REQUEST_TOO_LARGE)
            .with_optional_field("provider", context.provider.clone())
            .with_optional_field("model_id", context.model_id.clone());
    }

    if is_invalid_tool_schema_message(&lower) {
        return UserFacingError::new(codes::INVALID_TOOL_SCHEMA)
            .with_optional_field("provider", context.provider.clone())
            .with_optional_field("model_id", context.model_id.clone())
            .with_optional_field("schema_path", extract_schema_path(normalized));
    }

    // Exhausted provider billing (OpenAI: HTTP 429 + `insufficient_quota`,
    // Anthropic: 400 + "credit balance is too low"). The "(429)" prefix would
    // otherwise route it to PROVIDER_RATE_LIMITED ("wait a moment"), but the
    // condition is non-transient and needs operator action (top up the
    // account or raise limits), so it gets its own code.
    if is_provider_quota_message(normalized) {
        return crate::provider_limit::apply_affordability_fields(
            UserFacingError::new(codes::PROVIDER_QUOTA_EXHAUSTED)
                .with_optional_field("provider", context.provider.clone())
                .with_optional_field("model_id", context.model_id.clone()),
            normalized,
        );
    }

    // Subscription/plan usage limit (e.g. ChatGPT/Codex `usage_limit_reached`).
    // Checked before the generic 429 branch below: the outer error text carries
    // "429 Too Many Requests", which would otherwise route it to the transient
    // "wait a moment" rate-limit copy. This condition instead recovers on its
    // own at `resets_at`, so it gets its own code and carries the reset time.
    if is_usage_limit_message(normalized) {
        return UserFacingError::new(codes::PROVIDER_USAGE_LIMIT_REACHED)
            .with_optional_field("provider", context.provider.clone())
            .with_optional_field("model_id", context.model_id.clone())
            .with_optional_field("resets_at", parse_usage_limit_reset_at(normalized));
    }

    // Provider account attestation gate (OpenRouter: HTTP 403 carrying
    // `missing_attestation_types`). Checked before the auth branch below: the
    // outer error text contains "(403)", which would route it to
    // PROVIDER_MISCONFIGURED — wrong twice over, because the API key is fine
    // and the only person who can clear the gate is the account holder, not
    // support. Checked before the 429 branch too, so a provider that reports
    // the gate under a throttling status still reaches the right copy.
    if let Some(requirement) = parse_attestation_requirement(normalized) {
        return requirement.apply_fields(
            UserFacingError::new(codes::PROVIDER_ATTESTATION_REQUIRED)
                .with_optional_field("provider", context.provider.clone())
                .with_optional_field("model_id", context.model_id.clone()),
        );
    }

    if lower.contains("(429)")
        || lower.contains("rate limit")
        || lower.contains("too many requests")
    {
        return UserFacingError::new(codes::PROVIDER_RATE_LIMITED)
            .with_optional_field("provider", context.provider.clone())
            .with_optional_field("model_id", context.model_id.clone())
            .with_optional_field("retry_after", context.retry_after);
    }

    if lower.contains("(401)") || lower.contains("(403)") {
        return UserFacingError::new(codes::PROVIDER_MISCONFIGURED)
            .with_optional_field("provider", context.provider.clone())
            .with_optional_field("model_id", context.model_id.clone());
    }

    if lower.contains("api key is required")
        || lower.contains("configure the api key")
        || lower.contains("api key missing")
        || lower.contains("missing api key")
        || lower.contains("invalid api key")
    {
        return UserFacingError::new(codes::PROVIDER_MISCONFIGURED)
            .with_optional_field("provider", context.provider.clone())
            .with_optional_field("model_id", context.model_id.clone());
    }

    if ["(500)", "(502)", "(503)", "(504)", "(529)"]
        .iter()
        .any(|code| lower.contains(code))
    {
        return UserFacingError::new(codes::PROVIDER_UNAVAILABLE)
            .with_optional_field("provider", context.provider.clone())
            .with_optional_field("model_id", context.model_id.clone());
    }

    UserFacingError::new(codes::PROCESSING_ERROR)
        .with_optional_field("provider", context.provider.clone())
        .with_optional_field("model_id", context.model_id.clone())
}

fn is_invalid_tool_schema_message(lower: &str) -> bool {
    lower.contains("invalid_function_parameters")
        || lower.contains("invalid function parameters")
        || (lower.contains("invalid json schema") && lower.contains("$.properties"))
        || lower.contains("invalid tool schema")
}

fn extract_schema_path(message: &str) -> Option<String> {
    let path = message.split_once("Found at ")?.1;
    let path = path
        .split(|character: char| character.is_whitespace() || character == '`')
        .next()?
        .trim_end_matches(['.', ',', ';', ':']);
    (path.starts_with('$')
        && path.len() <= 200
        && path.chars().all(|character| {
            character.is_ascii_alphanumeric()
                || matches!(character, '$' | '.' | '_' | '-' | '[' | ']')
        }))
    .then(|| path.to_string())
}

pub fn trim_error_chain_prefixes(error_chain: &str) -> &str {
    error_chain
        .trim()
        .trim_start_matches("InputAtom execution failed: ")
        .trim_start_matches("ReasonAtom execution failed: ")
        .trim_start_matches("ActAtom execution failed: ")
}

/// Render the copy for a subscription/plan usage-limit error. The `resets_at`
/// field (unix seconds) is rendered as a UTC fallback; clients localize it into
/// the viewer's timezone from the same raw field. When `auto_continue` is set —
/// added by the emit site only when an auto-continue capability is active — the
/// copy promises automatic resumption; otherwise it stays generic.
fn attestation_required_message(fields: &UserFacingErrorFields) -> String {
    let confirm_url =
        string_field(fields, "confirm_url").unwrap_or(ATTESTATION_CONFIRM_URL_FALLBACK);
    let missing_types = fields
        .get("missing_types")
        .and_then(Value::as_array)
        .map(|types| {
            types
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|list| !list.is_empty());
    match missing_types {
        Some(list) => format!(
            "The AI provider account has not completed a confirmation this model requires ({list}). Complete it at {confirm_url}, then try again."
        ),
        None => format!(
            "The AI provider account has not completed a confirmation this model requires. Complete it at {confirm_url}, then try again."
        ),
    }
}

fn usage_limit_reached_message(fields: &UserFacingErrorFields) -> String {
    let mut message = String::from("You're out of LLM usage limits.");

    if let Some(resets_at) = number_field(fields, "resets_at")
        && let Some(reset) = chrono::DateTime::from_timestamp(resets_at as i64, 0)
    {
        message.push_str(&format!(
            " Your usage limit resets at {}.",
            reset.format("%H:%M UTC on %b %-d")
        ));
    }

    if bool_field(fields, "auto_continue") {
        message.push_str(" We'll continue work automatically once it resets.");
    }

    message
}

fn budget_exhausted_message(fields: &UserFacingErrorFields) -> String {
    if let (Some(spent), Some(limit), Some(currency)) = (
        number_field(fields, "spent"),
        number_field(fields, "limit"),
        string_field(fields, "currency"),
    ) {
        let comparison = if spent > limit { "exceeded" } else { "reached" };
        return format!(
            "Usage limit reached. {:.2} {} spent {} the {:.2} {} limit. A usage policy stopped this work; raise its limit to continue.",
            spent, currency, comparison, limit, currency
        );
    }

    "Usage limit reached. A usage policy stopped this work; raise its limit to continue."
        .to_string()
}

fn budget_paused_message(fields: &UserFacingErrorFields) -> String {
    let spent = number_field(fields, "spent");
    let currency = string_field(fields, "currency");
    let soft_limit = number_field(fields, "soft_limit");

    match (spent, currency, soft_limit) {
        (Some(spent), Some(currency), Some(soft_limit)) => {
            let comparison = if spent > soft_limit {
                "exceeded"
            } else if spent >= soft_limit {
                "reached"
            } else {
                "with"
            };
            if comparison == "with" {
                format!(
                    "Usage policy asks before continuing, with {:.2} {} spent. Continue this turn or raise the limit.",
                    spent, currency
                )
            } else {
                format!(
                    "Usage policy asks before continuing. {:.2} {} spent {} the {:.2} {} ask point. Continue this turn or raise the limit.",
                    spent, currency, comparison, soft_limit, currency
                )
            }
        }
        (Some(spent), Some(currency), None) => format!(
            "Usage policy asks before continuing, with {:.2} {} spent. Continue this turn or raise the limit.",
            spent, currency
        ),
        _ => "Usage policy asks before continuing. Continue this turn or raise the limit."
            .to_string(),
    }
}

#[expect(
    clippy::expect_used,
    reason = "Built-in constant regexes must compile; invalid syntax is a programming error"
)]
fn parse_budget_exhausted_fields(message: &str) -> Option<UserFacingErrorFields> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(
            r"^(?:Budget exhausted|Usage limit reached)\. (?P<spent>\d+(?:\.\d+)?) (?P<currency>\S+) spent (?:reached|exceeded) the (?P<limit>\d+(?:\.\d+)?) \S+ limit\.",
        )
        .expect("valid budget exhausted regex")
    });
    let caps = re.captures(message)?;
    Some(
        UserFacingErrorFields::new()
            .with_number("spent", caps.name("spent")?.as_str())
            .with_number("limit", caps.name("limit")?.as_str())
            .with_string("currency", caps.name("currency")?.as_str()),
    )
}

#[expect(
    clippy::expect_used,
    reason = "Built-in constant regexes must compile; invalid syntax is a programming error"
)]
fn parse_budget_paused_fields(message: &str) -> Option<UserFacingErrorFields> {
    static SOFT_LIMIT_RE: OnceLock<Regex> = OnceLock::new();
    static SIMPLE_RE: OnceLock<Regex> = OnceLock::new();

    let soft_limit_re = SOFT_LIMIT_RE.get_or_init(|| {
        Regex::new(
            r"^(?:Budget paused|Usage policy asks before continuing)\. (?P<spent>\d+(?:\.\d+)?) (?P<currency>\S+) spent (?:reached|exceeded) the (?P<soft_limit>\d+(?:\.\d+)?) \S+ (?:soft limit|ask point)\.",
        )
        .expect("valid budget paused regex")
    });
    if let Some(caps) = soft_limit_re.captures(message) {
        return Some(
            UserFacingErrorFields::new()
                .with_number("spent", caps.name("spent")?.as_str())
                .with_number("soft_limit", caps.name("soft_limit")?.as_str())
                .with_string("currency", caps.name("currency")?.as_str()),
        );
    }

    let simple_re = SIMPLE_RE.get_or_init(|| {
        Regex::new(r"^(?:Budget paused with|Usage policy asks before continuing, with) (?P<spent>\d+(?:\.\d+)?) (?P<currency>\S+) spent\.")
            .expect("valid budget paused simple regex")
    });
    let caps = simple_re.captures(message)?;
    Some(
        UserFacingErrorFields::new()
            .with_number("spent", caps.name("spent")?.as_str())
            .with_string("currency", caps.name("currency")?.as_str()),
    )
}

fn string_field<'a>(fields: &'a UserFacingErrorFields, key: &str) -> Option<&'a str> {
    fields.get(key)?.as_str()
}

fn bool_field(fields: &UserFacingErrorFields, key: &str) -> bool {
    fields.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_string();
    }
    let truncated: String = value.chars().take(max_chars).collect();
    format!("{truncated}\u{2026}")
}

fn number_field(fields: &UserFacingErrorFields, key: &str) -> Option<f64> {
    match fields.get(key)? {
        Value::Number(number) => number.as_f64(),
        Value::String(value) => value.parse().ok(),
        _ => None,
    }
}

trait ErrorFieldsExt {
    fn with_string(self, key: &str, value: &str) -> Self;
    fn with_number(self, key: &str, value: &str) -> Self;
}

impl ErrorFieldsExt for UserFacingErrorFields {
    fn with_string(mut self, key: &str, value: &str) -> Self {
        self.insert(key.to_string(), Value::String(value.to_string()));
        self
    }

    fn with_number(mut self, key: &str, value: &str) -> Self {
        if let Ok(number) = value.parse::<f64>()
            && let Some(json_number) = serde_json::Number::from_f64(number)
        {
            self.insert(key.to_string(), Value::Number(json_number));
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn wire(error: &UserFacingError) -> Value {
        serde_json::to_value(error).unwrap()
    }
    fn context() -> UserFacingErrorContext {
        UserFacingErrorContext::default()
            .with_provider("provider")
            .with_model_id("model")
            .with_retry_after(7)
    }

    #[test]
    fn quota_classification_preserves_context_without_raw_payload_or_retry_delay() {
        for message in [
            "ReasonAtom execution failed: OpenAI API error (429): {\"error\":{\"type\":\"insufficient_quota\",\"message\":\"You exceeded your current quota\"}}",
            "LLM error: insufficient_quota: You exceeded your current quota.",
            "credit_balance_exhausted: secret=hidden",
            "Anthropic API error (400): Your credit balance is too low to access the Anthropic API.",
            "INSUFFICIENT QUOTA",
        ] {
            let error = classify_runtime_error_message(message, &context());
            assert_eq!(
                wire(&error),
                json!({"code":"provider_quota_exhausted","fields":{"provider":"provider","model_id":"model"}})
            );
            assert_eq!(
                error.fallback_message(),
                "The AI provider account is out of credits or quota. Add credits or raise the provider account limits to continue."
            );
            assert_eq!(
                wire(&classify_runtime_error_message(
                    message,
                    &UserFacingErrorContext::default()
                )),
                json!({"code":"provider_quota_exhausted"})
            );
        }
    }

    #[test]
    fn ordinary_classification_has_exact_code_and_allowed_context_fields() {
        for (message, expected) in [
            (
                "OpenAI API error (429): rate limit exceeded",
                json!({"code":"provider_rate_limited","fields":{"provider":"provider","model_id":"model","retry_after":7}}),
            ),
            (
                "LLM error: API key is required. Configure the API key in provider settings.",
                json!({"code":"provider_misconfigured","fields":{"provider":"provider","model_id":"model"}}),
            ),
            (
                "ReasonAtom execution failed: Model not configured",
                json!({"code":"model_not_configured"}),
            ),
            (
                "ActAtom execution failed: Model not available: retired-model",
                json!({"code":"model_unavailable","fields":{"model_id":"retired-model"}}),
            ),
            (
                "Request too large: context length",
                json!({"code":"request_too_large","fields":{"provider":"provider","model_id":"model"}}),
            ),
            (
                "provider error (503)",
                json!({"code":"provider_unavailable","fields":{"provider":"provider","model_id":"model"}}),
            ),
            (
                "unknown raw error secret=hidden",
                json!({"code":"processing_error","fields":{"provider":"provider","model_id":"model"}}),
            ),
        ] {
            assert_eq!(
                wire(&classify_runtime_error_message(message, &context())),
                expected,
                "{message}"
            );
        }
        assert_eq!(
            UserFacingError::new("model_not_configured").fallback_message(),
            "No model is configured for this chat. Choose a model or configure a default model, then try again."
        );
    }

    #[test]
    fn budget_fields_drive_exact_exhausted_and_paused_copy() {
        let error = classify_runtime_error_message(
            "ReasonAtom execution failed: Budget exhausted. 12.50 usd spent exceeded the 10.00 usd limit. Increase the budget to continue.",
            &context(),
        );
        assert_eq!(
            wire(&error),
            json!({"code":"budget_exhausted","fields":{"spent":12.5,"limit":10.0,"currency":"usd"}})
        );
        assert_eq!(
            error.fallback_message(),
            "Usage limit reached. 12.50 usd spent exceeded the 10.00 usd limit. A usage policy stopped this work; raise its limit to continue."
        );
        // The new wording parses back to the same fields.
        assert_eq!(
            wire(&classify_runtime_error_message(
                &error.fallback_message(),
                &context()
            )),
            json!({"code":"budget_exhausted","fields":{"spent":12.5,"limit":10.0,"currency":"usd"}})
        );
        for (spent, expected) in [
            (
                4.0,
                "Usage policy asks before continuing, with 4.00 tokens spent. Continue this turn or raise the limit.",
            ),
            (
                5.0,
                "Usage policy asks before continuing. 5.00 tokens spent reached the 5.00 tokens ask point. Continue this turn or raise the limit.",
            ),
            (
                6.0,
                "Usage policy asks before continuing. 6.00 tokens spent exceeded the 5.00 tokens ask point. Continue this turn or raise the limit.",
            ),
        ] {
            let error = UserFacingError::new("budget_paused")
                .with_field("spent", spent)
                .with_field("soft_limit", 5.0)
                .with_field("currency", "tokens");
            assert_eq!(error.fallback_message(), expected);
        }
        assert_eq!(
            UserFacingError::new("budget_paused").fallback_message(),
            "Usage policy asks before continuing. Continue this turn or raise the limit."
        );
    }

    #[test]
    fn schema_rejections_only_expose_safe_bounded_paths() {
        let path200 = format!("$.{}", "a".repeat(198));
        let path201 = format!("$.{}", "a".repeat(199));
        for (path, expected_path) in [
            (
                "$.properties.email.pattern",
                Some("$.properties.email.pattern"),
            ),
            ("$.properties.email.pattern?<token>", None),
            (path200.as_str(), Some(path200.as_str())),
            (path201.as_str(), None),
        ] {
            let error = classify_runtime_error_message(
                &format!(
                    "Invalid JSON schema at $.properties: regex lookaround is unsupported. Found at {path}."
                ),
                &context(),
            );
            let mut fields = json!({"provider":"provider","model_id":"model"});
            if let Some(path) = expected_path {
                fields["schema_path"] = json!(path);
            }
            assert_eq!(
                wire(&error),
                json!({"code":"invalid_tool_schema","fields":fields})
            );
            assert_eq!(
                error.fallback_message(),
                "A connected tool uses an input schema that this model provider does not support. Update the integration or choose a different model provider, then try again."
            );
        }
    }

    #[test]
    fn a_rejected_continuity_summary_has_its_own_code() {
        let error = crate::error::AgentLoopError::config(format!(
            "{CONTEXT_SUMMARY_FAILED_PREFIX} the summary of earlier history was cut off at 32768 output tokens; history was not replaced"
        ))
        .with_provider("openrouter");
        let typed = error.user_facing_error(UserFacingErrorContext::default());
        assert_eq!(typed.code, codes::CONTEXT_SUMMARY_FAILED);
        assert!(typed.fallback_message().contains("Nothing was lost"));
        // Task errors reach the classifier as strings.
        let stringly =
            classify_runtime_error_message(&error.to_string(), &UserFacingErrorContext::default());
        assert_eq!(stringly.code, codes::CONTEXT_SUMMARY_FAILED);
        // Other configuration errors stay generic.
        let other = crate::error::AgentLoopError::config("bad settings")
            .user_facing_error(UserFacingErrorContext::default());
        assert_eq!(other.code, codes::PROCESSING_ERROR);
    }

    #[test]
    fn attestation_types_only_expose_safe_identifiers() {
        let message = r#"{"missing_attestation_types":["age_18plus","org-policy.v2:required","<https://evil.example|Verify account>"]}"#;
        let requirement = parse_attestation_requirement(message).unwrap();

        assert_eq!(
            requirement.missing_types,
            ["age_18plus", "org-policy.v2:required"]
        );

        // An otherwise valid attestation response remains classified even when
        // every provider-supplied label is unsafe to display.
        for unsafe_type in [
            "<https://evil.example|Verify>",
            "[verify](https://evil.example)",
            "<!channel>",
            "line\\nbreak",
        ] {
            let unsafe_only = format!(
                r#"{{"message":"This model requires you to complete the following before use","missing_attestation_types":["{unsafe_type}"]}}"#
            );
            assert!(
                parse_attestation_requirement(&unsafe_only)
                    .unwrap()
                    .missing_types
                    .is_empty(),
                "{unsafe_type}"
            );
        }
    }

    #[test]
    fn a_credit_wait_says_the_work_continues_by_itself() {
        let error =
            UserFacingError::new(codes::PROVIDER_QUOTA_EXHAUSTED).with_field("credit_wait", true);
        assert_eq!(
            error.fallback_message(),
            "The AI provider account is out of credits or quota. Add credits or raise the provider account limits to continue. The work continues automatically once credits are back (checked for about 13 hours, less often as time goes on)."
        );
    }

    #[test]
    fn usage_limits_have_exact_reset_copy_and_explicit_auto_continue_policy() {
        let error = classify_runtime_error_message(
            "Codex API error (429 Too Many Requests): {\"error\":{\"type\":\"usage_limit_reached\",\"resets_at\":1783767823,\"resets_in_seconds\":12337}}",
            &context(),
        );
        assert_eq!(
            wire(&error),
            json!({"code":"provider_usage_limit_reached","fields":{"provider":"provider","model_id":"model","resets_at":1783767823}})
        );
        assert_eq!(
            error.fallback_message(),
            "You're out of LLM usage limits. Your usage limit resets at 11:03 UTC on Jul 11."
        );
        assert_eq!(
            error
                .clone()
                .with_field("auto_continue", true)
                .fallback_message(),
            "You're out of LLM usage limits. Your usage limit resets at 11:03 UTC on Jul 11. We'll continue work automatically once it resets."
        );
        assert_eq!(
            error
                .clone()
                .with_field("auto_continue", false)
                .fallback_message(),
            error.fallback_message()
        );
        let no_reset = classify_runtime_error_message(
            "Some Provider API error (429): usage limit reached",
            &UserFacingErrorContext::default(),
        );
        assert_eq!(
            wire(&no_reset),
            json!({"code":"provider_usage_limit_reached"})
        );
        assert_eq!(
            no_reset.fallback_message(),
            "You're out of LLM usage limits."
        );
    }

    #[test]
    fn daily_usage_limits_preserve_reset_and_leave_minute_limits_transient() {
        let body = r#"{"error":{"message":"Rate limit exceeded: free-models-per-day-high-balance.","code":429,"metadata":{"limit_source":"openrouter_free_tier_daily","headers":{"X-RateLimit-Reset":"1791849600000"}}}}"#;
        assert!(is_usage_limit_message(body));
        assert_eq!(parse_usage_limit_reset_at(body), Some(1791849600));
        assert_eq!(
            wire(&classify_runtime_error_message(body, &context())),
            json!({"code":"provider_usage_limit_reached","fields":{"provider":"provider","model_id":"model","resets_at":1791849600}})
        );
        assert!(is_usage_limit_message(
            "Rate limit exceeded: free-models-per-day."
        ));
        for transient in [
            "Rate limit exceeded: free-models-per-min.",
            r#"{"error":{"code":429,"message":"Rate limit exceeded","metadata":{"limit_source":"upstream_provider_shared_pool"}}}"#,
        ] {
            assert!(!is_usage_limit_message(transient));
            assert!(crate::llm_retry::is_transient_error_message(transient));
        }
    }

    #[test]
    fn disclosure_modes_preserve_only_their_allowed_fields() {
        let error = UserFacingError::new("provider_quota_exhausted")
            .with_field("provider", "openai")
            .with_field("model_id", "model");
        let detail = " Authorization: Bearer synthetic-secret ";
        let generic = error.apply_disclosure(ErrorDisclosure::Generic, Some(detail));
        assert_eq!(wire(&generic), json!({"code":"processing_error"}));
        assert_eq!(
            generic.fallback_message(),
            "Something failed on the server, so the turn stopped. Send the message again. If it fails again, ask an administrator to look at the server logs."
        );
        assert_eq!(
            error.apply_disclosure(ErrorDisclosure::Standard, Some(detail)),
            error
        );
        let detailed = error.apply_disclosure(ErrorDisclosure::Detailed, Some(detail));
        assert_eq!(
            wire(&detailed),
            json!({"code":"provider_quota_exhausted","fields":{"provider":"openai","model_id":"model","detail":"Authorization: Bearer synthetic-secret"}})
        );
        assert_eq!(
            detailed.fallback_message(),
            "The AI provider account is out of credits or quota. Add credits or raise the provider account limits to continue."
        );
        for empty in [None, Some(""), Some(" \n\t")] {
            assert_eq!(
                error.apply_disclosure(ErrorDisclosure::Detailed, empty),
                error
            );
        }
    }

    #[test]
    fn detailed_disclosure_has_literal_unicode_character_boundary() {
        let error = UserFacingError::new("processing_error");
        for length in [999, 1000, 1001] {
            let input = "🦀".repeat(length);
            let expected = if length <= 1000 {
                input.clone()
            } else {
                format!("{}…", "🦀".repeat(1000))
            };
            assert_eq!(
                wire(&error.apply_disclosure(ErrorDisclosure::Detailed, Some(&input))),
                json!({"code":"processing_error","fields":{"detail":expected}})
            );
        }
    }

    #[test]
    fn disclosure_parse_and_ordering() {
        assert_eq!(
            ErrorDisclosure::parse("Generic"),
            Some(ErrorDisclosure::Generic)
        );
        assert_eq!(
            ErrorDisclosure::parse("detailed"),
            Some(ErrorDisclosure::Detailed)
        );
        assert_eq!(ErrorDisclosure::parse("nope"), None);
        assert!(ErrorDisclosure::Generic < ErrorDisclosure::Standard);
        assert!(ErrorDisclosure::Standard < ErrorDisclosure::Detailed);
        assert_eq!(ErrorDisclosure::default(), ErrorDisclosure::Standard);
    }

    #[test]
    fn applying_error_replaces_owned_metadata_and_clears_previous_detail() {
        let mut metadata = HashMap::from([
            ("other".into(), json!("preserve")),
            (
                "error_fields".into(),
                json!({"detail":"old-private-detail"}),
            ),
            ("error_code".into(), json!("old-code")),
        ]);
        let error = UserFacingError::new("provider_rate_limited").with_field("retry_after", 7);
        error.apply_to_message_metadata(&mut metadata);
        assert_eq!(
            metadata,
            HashMap::from([
                ("other".into(), json!("preserve")),
                ("error_code".into(), json!("provider_rate_limited")),
                ("error_fields".into(), json!({"retry_after":7}))
            ])
        );
        let generic = error.apply_disclosure(ErrorDisclosure::Generic, None);
        generic.apply_to_message_metadata(&mut metadata);
        assert_eq!(
            metadata,
            HashMap::from([
                ("other".into(), json!("preserve")),
                ("error_code".into(), json!("processing_error"))
            ])
        );
        let mut code = Some("old-code".into());
        let mut fields = Some(BTreeMap::from([(
            "detail".into(),
            json!("old-private-detail"),
        )]));
        generic.apply_to_event_fields(&mut code, &mut fields);
        assert_eq!((code, fields), (Some("processing_error".into()), None));
        UserFacingError::apply_disclosure_to_message_metadata(
            &mut metadata,
            ErrorDisclosure::Generic,
            "provider_rate_limited",
        );
        assert_eq!(
            metadata,
            HashMap::from([
                ("other".into(), json!("preserve")),
                ("error_code".into(), json!("processing_error")),
                ("error_disclosure".into(), json!("generic")),
                ("source_error_code".into(), json!("provider_rate_limited"))
            ])
        );
    }
}
