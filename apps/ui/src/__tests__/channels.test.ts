import { DEFAULT_CHANNEL_TOKEN_LENGTH, generateChannelToken } from "@/lib/channel-tokens";
import { channelPublishControl } from "@/lib/channel-display";
import {
  channelDisplayName,
  channelFacts,
  channelStatus,
} from "@/components/agents/channels/channel-summary";
import {
  buildDiscordConfig,
  isDiscordConfigValid,
} from "@/components/agents/channels/discord-fields";
import {
  buildChannelConfig,
  getDefaultChannelFormState,
} from "@/components/agents/channels/channel-form";
import type { AgentChannel } from "@/lib/api/types";

function channel(overrides: Partial<AgentChannel>): AgentChannel {
  return {
    id: "appchan_1",
    channel_type: "api",
    channel_config: {},
    enabled: true,
    status: "draft",
    created_at: "2026-10-29T00:00:00Z",
    updated_at: "2026-10-29T00:00:00Z",
    ...overrides,
  };
}

describe("generateChannelToken", () => {
  it("generates 63-character URL-safe tokens by default", () => {
    const token = generateChannelToken();

    expect(token).toHaveLength(DEFAULT_CHANNEL_TOKEN_LENGTH);
    expect(token).toMatch(/^[A-Za-z0-9_-]+$/);
  });
});

describe("channel publish", () => {
  it("opens a closed channel in one step, including one stored as disabled", () => {
    expect(channelPublishControl({ enabled: true, status: "draft" })).toMatchObject({
      label: "Draft",
      live: false,
      hint: "Publish opens this channel to callers.",
    });
    expect(channelPublishControl({ enabled: false, status: "disabled" })).toMatchObject({
      label: "Draft",
      live: false,
      hint: "Publish opens this channel to callers.",
    });
    expect(channelPublishControl({ enabled: true, status: "live" })).toMatchObject({
      label: "Published",
      live: true,
      hint: "Unpublish closes this channel. Publish again to open it.",
    });
  });
});

describe("channel summary", () => {
  it("names a channel by its own name, else its type", () => {
    expect(channelDisplayName(channel({}))).toBe("Agent API");
  });

  it("calls a channel published only when it is enabled and live", () => {
    expect(channelStatus(channel({ status: "live" }))).toBe("published");
    expect(channelStatus(channel({ status: "draft" }))).toBe("draft");
    expect(channelStatus(channel({ status: "live", enabled: false }))).toBe("draft");
  });

  it("flags a Slack channel with no app installed as needing setup, even when published", () => {
    expect(channelStatus(channel({ channel_type: "slack", status: "live" }))).toBe("needs_setup");
  });

  it("leads the facts with the type, then what matters about the setup", () => {
    expect(channelFacts(channel({}))).toEqual(["Agent API", "Called with an agent key"]);
  });
});

const discordConfig = {
  application_id: "10",
  guild_id: "20",
  bot_user_id: "30",
  channel_id: "40",
  public_key: "00".repeat(32),
  bot_token: "",
  bot_token_configured: true,
};

describe("Discord channel configuration", () => {
  it("keeps the saved token on ordinary settings edits", () => {
    expect(buildDiscordConfig(discordConfig)).not.toHaveProperty("bot_token");
    expect(buildDiscordConfig(discordConfig)).not.toHaveProperty("bot_token_configured");
    expect(buildDiscordConfig({ ...discordConfig, bot_token: " new-token " }).bot_token).toBe(
      "new-token",
    );
  });

  it("validates exact Discord IDs and public keys", () => {
    expect(isDiscordConfigValid(discordConfig)).toBe(true);
    expect(isDiscordConfigValid({ ...discordConfig, channel_id: "../40" })).toBe(false);
    expect(isDiscordConfigValid({ ...discordConfig, channel_id: "18446744073709551616" })).toBe(
      false,
    );
    expect(isDiscordConfigValid({ ...discordConfig, public_key: "bad" })).toBe(false);
  });

  it("includes Discord in the channel form without manufacturing a token", () => {
    const state = getDefaultChannelFormState("discord");
    expect(state.discord.bot_token).toBe("");
    expect(buildChannelConfig({ ...state, discord: discordConfig })).toEqual(
      buildDiscordConfig(discordConfig),
    );
  });
});

describe("Work Chat publication appearance", () => {
  it("preserves publisher appearance when editing other Work Chat settings", () => {
    const appearance = { theme: "chatgpt", color_mode: "dark" };
    const workChatChannel = {
      enabled: true,
      channel_type: "work_chat",
      channel_config: { appearance, interface_mode: "multi_chat" },
    } as unknown as AgentChannel;
    const state = getDefaultChannelFormState("work_chat", workChatChannel);
    expect(state.chatAppearance).toEqual(appearance);
    expect(buildChannelConfig({ ...state, chatMembership: "org_users" })).toMatchObject({
      appearance,
      membership: "org_users",
    });
    expect(
      buildChannelConfig({ ...state, chatAppearance: { theme: "everruns", color_mode: "light" } }),
    ).toMatchObject({ appearance: { theme: "everruns", color_mode: "light" } });
  });

  it("preserves the default appearance for a channel created before appearance configuration", () => {
    const state = getDefaultChannelFormState("work_chat");
    expect(buildChannelConfig(state)).toMatchObject({
      appearance: { theme: "current", color_mode: "system" },
    });
  });
});
