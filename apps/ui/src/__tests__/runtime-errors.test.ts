import { errorFix } from "@/components/chat/chat-error-help";
import {
  getLocalizedOutputMessageText,
  localizeRuntimeError,
  isRetryableRuntimeError,
} from "@/lib/runtime-errors";

describe("runtime error localization", () => {
  it("localizes output message text from structured budget metadata instead of fallback prose", () => {
    const text = getLocalizedOutputMessageText("uk", {
      message: {
        id: "msg-1",
        session_id: "session-1",
        sequence: 1,
        role: "agent",
        content: [{ type: "text", text: "backend fallback changed" }],
        metadata: {
          error_code: "budget_exhausted",
          error_fields: { spent: 12.5, limit: 10, currency: "usd" },
        },
        tool_call_id: null,
        created_at: "2025-01-01T00:00:00.000Z",
      },
      error_code: "budget_exhausted",
      error_fields: { spent: 12.5, limit: 10, currency: "usd" },
    });

    expect(text).toContain("Досягнуто ліміту використання");
    expect(text).toContain("12,50");
    expect(text).toContain("10,00");
  });

  it("localizes a lost provider session instead of showing the fallback", () => {
    const error = { code: "provider_session_unavailable" };
    expect(localizeRuntimeError("en", error, "backend fallback")).toContain("new provider session");
    expect(localizeRuntimeError("uk", error, "backend fallback")).toContain(
      "новій сесії провайдера",
    );
  });

  it("preserves the refusing budget id in localized budget errors", () => {
    const text = localizeRuntimeError(
      "en",
      {
        code: "budget_exhausted",
        fields: {
          spent: 10,
          limit: 10,
          currency: "usd",
          budget_id: "bdgt_refusing",
        },
      },
      "backend fallback",
    );

    expect(text).toContain("Budget ID: bdgt_refusing");
  });

  it("falls back to structured provider rate-limit copy when retry_after is present", () => {
    const text = localizeRuntimeError(
      "uk",
      {
        code: "provider_rate_limited",
        fields: { retry_after: 9 },
      },
      "backend fallback changed",
    );

    expect(text).toContain("9 с");
    expect(text).not.toContain("backend fallback changed");
  });

  it("names the in-flight spending limit and promises a retry only when one is scheduled", () => {
    const scheduled = localizeRuntimeError(
      "en",
      {
        code: "provider_rate_limited",
        fields: { reason: "in_flight_budget_exhausted", retry_after: 120, auto_retry: true },
      },
      "backend fallback",
    );
    expect(scheduled).toContain("in-flight spending limit");
    expect(scheduled).toContain("Retrying automatically in about 120s");

    const unscheduled = localizeRuntimeError(
      "en",
      {
        code: "provider_rate_limited",
        fields: { reason: "in_flight_budget_exhausted", retry_after: 120 },
      },
      "backend fallback",
    );
    expect(unscheduled).toContain("in-flight spending limit");
    expect(unscheduled).not.toContain("Retrying automatically");

    const plain = localizeRuntimeError(
      "uk",
      { code: "provider_rate_limited", fields: { retry_after: 30, auto_retry: true } },
      "backend fallback",
    );
    expect(plain).toContain("Автоматична повторна спроба");
    expect(plain).toContain("30 с");
  });

  it("tells the reader how far the credit balance falls short", () => {
    const text = localizeRuntimeError(
      "en",
      {
        code: "provider_quota_exhausted",
        fields: { requested_max_tokens: 32000, affordable_tokens: 1234 },
      },
      "backend fallback",
    );
    expect(text).toContain("32000");
    expect(text).toContain("1234");
    expect(text).toContain("lower the max output tokens");
  });

  it("says a quota refusal continues by itself while credits are awaited", () => {
    const text = localizeRuntimeError(
      "en",
      {
        code: "provider_quota_exhausted",
        fields: { requested_max_tokens: 65536, affordable_tokens: 283, credit_wait: true },
      },
      "backend fallback",
    );
    expect(text).toContain("the balance covers 283");
    expect(text).toContain("continues automatically once credits are back");
  });

  it("localizes provider quota exhaustion distinctly from misconfiguration", () => {
    const text = localizeRuntimeError(
      "en",
      { code: "provider_quota_exhausted", fields: { provider: "openai" } },
      "backend fallback",
    );

    expect(text).toContain("out of credits or quota");
    expect(text).not.toContain("misconfiguration");
  });

  it("surfaces the attestation confirm URL and gate types as linkable prose", () => {
    const text = localizeRuntimeError(
      "en",
      {
        code: "provider_attestation_required",
        fields: {
          provider: "openrouter",
          missing_types: ["age_18plus", "identity_verified"],
          confirm_url: "https://openrouter.ai/settings/preferences",
        },
      },
      "backend fallback",
    );

    expect(text).toContain("https://openrouter.ai/settings/preferences");
    expect(text).toContain("age_18plus, identity_verified");
    // The gate is not a bad key: the misconfiguration copy would send the
    // reader to support instead of to the page that clears it.
    expect(text).not.toContain("misconfiguration");
    expect(text).not.toContain("backend fallback");
  });

  it("omits the gate list when the payload carried none, and keeps the URL", () => {
    const text = localizeRuntimeError(
      "uk",
      {
        code: "provider_attestation_required",
        fields: { confirm_url: "https://openrouter.ai/settings/preferences" },
      },
      "backend fallback",
    );

    expect(text).toContain("https://openrouter.ai/settings/preferences");
    expect(text).not.toContain("()");
    expect(text).not.toContain("backend fallback");
  });

  it("keeps the backend copy when an attestation error carries no confirm URL", () => {
    const text = localizeRuntimeError(
      "en",
      { code: "provider_attestation_required", fields: { provider: "openrouter" } },
      "backend fallback with its own URL",
    );

    expect(text).toBe("backend fallback with its own URL");
  });

  it("appends the detail field from detailed disclosure mode to localized copy", () => {
    const text = localizeRuntimeError(
      "en",
      {
        code: "provider_quota_exhausted",
        fields: { detail: "OpenAI API error (429): insufficient_quota" },
      },
      "backend fallback",
    );

    expect(text).toContain("out of credits or quota");
    expect(text).toContain("Details: OpenAI API error (429): insufficient_quota");
  });

  it("localizes the detail label for non-English locales", () => {
    const text = localizeRuntimeError(
      "uk",
      {
        code: "provider_quota_exhausted",
        fields: { detail: "OpenAI API error (429): insufficient_quota" },
      },
      "backend fallback",
    );

    expect(text).toContain("кредити або квота");
    expect(text).toContain("Деталі: OpenAI API error (429): insufficient_quota");
    expect(text).not.toContain("Details:");
  });

  it("renders invalid tool schemas as an actionable integration error", () => {
    const text = localizeRuntimeError(
      "en",
      {
        code: "invalid_tool_schema",
        fields: { provider: "openai", schema_path: "$.properties.email.pattern" },
      },
      "generic processing error",
    );

    expect(text).toContain("connected tool");
    expect(text).toContain("Update the integration");
    expect(text).not.toContain("generic processing error");
  });

  it("names a failed history summary and offers a retry", () => {
    const error = { code: "context_summary_failed" };
    const text = localizeRuntimeError("en", error, "generic processing error");

    expect(text).toContain("summarized");
    expect(text).toContain("Nothing was lost");
    expect(localizeRuntimeError("uk", error, "fallback")).toContain("Нічого не втрачено");
    expect(isRetryableRuntimeError(error)).toBe(true);
  });
});

it("localizes model refusals without suggesting a retry", () => {
  const error = { code: "model_refusal" };
  expect(localizeRuntimeError("en", error, "fallback")).toBe("The model declined this request.");
  expect(localizeRuntimeError("uk", error, "fallback")).toBe(
    "Модель відмовилася виконати цей запит.",
  );
  expect(isRetryableRuntimeError(error)).toBe(false);
});

describe("errorFix", () => {
  it("opens only web addresses that a provider's error names", () => {
    const fix = (confirm_url: unknown) =>
      errorFix({ code: "provider_attestation_required", fields: { confirm_url } }, "s");
    expect(fix("https://openrouter.ai/settings/preferences")?.external).toBe(true);
    expect(fix("javascript:alert(1)")).toBeUndefined();
    expect(fix(undefined)).toBeUndefined();
  });
});
