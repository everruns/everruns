import type { OutputMessageCompletedData, TurnFailedData } from "@/lib/api/types";
import { getTextFromContent, isRecord } from "@/lib/api/types";
import { formatMessage, type SupportedLocale } from "@/lib/i18n";

export interface RuntimeErrorInfo {
  code: string;
  fields?: Record<string, unknown>;
}

export function getRuntimeErrorFromOutputMessage(
  data?: OutputMessageCompletedData | null,
): RuntimeErrorInfo | undefined {
  if (!data) return undefined;

  if (typeof data.error_code === "string") {
    return {
      code: data.error_code,
      fields: isRecord(data.error_fields) ? data.error_fields : undefined,
    };
  }

  const metadata = isRecord(data.message?.metadata) ? data.message.metadata : undefined;
  if (!metadata || typeof metadata.error_code !== "string") {
    return undefined;
  }

  return {
    code: metadata.error_code,
    fields: isRecord(metadata.error_fields) ? metadata.error_fields : undefined,
  };
}

export function getRuntimeErrorFromTurnFailed(
  data?: TurnFailedData | null,
): RuntimeErrorInfo | undefined {
  if (!data?.error_code) return undefined;
  return {
    code: data.error_code,
    fields: isRecord(data.error_fields) ? data.error_fields : undefined,
  };
}

// Errors a plain resend can clear. Everything else (quota, keys, budgets, model
// choice, oversized context) needs someone to change something first, so the chat
// must not tell the reader to "try again" for those.
const RETRYABLE_RUNTIME_ERROR_CODES = new Set([
  "provider_rate_limited",
  "provider_unavailable",
  "processing_error",
  "provider_session_unavailable",
  "storage_unavailable",
  "provider_response_invalid",
  // A rerun summarizes again and often succeeds; history was not changed.
  "context_summary_failed",
]);

export function isRetryableRuntimeError(error: RuntimeErrorInfo | undefined): boolean {
  if (error?.fields?.retryable === false) return false;
  return !error?.code || RETRYABLE_RUNTIME_ERROR_CODES.has(error.code);
}

export function getLocalizedOutputMessageText(
  locale: SupportedLocale,
  data: OutputMessageCompletedData,
): string {
  const fallback = getTextFromContent(data.message?.content ?? []);
  return localizeRuntimeError(locale, getRuntimeErrorFromOutputMessage(data), fallback);
}

export function localizeRuntimeError(
  locale: SupportedLocale,
  error: RuntimeErrorInfo | undefined,
  fallback: string,
): string {
  if (!error?.code) return fallback;

  const localized = localizeRuntimeErrorBase(locale, error, fallback);
  const budgetId =
    error.code === "budget_exhausted" || error.code === "budget_paused"
      ? stringField(error.fields, "budget_id")
      : undefined;
  const traced = budgetId ? `${localized}\n\nBudget ID: ${budgetId}` : localized;
  if (localized === fallback) return traced;

  // Detailed disclosure mode attaches the underlying provider error as a
  // `detail` field; the backend fallback text already includes it, so append
  // it only when the text was replaced with a localized template.
  const detail = stringField(error.fields, "detail");
  if (!detail) return traced;
  return `${traced}\n\n${formatMessage(locale, "runtime_error_details_label")}: ${detail}`;
}

function localizeRuntimeErrorBase(
  locale: SupportedLocale,
  error: RuntimeErrorInfo,
  fallback: string,
): string {
  switch (error.code) {
    case "budget_exhausted":
      return localizeBudgetExhausted(locale, error.fields, fallback);
    case "budget_paused":
      return localizeBudgetPaused(locale, error.fields, fallback);
    case "model_unavailable": {
      const modelId = stringField(error.fields, "model_id");
      return modelId
        ? formatMessage(locale, "runtime_error_model_unavailable", { value: modelId })
        : formatMessage(locale, "runtime_error_model_unavailable_generic");
    }
    case "model_not_configured":
      return formatMessage(locale, "runtime_error_model_not_configured");
    case "request_too_large":
      return formatMessage(locale, "runtime_error_request_too_large");
    case "provider_rate_limited": {
      const retryAfter = integerField(error.fields, "retry_after");
      const inFlight = stringField(error.fields, "reason") === "in_flight_budget_exhausted";
      if (retryAfter == null) {
        return formatMessage(
          locale,
          inFlight
            ? "runtime_error_provider_in_flight_limit"
            : "runtime_error_provider_rate_limited",
        );
      }
      const autoRetry = error.fields?.auto_retry === true;
      const key = inFlight
        ? autoRetry
          ? "runtime_error_provider_in_flight_limit_auto_retry"
          : "runtime_error_provider_in_flight_limit_retry_after"
        : autoRetry
          ? "runtime_error_provider_rate_limited_auto_retry"
          : "runtime_error_provider_rate_limited_retry_after";
      return formatMessage(locale, key, { retry_after: retryAfter });
    }
    case "provider_misconfigured":
      return formatMessage(locale, "runtime_error_provider_misconfigured");
    case "provider_quota_exhausted": {
      const requested = integerField(error.fields, "requested_max_tokens");
      const affordable = integerField(error.fields, "affordable_tokens");
      const text =
        requested != null && affordable != null
          ? formatMessage(locale, "runtime_error_provider_quota_exhausted_affordable", {
              requested_max_tokens: requested,
              affordable_tokens: affordable,
            })
          : formatMessage(locale, "runtime_error_provider_quota_exhausted");
      // The engine checks for credits and continues on its own (credit_shortfall).
      return error.fields?.credit_wait === true
        ? `${text} ${formatMessage(locale, "runtime_error_provider_quota_credit_wait")}`
        : text;
    }
    case "provider_attestation_required": {
      // The confirmation page is the whole point of this code — without it the
      // reader knows something is gated but not where to clear it — so fall
      // back to the backend copy (which carries the URL) if the field is gone.
      const confirmUrl = stringField(error.fields, "confirm_url");
      if (!confirmUrl) return fallback;
      const missingTypes = stringListField(error.fields, "missing_types");
      return missingTypes
        ? formatMessage(locale, "runtime_error_provider_attestation_required_types", {
            missing_types: missingTypes,
            confirm_url: confirmUrl,
          })
        : formatMessage(locale, "runtime_error_provider_attestation_required", {
            confirm_url: confirmUrl,
          });
    }
    case "model_refusal":
      return formatMessage(locale, "runtime_error_model_refusal");
    case "provider_unavailable":
      return formatMessage(locale, "runtime_error_provider_unavailable");
    // The reference stands beside the message, where it can be copied.
    case "processing_error":
      return formatMessage(
        locale,
        error.fields?.retryable === false
          ? "runtime_error_processing_error_final"
          : "runtime_error_processing_error",
      );
    case "storage_unavailable":
      return formatMessage(locale, "runtime_error_storage_unavailable");
    case "provider_request_rejected":
      return formatMessage(locale, "runtime_error_provider_request_rejected");
    case "provider_response_invalid":
      return formatMessage(locale, "runtime_error_provider_response_invalid");
    case "provider_session_unavailable":
      return formatMessage(locale, "runtime_error_provider_session_unavailable");
    case "dependency_unavailable":
      // The recorded text names the agent or harness and whether it can be restored.
      return fallback || formatMessage(locale, "runtime_error_dependency_unavailable");
    case "invalid_tool_schema":
      return formatMessage(locale, "runtime_error_invalid_tool_schema");
    case "context_summary_failed":
      return formatMessage(locale, "runtime_error_context_summary_failed");
    default:
      return fallback;
  }
}

function localizeBudgetExhausted(
  locale: SupportedLocale,
  fields: Record<string, unknown> | undefined,
  fallback: string,
): string {
  const spent = numberField(fields, "spent");
  const limit = numberField(fields, "limit");
  const currency = stringField(fields, "currency");
  if (spent == null || limit == null || !currency) {
    return fallback || formatMessage(locale, "runtime_error_budget_exhausted_generic");
  }

  return formatMessage(
    locale,
    spent > limit
      ? "runtime_error_budget_exhausted_exceeded"
      : "runtime_error_budget_exhausted_reached",
    {
      spent: formatFixed(locale, spent),
      limit: formatFixed(locale, limit),
      currency,
    },
  );
}

function localizeBudgetPaused(
  locale: SupportedLocale,
  fields: Record<string, unknown> | undefined,
  fallback: string,
): string {
  const spent = numberField(fields, "spent");
  const softLimit = numberField(fields, "soft_limit");
  const currency = stringField(fields, "currency");

  if (spent == null || !currency) {
    return fallback || formatMessage(locale, "runtime_error_budget_paused_generic");
  }

  if (softLimit == null) {
    return formatMessage(locale, "runtime_error_budget_paused_with_spent", {
      spent: formatFixed(locale, spent),
      currency,
    });
  }

  return formatMessage(
    locale,
    spent > softLimit
      ? "runtime_error_budget_paused_exceeded"
      : "runtime_error_budget_paused_reached",
    {
      spent: formatFixed(locale, spent),
      soft_limit: formatFixed(locale, softLimit),
      currency,
    },
  );
}

function formatFixed(locale: SupportedLocale, value: number): string {
  return new Intl.NumberFormat(locale === "uk" ? "uk-UA" : "en-US", {
    minimumFractionDigits: 2,
    maximumFractionDigits: 2,
  }).format(value);
}

function stringField(fields: Record<string, unknown> | undefined, key: string): string | undefined {
  return typeof fields?.[key] === "string" ? (fields[key] as string) : undefined;
}

function stringListField(
  fields: Record<string, unknown> | undefined,
  key: string,
): string | undefined {
  const value = fields?.[key];
  if (!Array.isArray(value)) return undefined;
  const entries = value.filter((entry): entry is string => typeof entry === "string" && !!entry);
  return entries.length > 0 ? entries.join(", ") : undefined;
}

function numberField(fields: Record<string, unknown> | undefined, key: string): number | undefined {
  const value = fields?.[key];
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string") {
    const parsed = Number(value);
    if (Number.isFinite(parsed)) return parsed;
  }
  return undefined;
}

function integerField(
  fields: Record<string, unknown> | undefined,
  key: string,
): number | undefined {
  const value = numberField(fields, key);
  return value == null ? undefined : Math.trunc(value);
}
