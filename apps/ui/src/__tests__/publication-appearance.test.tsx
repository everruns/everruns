import {
  buildChannelConfig,
  getDefaultChannelFormState,
} from "@/components/agents/channels/channel-form";
import type { AgentChannel } from "@/lib/api/types";

it("preserves publisher appearance when editing other Work Chat settings", () => {
  const appearance = { theme: "chatgpt", color_mode: "dark" };
  const channel = {
    enabled: true,
    channel_type: "work_chat",
    channel_config: { appearance, interface_mode: "multi_chat" },
  } as unknown as AgentChannel;
  const state = getDefaultChannelFormState("work_chat", channel);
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
