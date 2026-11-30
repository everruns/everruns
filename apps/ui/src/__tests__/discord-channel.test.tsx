import {
  buildDiscordConfig,
  isDiscordConfigValid,
} from "@/components/agents/channels/discord-fields";
import {
  buildChannelConfig,
  getDefaultChannelFormState,
} from "@/components/agents/channels/channel-form";

const config = {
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
    expect(buildDiscordConfig(config)).not.toHaveProperty("bot_token");
    expect(buildDiscordConfig(config)).not.toHaveProperty("bot_token_configured");
    expect(buildDiscordConfig({ ...config, bot_token: " new-token " }).bot_token).toBe("new-token");
  });
  it("validates exact Discord IDs and public keys", () => {
    expect(isDiscordConfigValid(config)).toBe(true);
    expect(isDiscordConfigValid({ ...config, channel_id: "../40" })).toBe(false);
    expect(isDiscordConfigValid({ ...config, channel_id: "18446744073709551616" })).toBe(false);
    expect(isDiscordConfigValid({ ...config, public_key: "bad" })).toBe(false);
  });
  it("includes Discord in the channel form without manufacturing a token", () => {
    const state = getDefaultChannelFormState("discord");
    expect(state.discord.bot_token).toBe("");
    expect(buildChannelConfig({ ...state, discord: config })).toEqual(buildDiscordConfig(config));
  });
});
