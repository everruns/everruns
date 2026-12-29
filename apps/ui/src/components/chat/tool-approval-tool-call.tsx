"use client";

/**
 * Inline approval cards for tool calls an agent's `tool_approval` gate held
 * back (EVE-1140).
 *
 * The gate defers a risky call it has no decision for, the backend parks the
 * turn and emits one synthetic `approve_tool_call` call per held-back call,
 * all in one batch. The turn resumes once, so the batch is answered together:
 * with one request a click submits straight away; with several, each card
 * records a choice and the batch is sent when the last one is made. A request
 * the server never hears about is not approved.
 *
 * A permission request may need someone else's answer, so it is sent on its
 * own as soon as it is given and leaves the rest of the batch open.
 */

import { useUiTranslations, useLocale } from "@/providers/locale-provider";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import { Check, ShieldAlert, X } from "lucide-react";
import {
  submitToolApprovals,
  type ToolApprovalAnswer,
  type ToolApprovalDecision,
} from "@/lib/api/sessions";
import { ApiError } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import { ApprovalDisplayText } from "./approval-display-text";
import { CredentialConsentSummary } from "./credential-consent-summary";
import {
  PermissionRequestCard,
  permissionHeading,
  type PermissionAnswer,
} from "./permission-request-card";
import { useToolReviewsMap } from "./tool-review-mark";
import type { PermissionRequest } from "@/lib/api/permissions";
import type { ToolCompletedData } from "@/lib/api/types";

export const TOOL_APPROVAL_TOOL = "approve_tool_call";

/** The request as the backend emitted it. Only display fields are read here. */
export interface ToolApprovalArguments {
  tool?: string;
  display_name?: string;
  arguments?: unknown;
  arguments_truncated?: boolean;
  risk?: string;
  expires_at?: string;
  /** Why the auto reviewer handed this call to a person. */
  review_note?: string;
  /** The held-back call's own id, which `tool.reviewed` events carry. */
  tool_call_id?: string;
  /** Set when the call waits for a permission instead of a risk decision. */
  permission?: PermissionRequest;
}

export interface ToolApprovalRequest {
  id: string;
  arguments?: unknown;
}

interface ToolApprovalRequestsProps {
  sessionId: string;
  requests: ToolApprovalRequest[];
  /** Existing tool results map — a request with a result shows its outcome. */
  toolResultsMap: Map<string, ToolCompletedData>;
}

const CHOICES: Array<{ decision: ToolApprovalDecision; label: string }> = [
  { decision: "reject_always", label: "Always reject" },
  { decision: "reject", label: "Reject" },
  { decision: "allow_always", label: "Always allow" },
  { decision: "allow", label: "Allow once" },
];

const OUTCOME_LABELS: Record<string, string> = {
  allow: "Allowed once",
  allow_always: "Allowed for this session",
  reject: "Rejected",
  reject_always: "Rejected for this session",
  not_approved: "Not approved",
  expired: "Not approved in time",
};

function riskLine(risk: string | undefined): string {
  switch (risk) {
    case "destructive":
      return "This tool says it can delete or overwrite things.";
    case "open_world":
      return "This tool reaches outside this session.";
    case "rated_changes":
      return "This tool says nothing about its risk, and it looks like it changes things.";
    case "policy":
      return "This call matches the agent's approval policy.";
    default:
      return "This tool changes state.";
  }
}

function prettyArguments(value: unknown): string {
  if (value == null) return "";
  if (typeof value === "string") return value;
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return String(value);
  }
}

/** The outcome the server recorded, read from the request's tool result. */
function recordedOutcome(result: ToolCompletedData): string | undefined {
  for (const part of result.result ?? []) {
    if ("text" in part && typeof part.text === "string") {
      const match = /"outcome"\s*:\s*"([a-z_]+)"/.exec(part.text);
      if (match) return match[1];
    }
  }
  return undefined;
}

function isAllowed(outcome: string | undefined): boolean {
  return outcome === "allow" || outcome === "allow_always";
}

/** A session that settles its whole batch at once says so. */
function wantsAllAnswers(cause: unknown): boolean {
  return cause instanceof Error && cause.message.includes("give them together");
}

function argsOf(request: ToolApprovalRequest): ToolApprovalArguments {
  return (request.arguments ?? {}) as ToolApprovalArguments;
}

function AnsweredLine({
  request,
  outcome,
}: {
  request: ToolApprovalRequest;
  outcome: string | undefined;
}) {
  const ui = useUiTranslations();
  const { permission, display_name, tool } = argsOf(request);
  const allowed = isAllowed(outcome);
  const label = permission
    ? allowed
      ? ui("Allowed")
      : outcome === "expired"
        ? OUTCOME_LABELS.expired
        : ui("Not allowed")
    : (OUTCOME_LABELS[outcome ?? ""] ?? "Answered");
  return (
    <div
      className={cn(
        "flex items-center gap-2 px-3 py-1.5 text-sm",
        allowed ? "text-success" : "text-muted-foreground",
      )}
    >
      {allowed ? <Check className="h-4 w-4" /> : <X className="h-4 w-4" />}
      <ApprovalDisplayText>
        {ui("{value0}: {value1}", {
          value0: label,
          value1: permission ? permissionHeading(ui, permission) : display_name || tool || "a tool",
        })}
      </ApprovalDisplayText>
    </div>
  );
}

export function ToolApprovalRequests({
  sessionId,
  requests,
  toolResultsMap,
}: ToolApprovalRequestsProps) {
  const { displayLocale } = useLocale();

  const ui = useUiTranslations();
  const [choices, setChoices] = useState<Record<string, PermissionAnswer>>({});
  const [submitted, setSubmitted] = useState<Record<string, string>>({});
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const reviews = useToolReviewsMap();

  if (requests.length === 0) return null;

  const outcomeOf = (id: string): string | undefined => {
    const existing = toolResultsMap.get(id);
    if (existing) return recordedOutcome(existing) ?? "not_approved";
    return submitted[id];
  };
  const answered = requests.every((request) => outcomeOf(request.id) != null);

  const send = async (answers: Record<string, PermissionAnswer>, partial: boolean) => {
    setSubmitting(true);
    setError(null);
    const decisions: ToolApprovalAnswer[] = Object.entries(answers).map(([id, answer]) => ({
      tool_call_id: id,
      ...answer,
    }));
    try {
      const response = await (partial
        ? submitToolApprovals(sessionId, decisions, true)
        : submitToolApprovals(sessionId, decisions));
      setSubmitted((earlier) => ({
        ...earlier,
        ...Object.fromEntries(
          response.resolved.map((resolution) => [resolution.tool_call_id, resolution.outcome]),
        ),
      }));
    } catch (cause) {
      if (partial && wantsAllAnswers(cause)) return;
      setChoices({});
      // The server says who has to answer instead, so its words are shown.
      setError(
        cause instanceof ApiError && cause.hasDetail
          ? cause.message
          : ui("Could not record your answer. Try again."),
      );
    } finally {
      setSubmitting(false);
    }
  };

  const choose = async (request: ToolApprovalRequest, answer: PermissionAnswer) => {
    const next = { ...choices, [request.id]: answer };
    setChoices(next);
    const open = requests.filter((other) => outcomeOf(other.id) == null);
    if (open.every((other) => next[other.id] != null)) {
      await send(Object.fromEntries(open.map((other) => [other.id, next[other.id]])), false);
    } else if (argsOf(request).permission) {
      await send({ [request.id]: answer }, true);
    }
  };

  if (answered) {
    return (
      <div className="space-y-0.5">
        {requests.map((request) => (
          <AnsweredLine key={request.id} request={request} outcome={outcomeOf(request.id)} />
        ))}
      </div>
    );
  }

  return (
    <div className="space-y-2">
      {requests.map((request) => {
        const args = argsOf(request);
        const outcome = outcomeOf(request.id);
        if (outcome != null) {
          return <AnsweredLine key={request.id} request={request} outcome={outcome} />;
        }
        if (args.permission) {
          return (
            <PermissionRequestCard
              key={request.id}
              request={args.permission}
              expiresAt={args.expires_at}
              reviewNote={args.review_note}
              disabled={submitting}
              waiting={choices[request.id] != null}
              onAnswer={(answer) => void choose(request, answer)}
            />
          );
        }
        const credentialConsent = args.risk?.startsWith("credential:") === true;
        const name = args.display_name || args.tool || "a tool";
        const preview = prettyArguments(args.arguments);
        const chosen = choices[request.id]?.decision;
        const expires = args.expires_at ? new Date(args.expires_at) : null;
        return (
          <div key={request.id} className="border border-border bg-muted/50 px-4 py-3">
            <div className="flex items-start gap-3">
              <ShieldAlert className="mt-0.5 h-5 w-5 shrink-0 text-foreground" />
              <div className="min-w-0 flex-1">
                <p className="text-sm font-medium text-foreground">
                  <ApprovalDisplayText>
                    {credentialConsent
                      ? ui("Save credentials for this service?")
                      : ui("Allow the agent to run {value0}?", { value0: name })}
                  </ApprovalDisplayText>
                </p>
                <p className="mt-0.5 text-xs text-muted-foreground">
                  {credentialConsent
                    ? ui(
                        "Review the owner and allowed destinations. The request has not been sent.",
                      )
                    : ui("{value0} It will not run unless you allow it.", {
                        value0: riskLine(args.risk),
                      })}
                </p>
                {args.review_note && !credentialConsent && (
                  <p className="mt-2 text-xs text-foreground" data-testid="approval-review-note">
                    <span className="font-medium">{ui("Why you're asked:")}</span>{" "}
                    <ApprovalDisplayText>{args.review_note}</ApprovalDisplayText>
                  </p>
                )}
                {args.tool_call_id && reviews?.get(args.tool_call_id)?.stage === "paused" && (
                  <p
                    className="mt-2 border-l-2 border-warning pl-2 text-xs text-foreground"
                    data-testid="approval-review-paused"
                  >
                    {ui(
                      "Auto review is paused after several blocked calls. Every call now waits for you until you approve one.",
                    )}
                  </p>
                )}
                {credentialConsent ? (
                  <CredentialConsentSummary value={args.arguments} />
                ) : (
                  preview && (
                    <pre className="mt-2 max-h-48 overflow-auto whitespace-pre-wrap break-all font-mono text-xs text-muted-foreground">
                      <ApprovalDisplayText>{preview}</ApprovalDisplayText>
                    </pre>
                  )
                )}
                {args.arguments_truncated && (
                  <p className="mt-1 text-xs text-warning">
                    {ui("The arguments are longer than shown. Approving covers the full call.")}
                  </p>
                )}
                {expires && !Number.isNaN(expires.getTime()) && (
                  <p className="mt-1 text-xs text-muted-foreground">
                    {ui("Counts as rejected if not answered by")}{" "}
                    {expires.toLocaleTimeString(displayLocale)}.
                  </p>
                )}
                {chosen && requests.length > 1 && !submitting && (
                  <p className="mt-1 text-xs text-muted-foreground">
                    {CHOICES.find((choice) => choice.decision === chosen)?.label}
                    {ui(", waiting for your other answers.")}
                  </p>
                )}
              </div>
            </div>
            <div className="mt-3 flex flex-wrap items-center justify-end gap-2">
              {CHOICES.filter(
                (choice) =>
                  !credentialConsent || choice.decision === "allow" || choice.decision === "reject",
              ).map((choice) => (
                <Button
                  key={choice.decision}
                  size="sm"
                  variant={
                    choice.decision === "allow"
                      ? "default"
                      : choice.decision === chosen
                        ? "secondary"
                        : "ghost"
                  }
                  onClick={() => void choose(request, { decision: choice.decision })}
                  disabled={submitting}
                  className={choice.decision === "allow" ? undefined : "text-muted-foreground"}
                >
                  {choice.decision === "allow" && <Check className="mr-1 h-3.5 w-3.5" />}
                  {credentialConsent
                    ? choice.decision === "allow"
                      ? ui("Approve capture")
                      : ui("Decline")
                    : choice.label}
                </Button>
              ))}
            </div>
          </div>
        );
      })}
      {error && <p className="px-1 text-xs text-destructive">{error}</p>}
    </div>
  );
}
