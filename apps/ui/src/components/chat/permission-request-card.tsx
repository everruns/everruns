"use client";

/**
 * The card an agent's permission request shows: what it wants to do, on whose
 * account, why, and for how long a person may allow it
 * (knowledge/execution/permissions.md).
 *
 * The server decides who may answer; the card only avoids offering buttons
 * that would be refused. A no is anyone's to give.
 */

import { useId, useState } from "react";
import { useLocale, useUiTranslations } from "@/providers/locale-provider";
import { useAuth } from "@/providers/auth-provider";
import { useHeldRoles } from "@/hooks/use-roles";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";
import {
  PERMISSION_SCOPES,
  type PermissionOption,
  type PermissionRequest,
  type PermissionScope,
} from "@/lib/api/permissions";
import type { ToolApprovalAnswer } from "@/lib/api/sessions";
import { ApprovalDisplayText } from "./approval-display-text";
import { FactRows, PermissionDetails } from "./permission-details";

export type PermissionAnswer = Omit<ToolApprovalAnswer, "tool_call_id">;

const ALLOW_LABELS: Record<PermissionScope, string> = {
  once: "Allow once",
  chat: "Allow in this chat",
  always: "Always allow",
};

interface PermissionRequestCardProps {
  request: PermissionRequest;
  expiresAt?: string;
  /** Why the reviewer handed this to a person. */
  reviewNote?: string;
  disabled: boolean;
  /** An answer is recorded and waits for the others in its batch. */
  waiting: boolean;
  onAnswer: (answer: PermissionAnswer) => void;
}

type Translate = ReturnType<typeof useUiTranslations>;

export function permissionHeading(ui: Translate, request: PermissionRequest): string {
  const title = ui(request.title);
  const target = request.target;
  if (!target) return title;
  return target.type === "github_repository"
    ? ui("{action} in {target}", { action: title, target: target.id })
    : `${title}: ${target.id}`;
}

export function PermissionRequestCard(props: PermissionRequestCardProps) {
  const { user } = useAuth();
  const { roles = [], people = [] } = props.request.approvers ?? {};
  if (people.length > 0) {
    const mine = !!user && people.includes(user.id);
    return mine ? <AnswerCard {...props} mine /> : <WaitingCard {...props} />;
  }
  if (roles.length > 0) return <RoleGate {...props} roles={roles} />;
  return <AnswerCard {...props} />;
}

/** Offers an answer only to someone holding one of the roles asked for. */
function RoleGate({ roles, ...props }: PermissionRequestCardProps & { roles: string[] }) {
  const { data: held, isLoading } = useHeldRoles("me");
  const wanted = new Set(roles.map((role) => role.toLowerCase()));
  const role = held?.find((entry) => wanted.has(entry.role.toLowerCase()))?.role;
  // Not knowing yet, or failing to find out, still shows what is waited for.
  if (role) return <AnswerCard {...props} role={role} />;
  return <WaitingCard {...props} roles={roles} loading={isLoading} />;
}

function Frame({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <section
      aria-label={label}
      data-slot="permission-request"
      className="space-y-3 border border-l-4 border-l-accent bg-card px-4 py-4 sm:px-5"
    >
      {children}
    </section>
  );
}

function WaitingCard({
  request,
  roles,
  loading,
  disabled,
  waiting,
  onAnswer,
}: PermissionRequestCardProps & { roles?: string[]; loading?: boolean }) {
  const ui = useUiTranslations();
  const who = roles?.join(", ") || request.requested_for || ui("the person it is for");
  const rows = [{ label: ui("Action"), value: permissionHeading(ui, request) }];
  if (roles && request.requested_for) {
    rows.push({ label: ui("Asked for"), value: request.requested_for });
  }
  const title = ui("Waiting for {who}", { who });
  return (
    <Frame label={title}>
      <h3 className="text-sm font-semibold">
        <ApprovalDisplayText>{title}</ApprovalDisplayText>
      </h3>
      <FactRows rows={rows} />
      <Button
        size="sm"
        variant="outline"
        disabled={disabled || waiting || loading}
        onClick={() => onAnswer({ decision: "reject" })}
      >
        {ui("Cancel request")}
      </Button>
    </Frame>
  );
}

function AnswerCard({
  request,
  expiresAt,
  reviewNote,
  disabled,
  waiting,
  onAnswer,
  mine = false,
  role,
}: PermissionRequestCardProps & { mine?: boolean; role?: string }) {
  const ui = useUiTranslations();
  const { displayLocale } = useLocale();
  const name = useId();
  const [picked, setPicked] = useState(0);
  const [note, setNote] = useState<string | null>(null);
  const option: PermissionOption | undefined = request.options[picked] ?? request.options[0];
  const heading = permissionHeading(ui, request);
  const scopes = PERMISSION_SCOPES.filter((scope) =>
    request.options.some((candidate) => candidate.scopes.includes(scope)),
  );
  const preferred = option?.scopes[0];
  const personal = request.acts_as === "person";

  const facts = [
    {
      label: ui("Acts as"),
      value: personal
        ? mine
          ? ui("You. Nobody else can use this.")
          : (request.requested_for ?? ui("The person chatting"))
        : ui("The agent's own account"),
    },
  ];
  if (!personal && request.requested_for) {
    facts.push({
      label: ui("Covers"),
      value: scopes.includes("always")
        ? ui("{name} only. Always covers everyone who uses this agent.", {
            name: request.requested_for,
          })
        : ui("{name} only", { name: request.requested_for }),
    });
  }
  if (request.then === "sign_in") {
    facts.push({ label: ui("Next step"), value: ui("Sign in in your browser") });
  }
  const expires = expiresAt ? new Date(expiresAt) : null;
  const deny = () => {
    const text = note?.trim();
    onAnswer(text ? { decision: "reject", note: text } : { decision: "reject" });
  };

  return (
    <Frame label={heading}>
      <h3 className="text-sm font-semibold">
        <ApprovalDisplayText>{`${heading}?`}</ApprovalDisplayText>
      </h3>
      <FactRows rows={facts} />
      {!!request.details?.length && (
        <div className="space-y-2 border-t pt-3">
          <PermissionDetails details={request.details} />
        </div>
      )}
      {request.reason && (
        <div className="border-t pt-3 text-sm">
          <p className="text-xs text-muted-foreground">{ui("Note from the agent")}</p>
          <p className="whitespace-pre-wrap break-words">
            “<ApprovalDisplayText>{request.reason}</ApprovalDisplayText>”
          </p>
        </div>
      )}
      {reviewNote && (
        <p className="text-xs" data-testid="approval-review-note">
          <span className="font-medium">{ui("Why you're asked:")}</span>{" "}
          <ApprovalDisplayText>{reviewNote}</ApprovalDisplayText>
        </p>
      )}

      {request.options.length > 1 && (
        <div role="radiogroup" aria-label={ui("What to allow")} className="border">
          {request.options.map((candidate, index) => (
            <label
              key={candidate.permission}
              className={cn(
                "flex cursor-pointer items-start gap-3 px-3 py-2.5 text-sm",
                index > 0 && "border-t",
                index === picked && index > 0 && "bg-accent/10",
              )}
            >
              <input
                type="radio"
                name={name}
                className="mt-1 accent-primary"
                checked={index === picked}
                disabled={disabled || waiting}
                onChange={() => setPicked(index)}
              />
              <span>
                <span className="font-medium">
                  <ApprovalDisplayText>
                    {index === 0
                      ? ui("Only this: {action}", { action: ui(candidate.title) })
                      : ui(candidate.title)}
                  </ApprovalDisplayText>
                </span>
                {index > 0 && (
                  <span className="block font-mono text-xs text-muted-foreground">
                    <ApprovalDisplayText>{candidate.includes.join(", ")}</ApprovalDisplayText>
                  </span>
                )}
              </span>
            </label>
          ))}
        </div>
      )}

      {note !== null && (
        <Textarea
          aria-label={ui("Note for the agent")}
          placeholder={ui("What should the agent do instead?")}
          value={note}
          maxLength={1000}
          disabled={disabled || waiting}
          onChange={(event) => setNote(event.target.value)}
        />
      )}
      <div className="flex flex-wrap items-center gap-2">
        {scopes.map((scope) => (
          <Button
            key={scope}
            size="sm"
            variant={scope === preferred ? "default" : "outline"}
            disabled={disabled || waiting || !option?.scopes.includes(scope)}
            onClick={() => onAnswer({ decision: "allow", permission: option?.permission, scope })}
          >
            {ui(ALLOW_LABELS[scope])}
          </Button>
        ))}
        <Button size="sm" variant="outline" disabled={disabled || waiting} onClick={deny}>
          {ui("Deny")}
        </Button>
        {note === null && (
          <Button
            size="sm"
            variant="ghost"
            className="text-muted-foreground"
            disabled={disabled || waiting}
            onClick={() => setNote("")}
          >
            {ui("Deny with a note")}
          </Button>
        )}
      </div>
      <p className="text-xs text-muted-foreground">
        {waiting
          ? ui("Waiting for your other answers.")
          : [
              role && ui("You can answer because you hold the role {role}.", { role }),
              expires &&
                !Number.isNaN(expires.getTime()) &&
                ui("Open until {date}. The agent continues when you answer.", {
                  date: expires.toLocaleDateString(displayLocale, {
                    month: "short",
                    day: "numeric",
                  }),
                }),
            ]
              .filter(Boolean)
              .join(" ")}
      </p>
    </Frame>
  );
}
