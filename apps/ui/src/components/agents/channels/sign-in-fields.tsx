"use client";

import { useUiTranslations } from "@/providers/locale-provider";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";

/** Switch plus client ID field for the AgentID channel preset. */
export function AgentIdSignInFields({
  idPrefix,
  description,
  enabled,
  clientId,
  onEnabledChange,
  onClientIdChange,
}: {
  idPrefix: string;
  description: string;
  enabled: boolean;
  clientId: string;
  onEnabledChange: (checked: boolean) => void;
  onClientIdChange: (value: string) => void;
}) {
  const ui = useUiTranslations();
  return (
    <div className="space-y-3">
      <div className="flex items-center justify-between border p-3">
        <div>
          <p className="text-sm font-medium">{ui("AgentID sign-in")}</p>
          <p className="text-xs text-muted-foreground">{description}</p>
        </div>
        <Switch
          checked={enabled}
          onCheckedChange={onEnabledChange}
          aria-label={ui("AgentID sign-in")}
        />
      </div>
      {enabled && (
        <div className="space-y-2">
          <Label htmlFor={`${idPrefix}_agentid_client_id`}>{ui("AgentID client ID")}</Label>
          <Input
            id={`${idPrefix}_agentid_client_id`}
            value={clientId}
            onChange={(event) => onClientIdChange(event.target.value)}
            className="font-mono"
            placeholder={ui("b7d41e0a-2c65-4f8b-9d31-0a5e7c2f4b18")}
          />
          <p className="text-xs text-muted-foreground">
            {ui(
              "The client ID of your app in the AgentID console. Tokens must be issued for it and last ten minutes; AgentID is a sign-in, not a long-lived API key.",
            )}
          </p>
        </div>
      )}
    </div>
  );
}
