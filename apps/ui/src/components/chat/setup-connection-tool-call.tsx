"use client";

/**
 * Inline connection setup card rendered when a tool call requires a connection.
 *
 * The worker emits a synthetic `setup_connection` client-side tool call when a
 * server-side tool (e.g. daytona_create_sandbox) discovers no connection is
 * configured. Structured calls direct the person to the agent MCP tab or their
 * Connections page. Provider-only calls retain the OAuth and API-key dialogs.
 * The workflow resumes only after the person confirms setup or skips it.
 */

import { useUiTranslations } from "@/providers/locale-provider";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import { Check, LinkIcon, X } from "lucide-react";
import { useConnectionProviders } from "@/hooks/use-user-connections";
import { useSession } from "@/hooks/use-sessions";
import { ApiKeyDialog } from "@/components/connections/api-key-dialog";
import { ProviderIcon } from "@/components/connections/provider-icon";
import { submitToolResults } from "@/lib/api/sessions";
import { getBackendUrl } from "@/lib/api/client";
import { sanitizeReturnTo } from "@/lib/auth-redirect";
import { connectErrorMessage } from "@/lib/connect-error";
import { cn } from "@/lib/utils";
import type { ToolCompletedData } from "@/lib/api/types";

interface SetupConnectionToolCallProps {
  sessionId: string;
  toolCallId: string;
  /** Provider id from the tool call arguments (e.g. "daytona") */
  provider: string;
  /** Whose grant is missing. Absent on provider-only legacy calls. */
  subject?: "agent" | "user";
  /** Internal route where the missing grant can be configured. */
  setupUrl?: string;
  /** Existing tool results map — if a result already exists, show completed state */
  toolResultsMap: Map<string, ToolCompletedData>;
}

export function SetupConnectionToolCall({
  sessionId,
  toolCallId,
  provider,
  subject,
  setupUrl,
  toolResultsMap,
}: SetupConnectionToolCallProps) {
  const ui = useUiTranslations();
  const { data: providers = [], isLoading: providersLoading } = useConnectionProviders();
  const [dialogOpen, setDialogOpen] = useState(false);
  const [setupOpened, setSetupOpened] = useState(false);
  const [status, setStatus] = useState<"idle" | "connected" | "cancelled" | "submitting">("idle");
  const [submissionError, setSubmissionError] = useState<string | null>(null);

  const providerInfo = providers.find((p) => p.provider_id === provider);
  const displayName = providerInfo?.display_name ?? provider;
  const icon = providerInfo?.icon ?? "link";
  // Only MCP OAuth providers use the popup authorize flow; GitHub/other OAuth
  // providers have their own dedicated connection flow.
  const isOAuth = providerInfo?.connection_type === "oauth" && provider.startsWith("mcp_oauth_");
  // A data-plane host does not know the agent's id, so an agent sign-in can
  // arrive without a route: it is signed in on the session agent's MCP tab.
  const needsAgentRoute = subject === "agent" && setupUrl == null;
  const { data: session, isLoading: sessionLoading } = useSession(
    needsAgentRoute ? sessionId : undefined,
  );
  const agentRoutePending = needsAgentRoute && sessionLoading;
  const resolvedSetupUrl =
    setupUrl ??
    (needsAgentRoute && !agentRoutePending
      ? session?.agent_id
        ? `/agents/${encodeURIComponent(session.agent_id)}?tab=mcp`
        : "/agents"
      : undefined);
  const safeSetupUrl = sanitizeReturnTo(resolvedSetupUrl);
  const hasStructuredSetup = subject === "agent" || (subject === "user" && setupUrl != null);
  const providerCanOpenDialog =
    isOAuth || (providerInfo?.connection_type === "api_key" && providerInfo.form_schema != null);
  const providerLookupPending = !hasStructuredSetup && !providerInfo && providersLoading;
  // A provider-only result can outlive a catalog/feature rollout. Never leave
  // its Connect button wired to an ApiKeyDialog that will render null.
  const needsConnectionsPage =
    !hasStructuredSetup && !providerLookupPending && !providerCanOpenDialog;
  const usesSetupPage = hasStructuredSetup || needsConnectionsPage;
  const effectiveSetupUrl = needsConnectionsPage ? "/settings/connections" : safeSetupUrl;
  const setupTitle =
    subject === "agent"
      ? `${displayName} connection required for this agent`
      : `Your ${displayName} connection is required`;
  const setupDescription =
    subject === "agent"
      ? "Configure the agent's MCP connection to continue"
      : "Connect your account in Connections to continue";

  // If we already have a tool result for this call, show completed state
  const existingResult = toolResultsMap.get(toolCallId);
  const isCompleted = existingResult != null || status === "connected" || status === "cancelled";

  const handleConnected = async () => {
    setStatus("submitting");
    setSubmissionError(null);
    try {
      await submitToolResults(sessionId, [
        {
          tool_call_id: toolCallId,
          result: {
            connected: true,
            provider,
            ...(subject ? { subject } : {}),
          },
        },
      ]);
      setStatus("connected");
    } catch {
      if (usesSetupPage) {
        setStatus("idle");
        setSubmissionError("Could not continue the run. Try again.");
      } else {
        // The legacy dialog already saved the connection even if resume fails.
        setStatus("connected");
      }
    }
  };

  const handleOAuthConnect = () => {
    const returnTo = `${window.location.pathname}${window.location.search}`;
    const popup = window.open(
      `${getBackendUrl()}/v1/platform/user/connections/${encodeURIComponent(provider)}/authorize?mode=session&session_id=${encodeURIComponent(sessionId)}&popup=true&return_to=${encodeURIComponent(returnTo)}`,
      "everruns-mcp-auth",
      "popup,width=720,height=820",
    );
    if (!popup) return;
    let timeoutId: number | undefined;
    const listener = (event: MessageEvent) => {
      if (event.origin !== window.location.origin) return;
      if (event.data?.type !== "everruns:connection-complete") return;
      if (event.data?.provider !== provider) return;
      window.removeEventListener("message", listener);
      if (timeoutId !== undefined) window.clearTimeout(timeoutId);
      // A failed sign-in also reports back; keep the card open with the reason.
      if (event.data?.status === "error") {
        setSubmissionError(connectErrorMessage(event.data?.connect_error));
        return;
      }
      setSubmissionError(null);
      void handleConnected();
    };
    window.addEventListener("message", listener);
    // Auto-cleanup listener after 2 minutes to prevent leaks if popup is
    // closed without completing the flow.
    timeoutId = window.setTimeout(
      () => {
        window.removeEventListener("message", listener);
      },
      2 * 60 * 1000,
    );
  };
  const handleOpenSetup = () => {
    if (!effectiveSetupUrl) return;
    window.open(effectiveSetupUrl, "_blank", "noopener,noreferrer");
    setSetupOpened(true);
  };

  const handleCancelled = async () => {
    setStatus("submitting");
    try {
      await submitToolResults(sessionId, [
        {
          tool_call_id: toolCallId,
          error: "Connection setup cancelled by user",
        },
      ]);
    } catch {
      // best-effort
    }
    setStatus("cancelled");
  };

  if (isCompleted) {
    const wasSuccess = status === "connected" || existingResult?.success;
    return (
      <div
        className={cn(
          "flex items-center gap-2 px-3 py-1.5 text-sm",
          wasSuccess ? "text-success" : "text-muted-foreground",
        )}
      >
        {wasSuccess ? <Check className="h-4 w-4" /> : <X className="h-4 w-4" />}
        <ProviderIcon iconName={icon} className="h-4 w-4" />
        {wasSuccess
          ? ui("{value0} connected", { value0: displayName })
          : ui("{value0} connection cancelled", { value0: displayName })}
      </div>
    );
  }

  return (
    <>
      <div className="flex items-center gap-3 border border-border bg-muted/50 px-4 py-3">
        <ProviderIcon iconName={icon} className="h-5 w-5 text-foreground" />
        <div className="flex-1 min-w-0">
          <p className="text-sm font-medium text-foreground">
            {hasStructuredSetup
              ? setupTitle
              : ui("{value0} connection required", { value0: displayName })}
          </p>
          <p className="text-xs text-muted-foreground">
            {hasStructuredSetup
              ? setupDescription
              : ui("Connect your {value0} account to continue", {
                  value0: displayName,
                })}
          </p>
          {hasStructuredSetup && !safeSetupUrl && !agentRoutePending && (
            <p className="mt-1 text-xs text-destructive">{ui("The setup link is unavailable.")}</p>
          )}
          {submissionError && <p className="mt-1 text-xs text-destructive">{submissionError}</p>}
        </div>
        <div className="flex items-center gap-2">
          <Button
            size="sm"
            variant="ghost"
            onClick={handleCancelled}
            disabled={status === "submitting"}
            className="text-muted-foreground"
          >
            {ui("Skip")}
          </Button>
          {usesSetupPage ? (
            setupOpened ? (
              <Button
                size="sm"
                onClick={() => void handleConnected()}
                disabled={status === "submitting"}
              >
                <Check className="h-3.5 w-3.5 mr-1" />
                {ui("I've connected, continue")}
              </Button>
            ) : (
              <Button
                size="sm"
                onClick={handleOpenSetup}
                disabled={status === "submitting" || !effectiveSetupUrl}
              >
                <LinkIcon className="h-3.5 w-3.5 mr-1" />
                {subject === "agent" ? ui("Open agent MCP") : ui("Open connections")}
              </Button>
            )
          ) : (
            <Button
              size="sm"
              onClick={() => (isOAuth ? handleOAuthConnect() : setDialogOpen(true))}
              disabled={status === "submitting" || providerLookupPending}
            >
              <LinkIcon className="h-3.5 w-3.5 mr-1" />
              {providerLookupPending ? ui("Loading…") : ui("Connect")}
            </Button>
          )}
        </div>
      </div>

      {!usesSetupPage && !isOAuth && (
        <ApiKeyDialog
          provider={providerInfo ?? null}
          open={dialogOpen}
          onOpenChange={(open) => {
            setDialogOpen(open);
            // If dialog was closed without connecting (no onConnected callback fired)
            // we don't submit cancellation — user might reopen
          }}
          onConnected={handleConnected}
        />
      )}
    </>
  );
}
