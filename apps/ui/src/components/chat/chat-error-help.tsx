"use client";

// What a failed turn's reader can do next: a link to the page that fixes the
// cause, when that page exists and they may change it, and the reference an
// administrator needs to find the cause. The words of the error itself come
// from `lib/runtime-errors.ts`.

import Link from "next/link";
import { ExternalLink } from "lucide-react";

import { buttonVariants } from "@/components/ui/button";
import { CopyButton } from "@/components/ui/copy-button";
import type { RuntimeErrorInfo } from "@/lib/runtime-errors";
import { useUiTranslations } from "@/providers/locale-provider";
import { useOrg } from "@/providers/org-provider";

interface ErrorFix {
  label: string;
  href: string;
  external?: boolean;
  /** Only an administrator can change what the page shows. */
  admin?: boolean;
}

/** The page that fixes `error`, or undefined when no page does. */
export function errorFix(error: RuntimeErrorInfo, sessionId: string): ErrorFix | undefined {
  switch (error.code) {
    case "provider_misconfigured":
    case "provider_quota_exhausted":
      return { label: "Open providers", href: "/models/providers", admin: true };
    case "model_unavailable":
    case "model_not_configured":
    case "provider_request_rejected":
      return { label: "Open models", href: "/models", admin: true };
    case "budget_exhausted":
      return { label: "Open costs", href: "/settings/costs", admin: true };
    case "provider_attestation_required": {
      const url = error.fields?.confirm_url;
      // Only a web address: the field comes from a provider's error body.
      return typeof url === "string" && url.startsWith("https://")
        ? { label: "Confirm at the provider", href: url, external: true, admin: true }
        : undefined;
    }
    case "request_too_large":
    case "dependency_unavailable":
      return { label: "Start a new chat", href: "/chats/new" };
    case "processing_error":
    case "storage_unavailable":
    case "provider_response_invalid":
      return { label: "Open the trace", href: `/sessions/${sessionId}/trace` };
    default:
      return undefined;
  }
}

export function ChatErrorHelp({
  error,
  sessionId,
}: {
  error: RuntimeErrorInfo;
  sessionId: string;
}) {
  const ui = useUiTranslations();
  const { hasRole } = useOrg();

  const fix = errorFix(error, sessionId);
  const shownFix = fix && (!fix.admin || hasRole("admin")) ? fix : undefined;
  const reference =
    typeof error.fields?.reference === "string" ? error.fields.reference : undefined;
  if (!shownFix && !reference) return null;

  return (
    <div className="mt-3 flex flex-wrap items-center gap-x-4 gap-y-2">
      {shownFix ? (
        shownFix.external ? (
          <a
            href={shownFix.href}
            target="_blank"
            rel="noopener noreferrer"
            className={buttonVariants({ size: "sm", variant: "outline" })}
          >
            {ui(shownFix.label)}
            <ExternalLink className="h-3.5 w-3.5" />
          </a>
        ) : (
          <Link href={shownFix.href} className={buttonVariants({ size: "sm", variant: "outline" })}>
            {ui(shownFix.label)}
          </Link>
        )
      ) : null}
      {reference ? (
        <span className="flex min-w-0 items-center gap-2 text-xs text-muted-foreground">
          <span>{ui("Reference")}</span>
          <code className="truncate font-mono">{reference}</code>
          <CopyButton value={reference} kind="id" label={ui("Copy reference")} />
        </span>
      ) : null}
    </div>
  );
}
