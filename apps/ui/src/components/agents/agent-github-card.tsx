"use client";

// The agent page's GitHub section: who the agent is on GitHub, where that
// identity is installed, and what draws on it.
//
// Decision (D7, knowledge/integrations/github-model.md): GitHub is an identity,
// not a trigger, so it is a section of its own between Channels and Triggers.
// Triggers link here for setup instead of hosting it.
//
// Decision (D3): an agent without a GitHub identity chooses one explicitly:
// its own App (recommended), or the shared Everruns App through an account an
// org admin linked in Settings > Organization. The shared choice is offered
// only when the org has a link; nothing falls back to it silently. The two
// choices are rows that say what each one looks like on GitHub, so the copy
// names the consequence (whose name comments carry, which repositories it can
// reach) rather than the mechanism.
//
// Decision (D2): GitHub has no API to set an App logo, so a connected agent App
// shows a "Set the avatar" step: download the agent's avatar, open the App's
// settings page. Whether a logo is already set is not detected.

import {
  useLocale as useFormattingLocale,
  useUiTranslations,
} from "@/providers/locale-provider";

import { useState, type ReactNode } from "react";
import Link from "next/link";
import {
  ChevronDown,
  Download,
  ExternalLink,
  GitPullRequest,
  MoreHorizontal,
  Plus,
} from "lucide-react";
import {
  useAgentGitHub,
  useChooseAgentEverrunsApp,
  useDisconnectAgentGitHub,
  useSetAgentGitHubAsHelper,
} from "@/hooks/use-agent-github";
import { ConnectGitHubButton } from "@/components/agents/connect-github-button";
import { Badge } from "@/components/ui/badge";
import { Button, buttonVariants } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuPositioner,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { agentAvatarUrl } from "@/lib/api/agents";
import type { AgentAvatar } from "@/lib/api/agent-types";
import type {
  AgentGitHubAsHelper,
  AgentGitHubStatus,
} from "@/lib/api/agent-github";
import { pluralize } from "@/lib/formatting";

const KIND_LABELS: Record<NonNullable<AgentGitHubStatus["kind"]>, string> = {
  agent_app: "Its own GitHub App",
  everruns_app: "Shared Everruns App",
};

const CREATE_OWN_LABEL = "Create its App";
const USE_SHARED_LABEL = "Use the shared App";

function ChoiceRow({
  title,
  recommended = false,
  action,
  children,
}: {
  title: string;
  recommended?: boolean;
  action: ReactNode;
  children: ReactNode;
}) {
  const ui = useUiTranslations();
  return (
    <div className="flex flex-wrap items-start justify-between gap-3 py-3 last:pb-0">
      <div className="min-w-0 flex-[1_1_24rem] space-y-1">
        <h5 className="flex flex-wrap items-center gap-2 text-sm font-medium">
          {title}
          {recommended && <Badge variant="outline">{ui("Recommended")}</Badge>}
        </h5>
        <p className="text-sm text-muted-foreground">{children}</p>
      </div>
      <div className="flex flex-wrap items-center gap-2">{action}</div>
    </div>
  );
}

// Decision (D9, knowledge/integrations/github-model.md): an agent another
// agent starts (a subagent or thread) acts through the starting agent's own
// App by default; "own" keeps it on its own connection. Two bordered options,
// each saying whose bot the work shows under.
const AS_HELPER_OPTIONS: {
  value: AgentGitHubAsHelper;
  label: string;
  hint: string;
  isDefault?: boolean;
}[] = [
  {
    value: "inherit",
    label: "Use the starting agent's GitHub",
    hint: "Work shows under the starting agent's bot, limited to what this agent may do. When the starting agent has no App of its own, this agent's own GitHub is used.",
    isDefault: true,
  },
  {
    value: "own",
    label: "Use this agent's own GitHub",
    hint: "Work always shows under this agent's own GitHub, whoever starts it. Without a connection above, it gets no GitHub access as a helper.",
  },
];

function AsHelperChoice({
  agentId,
  value,
  onError,
}: {
  agentId: string;
  value: AgentGitHubAsHelper;
  onError: (message: string | null) => void;
}) {
  const ui = useUiTranslations();
  const save = useSetAgentGitHubAsHelper(agentId);
  const onChange = async (next: AgentGitHubAsHelper) => {
    if (next === value) return;
    onError(null);
    try {
      await save.mutateAsync(next);
    } catch (caught) {
      onError(
        caught instanceof Error
          ? caught.message
          : "Unable to save the setting.",
      );
    }
  };
  return (
    <fieldset className="space-y-2 border-t pt-3" disabled={save.isPending}>
      <legend className="sr-only">{ui("When another agent starts it")}</legend>
      <div className="space-y-1">
        <h5 className="text-sm font-medium" aria-hidden="true">
          {ui("When another agent starts it")}
        </h5>
        <p className="text-sm text-muted-foreground">
          {ui(
            "Helper sessions that another agent opens, for example as a thread or subagent.",
          )}
        </p>
      </div>
      {AS_HELPER_OPTIONS.map((option) => {
        const id = `github_as_helper_${option.value}`;
        const checked = value === option.value;
        return (
          <label
            key={option.value}
            htmlFor={id}
            className={`flex cursor-pointer items-start gap-3 border p-3 text-sm ${checked ? "border-primary ring-1 ring-primary" : ""}`}
          >
            <input
              id={id}
              type="radio"
              name="github_as_helper"
              className="mt-1"
              checked={checked}
              onChange={() => onChange(option.value)}
            />
            <span className="space-y-1">
              <span className="flex flex-wrap items-center gap-2 font-medium">
                {ui(option.label)}
                {option.isDefault && (
                  <Badge variant="outline">{ui("Default")}</Badge>
                )}
              </span>
              <span className="block text-muted-foreground">
                {ui(option.hint)}
              </span>
            </span>
          </label>
        );
      })}
    </fieldset>
  );
}

/** The GitHub section of the agent page, a sibling of Channels and Triggers. */
export function AgentGitHubSection({
  agentId,
  avatar,
  githubTriggerCount,
}: {
  agentId: string;
  avatar?: AgentAvatar | null;
  githubTriggerCount?: number;
}) {
  const ui = useUiTranslations();
  return (
    <section id="github" className="flex min-w-0 flex-col gap-3">
      <div>
        <h3 className="text-lg font-semibold tracking-tight">{ui("GitHub")}</h3>
        <p className="text-sm text-muted-foreground">
          {ui(
            "The name this agent uses when it reads code and comments on pull requests",
          )}
        </p>
      </div>
      <AgentGitHubCard
        agentId={agentId}
        avatar={avatar}
        githubTriggerCount={githubTriggerCount}
      />
    </section>
  );
}

function AvatarStep({
  avatar,
  settingsUrl,
}: {
  avatar?: AgentAvatar | null;
  settingsUrl: string | null;
}) {
  const ui = useUiTranslations();
  const largest = avatar ? Math.max(...avatar.sizes) : null;
  return (
    <div className="space-y-2 border-t pt-3">
      <h5 className="text-sm font-medium">{ui("Set the avatar")}</h5>
      <p className="text-sm text-muted-foreground">
        {ui(
          "GitHub shows this agent with a default logo until one is uploaded to its App, and GitHub offers no way to set it for you.",
        )}{" "}
        {avatar
          ? ui(
              "Download the agent's avatar, then upload it as the logo in the App's settings.",
            )
          : ui(
              "Upload a logo in the App's settings, or give the agent an avatar first.",
            )}
      </p>
      <div className="flex flex-wrap items-center gap-2">
        {avatar && largest !== null && (
          <a
            href={agentAvatarUrl(avatar, largest)}
            download="avatar.png"
            className={buttonVariants({ variant: "outline", size: "sm" })}
          >
            <Download className="size-4" /> {ui("Download avatar")}
          </a>
        )}
        {settingsUrl && (
          <a
            href={settingsUrl}
            target="_blank"
            rel="noopener noreferrer"
            className={buttonVariants({ variant: "outline", size: "sm" })}
          >
            {ui("Open App settings")} <ExternalLink className="size-4" />
          </a>
        )}
      </div>
    </div>
  );
}

export function AgentGitHubCard({
  agentId,
  avatar,
  githubTriggerCount,
}: {
  agentId: string;
  avatar?: AgentAvatar | null;
  /** GitHub triggers on this agent, when the caller already has them. */
  githubTriggerCount?: number;
}) {
  const { displayLocale } = useFormattingLocale();
  const ui = useUiTranslations();
  const { data: status, isLoading } = useAgentGitHub(agentId);
  const disconnect = useDisconnectAgentGitHub(agentId);
  const choose = useChooseAgentEverrunsApp(agentId);
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const onDisconnect = async () => {
    if (!status?.identity_id) return;
    setError(null);
    try {
      await disconnect.mutateAsync(status.identity_id);
      setConfirmOpen(false);
    } catch (caught) {
      setError(
        caught instanceof Error
          ? caught.message
          : "Unable to disconnect GitHub.",
      );
    }
  };

  const onChoose = async (connectionId: string) => {
    setError(null);
    try {
      await choose.mutateAsync(connectionId);
    } catch (caught) {
      setError(
        caught instanceof Error
          ? caught.message
          : "Unable to use the Everruns app.",
      );
    }
  };

  const kindLabel = status?.kind ? KIND_LABELS[status.kind] : null;
  const shared = status?.kind === "everruns_app";
  // The choice is offered only before the agent has an App of its own.
  const choices =
    status && !status.app_created ? status.everruns_app_installations : [];

  return (
    <Card>
      <CardContent className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-4">
          <div className="flex min-w-0 flex-[1_1_24rem] items-start gap-3">
            <span className="flex size-9 shrink-0 items-center justify-center border bg-muted">
              <GitPullRequest className="size-4" aria-hidden="true" />
            </span>
            <div className="min-w-0 space-y-1">
              <h4 className="break-words font-medium">
                {status?.bot_login ?? ui("GitHub")}
              </h4>
              {kindLabel && (
                <p className="text-sm text-muted-foreground">{kindLabel}</p>
              )}
              {isLoading || !status ? (
                <p className="text-sm text-muted-foreground">
                  {ui("Loading GitHub status…")}
                </p>
              ) : status.connected ? (
                <>
                  <p className="break-words text-sm">
                    {status.account ?? ui("GitHub App installed")}
                  </p>
                  <p className="text-sm text-muted-foreground">
                    {status.repository_selection === "selected"
                      ? ui("Selected repositories")
                      : ui("All repositories")}
                  </p>
                </>
              ) : status.app_created ? (
                <p className="text-sm text-muted-foreground">
                  {ui(
                    "The agent's GitHub App exists but is not installed yet. Finish installing it and pick the repositories the agent may use.",
                  )}
                </p>
              ) : (
                <p className="text-sm text-muted-foreground">
                  {ui(
                    "Not connected. Choose how this agent appears on GitHub.",
                  )}
                </p>
              )}
            </div>
          </div>
          {status?.connected ? (
            <div className="flex flex-wrap items-center gap-2">
              {status.app_url && (
                <a
                  href={status.app_url}
                  target="_blank"
                  rel="noopener noreferrer"
                  className={buttonVariants({ variant: "outline", size: "sm" })}
                >
                  {ui("Manage on GitHub")} <ExternalLink className="size-4" />
                </a>
              )}
              <Button
                variant="outline"
                size="sm"
                onClick={() => setConfirmOpen(true)}
              >
                {ui("Disconnect")}
              </Button>
            </div>
          ) : status?.app_created ? (
            <div className="flex flex-wrap items-center gap-2">
              <ConnectGitHubButton agentId={agentId} status={status} />
              {/* An App that was never installed can be forgotten, e.g. to
                  create it in an organization instead of a personal account. */}
              <DropdownMenu>
                <DropdownMenuTrigger
                  className={buttonVariants({ variant: "ghost", size: "icon" })}
                  aria-label={ui("GitHub actions")}
                >
                  <MoreHorizontal className="size-4" />
                </DropdownMenuTrigger>
                <DropdownMenuPositioner>
                  <DropdownMenuContent>
                    <DropdownMenuItem
                      onClick={onDisconnect}
                      disabled={disconnect.isPending}
                    >
                      {ui("Start over")}
                    </DropdownMenuItem>
                  </DropdownMenuContent>
                </DropdownMenuPositioner>
              </DropdownMenu>
            </div>
          ) : null}
        </div>
        {!isLoading && status && (
          <AsHelperChoice
            agentId={agentId}
            value={status.as_helper ?? "inherit"}
            onError={setError}
          />
        )}
        {!isLoading && status && !status.connected && !status.app_created && (
          // Each choice is one row: what it is, what the user sees on GitHub
          // as a result, and its own button. "Recommended" sits on the title
          // so it reads as advice about the option, not about a button.
          <div className="divide-y border-t">
            <ChoiceRow
              title={ui("Give it its own GitHub App")}
              recommended={choices.length > 0}
              action={
                <ConnectGitHubButton
                  agentId={agentId}
                  status={status}
                  label={CREATE_OWN_LABEL}
                />
              }
            >
              {ui(
                "Comments and reviews appear under the agent's own name. You create the App in your personal GitHub account or in a GitHub organization, and it can only work on that account's repositories.",
              )}
            </ChoiceRow>
            {choices.length > 0 && (
              <ChoiceRow
                title={ui("Use the shared Everruns App")}
                action={
                  <DropdownMenu>
                    <DropdownMenuTrigger
                      className={buttonVariants({
                        variant: "outline",
                        size: "sm",
                      })}
                      disabled={choose.isPending}
                    >
                      {USE_SHARED_LABEL}{" "}
                      <ChevronDown className="size-4" aria-hidden="true" />
                    </DropdownMenuTrigger>
                    <DropdownMenuPositioner align="end">
                      <DropdownMenuContent className="w-60">
                        <DropdownMenuGroup>
                          <DropdownMenuLabel>{ui("Work on")}</DropdownMenuLabel>
                          {choices.map((choice) => (
                            <DropdownMenuItem
                              key={choice.connection_id}
                              onClick={() => onChoose(choice.connection_id)}
                            >
                              <span className="truncate">{choice.account}</span>
                            </DropdownMenuItem>
                          ))}
                        </DropdownMenuGroup>
                      </DropdownMenuContent>
                    </DropdownMenuPositioner>
                  </DropdownMenu>
                }
              >
                {ui(
                  "Nothing to create. Comments appear under the Everruns App's name, shared with every agent that uses it. It works only on GitHub accounts an admin of your organization already connected:",
                )}{" "}
                {choices.map((choice) => choice.account).join(", ")}.
              </ChoiceRow>
            )}
          </div>
        )}
        {status?.connected && status.missing_permissions.length > 0 && (
          <p className="border bg-muted/50 p-3 text-sm" role="status">
            {ui(
              "This agent's GitHub App was created before CI triggers and lacks",
            )}{" "}
            {status.missing_permissions.join(", ")}
            {ui(
              ". Open the App settings on GitHub, grant those permissions, subscribe to the Workflow run and Check suite events, then accept the change on the installation.",
            )}
          </p>
        )}
        {status?.connected && status.kind === "agent_app" && (
          <AvatarStep
            avatar={avatar}
            settingsUrl={status.app_settings_url ?? status.app_url}
          />
        )}
        {status?.connected && (
          <div className="flex flex-wrap items-center gap-2 border-t pt-3">
            <Link
              href={`/agents/${agentId}/triggers/new?type=github`}
              className={buttonVariants({ size: "sm" })}
            >
              <Plus className="size-4" /> {ui("Add pull request trigger")}
            </Link>
            <Link
              href={`/agents/${agentId}?tab=integrations#triggers`}
              className={buttonVariants({ variant: "ghost", size: "sm" })}
            >
              {githubTriggerCount === undefined
                ? ui("GitHub triggers")
                : ui("{value0} GitHub {value1}", {
                    value0: githubTriggerCount,
                    value1: pluralize(
                      githubTriggerCount,
                      "trigger",
                      undefined,
                      displayLocale,
                    ),
                  })}
            </Link>
          </div>
        )}
        {error && <p className="text-sm text-destructive">{error}</p>}
      </CardContent>

      <Dialog open={confirmOpen} onOpenChange={setConfirmOpen}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{ui("Disconnect GitHub?")}</DialogTitle>
            <DialogDescription>
              {shared
                ? ui(
                    "The agent stops acting as the Everruns App. The installation stays linked to the organization. GitHub triggers will stop firing.",
                  )
                : ui(
                    "This uninstalls the agent's GitHub App. GitHub triggers will stop firing.",
                  )}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="outline" onClick={() => setConfirmOpen(false)}>
              {ui("Cancel")}
            </Button>
            <Button
              variant="destructive"
              onClick={onDisconnect}
              disabled={disconnect.isPending}
            >
              {ui("Disconnect")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </Card>
  );
}
