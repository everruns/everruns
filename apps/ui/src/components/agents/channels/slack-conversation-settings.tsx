"use client";

import { useUiTranslations } from "@/providers/locale-provider";
import { Switch } from "@/components/ui/switch";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import type { SessionStrategy, SlackResponsePolicy } from "@/lib/api/types";
import { getSessionStrategyDisplayName } from "@/lib/channel-display";

const SLACK_SESSION_DESCRIPTIONS: Record<SessionStrategy, string> = {
  coordinated:
    "One coordinator session per Slack channel. Work runs in threads that answer people where they asked, and later messages there go to the thread doing the work.",
  per_thread: "Each Slack thread has its own session and conversation history.",
  per_channel:
    "Channel conversations share one session and history across all threads in that channel.",
  per_user: "Each person shares one session across their channel conversations with this channel.",
};

export function SlackConversationSettings({
  idPrefix = "slack",
  sessionStrategy,
  onSessionStrategyChange,
  responsePolicy,
  onResponsePolicyChange,
}: {
  idPrefix?: string;
  sessionStrategy: SessionStrategy;
  responsePolicy: SlackResponsePolicy;
  onResponsePolicyChange: (value: SlackResponsePolicy) => void;
  onSessionStrategyChange: (value: SessionStrategy) => void;
}) {
  const ui = useUiTranslations();
  return (
    <section className="space-y-4" aria-labelledby={`${idPrefix}_conversation_heading`}>
      <div className="space-y-1">
        <h3 id={`${idPrefix}_conversation_heading`} className="text-sm font-medium">
          {ui("Conversation behavior")}
        </h3>
        <p className="text-xs leading-relaxed text-muted-foreground">
          {ui(
            "Choose how conversations share context and when the agent responds. How the agent replies is set by Communication in its agent settings.",
          )}
        </p>
      </div>
      <div className="grid gap-4">
        <div className="min-w-0 space-y-2">
          <Label htmlFor={`${idPrefix}_session_strategy`}>{ui("Session strategy")}</Label>
          <Select
            value={sessionStrategy}
            onValueChange={(value) => onSessionStrategyChange(value as SessionStrategy)}
          >
            <SelectTrigger
              id={`${idPrefix}_session_strategy`}
              className="w-full"
              aria-describedby={`${idPrefix}_session_strategy_description`}
            >
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="coordinated">
                {getSessionStrategyDisplayName("coordinated")}
              </SelectItem>
              <SelectItem value="per_thread">
                {getSessionStrategyDisplayName("per_thread")}
              </SelectItem>
              <SelectItem value="per_channel">
                {getSessionStrategyDisplayName("per_channel")}
              </SelectItem>
              <SelectItem value="per_user">{getSessionStrategyDisplayName("per_user")}</SelectItem>
            </SelectContent>
          </Select>
          <p
            id={`${idPrefix}_session_strategy_description`}
            className="text-xs leading-relaxed text-muted-foreground"
          >
            {SLACK_SESSION_DESCRIPTIONS[sessionStrategy]}
          </p>
        </div>
      </div>
      <div className="space-y-2">
        <Label htmlFor={`${idPrefix}_response_policy`}>{ui("Response policy")}</Label>
        <Select
          value={responsePolicy}
          onValueChange={(value) => onResponsePolicyChange(value as SlackResponsePolicy)}
        >
          <SelectTrigger
            id={`${idPrefix}_response_policy`}
            className="w-full"
            aria-describedby={`${idPrefix}_response_policy_description`}
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="all_messages">{ui("All messages")}</SelectItem>
            <SelectItem value="mentions_only">{ui("Mentions only")}</SelectItem>
            <SelectItem value="relevant_messages">{ui("Relevant messages")}</SelectItem>
          </SelectContent>
        </Select>
        <p
          id={`${idPrefix}_response_policy_description`}
          className="text-xs leading-relaxed text-muted-foreground"
        >
          {responsePolicy === "all_messages"
            ? ui("Respond to every message received by this channel.")
            : responsePolicy === "mentions_only"
              ? ui("Respond only to direct messages and @mentions.")
              : ui(
                  "Respond to direct messages, @mentions, and clear requests within the agent’s purpose. Stay silent on unrelated or uncertain messages.",
                )}
        </p>
      </div>
    </section>
  );
}

export function SlackAgentPaneSettings({
  enabled,
  configured,
  onChange,
  idPrefix = "slack",
}: {
  enabled: boolean;
  configured: boolean;
  onChange: (enabled: boolean) => void;
  idPrefix?: string;
}) {
  const ui = useUiTranslations();
  return (
    <div className="space-y-2 border-t pt-4">
      <div className="flex items-center justify-between gap-4">
        <Label htmlFor={`${idPrefix}_agent_surface`}>{ui("Slack agent pane")}</Label>
        <Switch id={`${idPrefix}_agent_surface`} checked={enabled} onCheckedChange={onChange} />
      </div>
      <p className="text-xs text-muted-foreground">
        {ui(
          "Show this agent in Slack’s agent pane alongside its channel bot. Requires the assistant:write permission.",
        )}
      </p>
      {enabled && configured && (
        <p className="text-xs text-muted-foreground">
          {ui(
            "Save changes, update the existing Slack app with a fresh manifest under Configure manually, and reinstall it to grant the permission.",
          )}
        </p>
      )}
    </div>
  );
}

export function SlackPrivateApprovalSettings({
  enabled,
  onChange,
  idPrefix = "slack",
}: {
  enabled: boolean;
  onChange: (enabled: boolean) => void;
  idPrefix?: string;
}) {
  const ui = useUiTranslations();
  return (
    <div className="space-y-2 border-t pt-4">
      <div className="flex items-center justify-between gap-4">
        <Label htmlFor={`${idPrefix}_private_approvals`}>{ui("Private approval cards")}</Label>
        <Switch
          id={`${idPrefix}_private_approvals`}
          checked={enabled}
          onCheckedChange={onChange}
          aria-describedby={`${idPrefix}_private_approvals_help`}
        />
      </div>
      <p id={`${idPrefix}_private_approvals_help`} className="text-xs text-muted-foreground">
        {ui(
          "Show approval cards only to the requester. If a card disappears, answer the pending request in Everruns. Agent replies remain visible in the conversation.",
        )}
      </p>
    </div>
  );
}
