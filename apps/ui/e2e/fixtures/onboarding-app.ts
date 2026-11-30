import { expect, type Page } from "@playwright/test";

export const ORG = "org_00000000000000000000000000000001";
const SESSION = "session_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const managed = {
  id: "provider_managed",
  name: "Shared OpenRouter",
  provider_type: "openrouter",
  api_key_set: false,
  managed: true,
  status: "active",
  created_at: "",
  updated_at: "",
};
const chatModel = (id: string, provider = managed, enabled = true) => ({
  id,
  provider_id: provider.id,
  provider_name: provider.name,
  provider_type: provider.provider_type,
  model_id: id === "model_main" ? "meta/muse-spark-1.3-contributor" : "gpt-6.2-sol",
  display_name: id === "model_main" ? "Muse Spark" : "GPT-6.2 Sol",
  service: "chat",
  capabilities: ["chat"],
  enabled,
  healthy: true,
  is_favorite: true,
  created_at: "",
  updated_at: "",
  profile: { family: id === "model_main" ? "muse" : "gpt", release_date: "2026-11-01" },
});
const driver = (id: string) => ({
  driver: id,
  supports_oauth: id === "openrouter",
  credential_schema: {
    fields: [
      { name: "api_key", label: "API key", field_type: "password", required: id !== "openrouter" },
    ],
    instructions_markdown: "",
  },
});

export async function mockOnboardingApi(page: Page) {
  const state = {
    providers: [{ ...managed }],
    models: [chatModel("model_main")],
    defaultModel: "model_main",
    updates: [] as Record<string, unknown>[],
    creates: [] as Record<string, unknown>[],
    completed: false,
  };
  await page.route("**/api/v1/**", async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const path = url.pathname;
    let json: unknown = { data: [], has_more: false, total: 0 };
    if (path === "/api/v1/platform/auth/config") {
      json = {
        mode: "none",
        password_auth_enabled: false,
        oauth_providers: [],
        signup_enabled: false,
      };
    } else if (path === "/api/v1/platform/auth/me") {
      json = {
        id: "user-1",
        email: "dev@example.com",
        name: "Dev User",
        roles: [],
        email_verified: true,
        organizations: [{ public_id: ORG, name: "Demo team", role: "owner" }],
      };
    } else if (path.endsWith("/switch-org")) {
      json = { success: true, org_id: ORG };
    } else if (path === "/api/v1/platform/orgs/" + ORG || path.endsWith("/onboarding/complete")) {
      if (request.method() === "PATCH") {
        const body = request.postDataJSON();
        state.updates.push(body);
        state.defaultModel = body.default_model_id ?? state.defaultModel;
      }
      if (path.endsWith("/onboarding/complete")) state.completed = true;
      json = {
        id: ORG,
        name: "Demo team",
        default_model_id: state.defaultModel,
        default_harness_id: "harness_default",
        base_harness_id: "harness_base",
        onboarding_completed_at: state.completed ? "2026-11-29T00:00:00Z" : null,
      };
    } else if (path.endsWith("/feature-flags")) {
      json = {};
    } else if (path === "/api/v1/platform/harnesses") {
      json = {
        data: [
          { id: "harness_default", name: "generic" },
          { id: "harness_base", name: "base" },
        ],
        has_more: false,
      };
    } else if (path === "/api/v1/platform/providers/config") {
      json = {
        policies: { "provider.manage": true, "model.manage": true },
        drivers: ["openai", "anthropic", "openrouter"].map(driver),
      };
    } else if (path === "/api/v1/platform/providers/check-credentials") {
      const body = request.postDataJSON();
      const key = body.api_key ?? body.credentials?.api_key;
      json =
        key === "rejected"
          ? { status: "rejected", message: "The provider rejected this API key." }
          : { status: "valid", models: 1 };
    } else if (path === "/api/v1/platform/providers") {
      if (request.method() === "POST") {
        const body = request.postDataJSON();
        state.creates.push(body);
        const account = {
          ...managed,
          id: "provider_new",
          name: body.name,
          provider_type: body.provider_type,
          managed: false,
          api_key_set: !!body.credentials?.api_key,
        };
        state.providers.push(account);
        if (account.api_key_set) state.models.push(chatModel("model_new", account, false));
        json = account;
      } else json = { data: state.providers, has_more: false, total: state.providers.length };
    } else if (path.endsWith("/oauth/authorize")) {
      expect(url.searchParams.get("return_to")).toBe("setup");
      const account = state.providers.find((provider) => provider.id === "provider_new")!;
      account.api_key_set = true;
      state.models.push(chatModel("model_new", account, false));
      await route.fulfill({
        status: 302,
        headers: {
          location: "/orgs/" + ORG + "/setup?connected=openrouter&connected_provider=provider_new",
        },
      });
      return;
    } else if (path === "/api/v1/platform/providers/provider_new") {
      json = state.providers.find((provider) => provider.id === "provider_new");
    } else if (path.endsWith("/models/review")) {
      json = state.providers.find((provider) => provider.id === "provider_new");
    } else if (path === "/api/v1/platform/models") {
      json = { data: state.models, total: state.models.length, has_more: false };
    } else if (path === "/api/v1/platform/models/model_new" && request.method() === "PATCH") {
      const model = state.models.find((item) => item.id === "model_new")!;
      model.enabled = request.postDataJSON().enabled;
      json = model;
    } else if (
      path === "/api/v1/platform/application-launchers" ||
      path.endsWith("/tasks") ||
      path.endsWith("/participants")
    ) {
      json = [];
    } else if (path.endsWith("/config")) {
      json = { policies: {} };
    } else if (path.endsWith("/platform-chat") || path === "/api/v1/platform/sessions/" + SESSION) {
      json = {
        id: SESSION,
        organization_id: ORG,
        agent_id: "agent_platform",
        harness_id: "harness_default",
        status: "idle",
        source: "chat",
        title: "Main chat",
        tags: ["chat", "platform-chat-starter"],
        created_at: "",
        updated_at: "",
        parent_session_id: null,
      };
    }
    await route.fulfill({ json });
  });
  return state;
}
