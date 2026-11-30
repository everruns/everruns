"use client";

import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { useUiTranslations } from "@/providers/locale-provider";
import { FormSection } from "./form-section";

export type DiscordConfig = {
  application_id: string;
  guild_id: string;
  bot_user_id: string;
  channel_id: string;
  public_key: string;
  bot_token: string;
  bot_token_configured?: boolean;
};
export const emptyDiscordConfig: DiscordConfig = {
  application_id: "",
  guild_id: "",
  bot_user_id: "",
  channel_id: "",
  public_key: "",
  bot_token: "",
};
export function buildDiscordConfig(value: DiscordConfig) {
  return {
    application_id: value.application_id.trim(),
    guild_id: value.guild_id.trim(),
    bot_user_id: value.bot_user_id.trim(),
    channel_id: value.channel_id.trim(),
    public_key: value.public_key.trim(),
    ...(value.bot_token.trim() ? { bot_token: value.bot_token.trim() } : {}),
  };
}
export function isDiscordConfigValid(value: DiscordConfig) {
  return (
    [value.application_id, value.guild_id, value.bot_user_id, value.channel_id].every(
      (id) =>
        /^\d{1,20}$/.test(id.trim()) &&
        BigInt(id.trim()) > BigInt(0) &&
        BigInt(id.trim()) <= BigInt("18446744073709551615"),
    ) && /^[a-fA-F0-9]{64}$/.test(value.public_key.trim())
  );
}
export function DiscordFields({
  value,
  onChange,
}: {
  value: DiscordConfig;
  onChange: (value: DiscordConfig) => void;
}) {
  const ui = useUiTranslations();
  const fields: [keyof DiscordConfig, string][] = [
    ["application_id", "Application ID"],
    ["guild_id", "Server ID"],
    ["bot_user_id", "Bot user ID"],
    ["channel_id", "Discord channel ID"],
    ["public_key", "Application public key"],
    ["bot_token", "Bot token"],
  ];
  return (
    <FormSection
      title="Discord bot"
      hint="Mention the bot or reply to one of its messages. No public callback URL is needed."
    >
      <p className="text-sm text-muted-foreground">
        {ui(
          "Install your bot with permission to view channels, send messages and read message history.",
        )}
      </p>
      <a
        href="https://discord.com/developers/applications"
        target="_blank"
        rel="noopener noreferrer"
        className="block text-sm underline"
      >
        {ui("Open Discord Developer Portal")}
      </a>
      {fields.map(([key, label]) => (
        <div key={key} className="space-y-2">
          <Label htmlFor={`discord-${key}`}>{ui(label)}</Label>
          <Input
            id={`discord-${key}`}
            type={key === "bot_token" ? "password" : "text"}
            autoComplete="off"
            value={String(value[key] ?? "")}
            placeholder={
              key === "bot_token" && value.bot_token_configured
                ? ui("Leave blank to keep existing secret")
                : undefined
            }
            onChange={(event) => onChange({ ...value, [key]: event.target.value })}
          />
        </div>
      ))}
    </FormSection>
  );
}
