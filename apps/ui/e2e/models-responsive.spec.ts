import { expect, test, type Page } from "@playwright/test";

test.use({ deviceScaleFactor: 2 });

const DEFAULT_ORG_ID = "org_00000000000000000000000000000001";

const providers = [
  {
    id: "provider-openai",
    name: "OpenAI",
    provider_type: "openai",
    status: "active",
    api_key_set: true,
    base_url: null,
    created_at: "2026-07-01T00:00:00Z",
    updated_at: "2026-07-01T00:00:00Z",
  },
];

const models = [
  {
    id: "model-gpt-6-2-sol",
    model_id: "gpt-6.2-sol",
    display_name: "GPT-6.2 Sol",
    provider_id: "provider-openai",
    provider_name: "OpenAI",
    provider_type: "openai",
    model_vendor: "openai",
    healthy: true,
    enabled: true,
    capabilities: ["chat", "function_calling", "vision"],
    profile: {
      name: "GPT-6.2 Sol",
      family: "gpt-6.2-sol",
      release_date: "2026-07-09",
      reasoning: true,
      reasoning_effort: {
        values: [
          { value: "low", name: "Low" },
          { value: "medium", name: "Medium" },
          { value: "high", name: "High" },
          { value: "xhigh", name: "Extra High" },
          { value: "max", name: "Max" },
        ],
        default: "low",
      },
      tool_call: true,
      attachment: true,
      structured_output: true,
    },
    created_at: "2026-07-09T00:00:00Z",
    updated_at: "2026-07-09T00:00:00Z",
  },
];

async function mockAppApi(page: Page) {
  let organization = {
    id: DEFAULT_ORG_ID,
    name: "Default",
    onboarding_completed_at: "2026-11-01T00:00:00Z",
    default_model_id: models[0].id,
    small_model_id: models[0].id,
    coding_model_id: models[0].id,
    research_model_id: models[0].id,
    default_model_request_defaults: { reasoning_effort: "low" },
    small_model_request_defaults: { reasoning_effort: "low" },
    coding_model_request_defaults: { reasoning_effort: "low" },
    research_model_request_defaults: { reasoning_effort: "low" },
    default_harness_id: null,
    base_harness_id: null,
  };
  await page.route("**/api/v1/**", async (route) => {
    const pathname = new URL(route.request().url()).pathname;
    let json: unknown;

    if (pathname === "/api/v1/platform/auth/config") {
      json = {
        mode: "none",
        password_auth_enabled: false,
        oauth_providers: [],
        signup_enabled: false,
      };
    } else if (pathname === "/api/v1/platform/auth/me") {
      json = {
        id: "user-1",
        email: "dev@example.com",
        name: "Dev User",
        roles: [],
        email_verified: true,
        organizations: [{ public_id: DEFAULT_ORG_ID, name: "Default", role: "owner" }],
      };
    } else if (pathname.startsWith("/api/v1/platform/history/")) {
      json = [];
    } else if (pathname.endsWith("/feature-flags")) {
      json = {
        evals: false,
        voice: false,
        observers: false,
        public_chat: false,
      };
    } else if (pathname.endsWith("/switch-org")) {
      json = { success: true, org_id: DEFAULT_ORG_ID };
    } else if (pathname === "/api/v1/platform/providers") {
      json = { data: providers, has_more: false, total: providers.length };
    } else if (pathname === "/api/v1/platform/models/config") {
      // Manage controls render only for callers holding `org:models:manage`.
      json = { policies: { "model.view": true, "model.manage": true } };
    } else if (pathname === "/api/v1/platform/models") {
      json = { data: models, has_more: false, total: models.length };
    } else if (/^\/api\/v1\/platform\/orgs\/[^/]+$/.test(pathname)) {
      if (route.request().method() === "PATCH") {
        organization = { ...organization, ...route.request().postDataJSON() };
      }
      json = organization;
    } else {
      json = { data: [], has_more: false, total: 0 };
    }

    await route.fulfill({ json });
  });
}

test.describe("Models responsive layout", () => {
  test.beforeEach(async ({ context, page, baseURL }) => {
    const origin = new URL(baseURL ?? "http://localhost:9100");
    await context.addCookies([
      { name: "access_token", value: "e2e-only", domain: origin.hostname, path: "/" },
    ]);
    await mockAppApi(page);
  });

  test("a copied Gemini preset keeps Decision 2 out of chat jobs", async ({ page }) => {
    const decision = {
      id: "model-decision",
      model_id: "gemini-decision-2",
      display_name: "Gemini Decision 2",
      provider_id: "provider-gemini",
      provider_name: "Google Gemini",
      provider_type: "gemini",
      enabled: true,
      healthy: true,
      capabilities: ["decisions"],
      service: "decisions",
      profile: { decisions: { calibrated: true, primitives: ["noul", "choice", "score"] } },
    };
    await page.route("**/api/v1/platform/models", (route) =>
      route.fulfill({ json: { data: [...models, decision], has_more: false, total: 2 } }),
    );
    await page.route("**/api/v1/platform/model-presets", (route) =>
      route.fulfill({
        json: {
          data: [
            {
              id: "support",
              name: "Support",
              kind: "custom",
              read_only: false,
              agent_count: 0,
              chat_model_id: models[0].id,
              decision_model_id: decision.id,
            },
          ],
        },
      }),
    );
    await page.goto("/models/presets");
    const picker = page.getByRole("combobox", { name: "Decision", exact: true });
    await expect(picker).toContainText("Gemini Decision 2", { timeout: 20000 });
    await test.info().attach("gemini-decision-preset@2x", {
      body: await page
        .getByRole("region", { name: "Support", exact: true })
        .screenshot({ path: test.info().outputPath("decision-preset@2x.png") }),
      contentType: "image/png",
    });
    await picker.click();
    const option = page.getByRole("option", { name: /Gemini Decision 2/ });
    await expect(option).toBeVisible();
    await page.keyboard.press("Escape");
    await page.getByRole("combobox", { name: "Chat", exact: true }).click();
    await expect(page.getByRole("option", { name: /GPT-6.2 Sol/ })).toBeVisible();
    await expect(option).toHaveCount(0);
  });

  for (const viewport of [
    { name: "mobile", width: 390, height: 844 },
    { name: "desktop", width: 1440, height: 900 },
    { name: "compact desktop", width: 1024, height: 900 },
    { name: "tablet", width: 768, height: 900 },
  ]) {
    test(`keeps model content inside its row at ${viewport.name} width`, async ({ page }) => {
      await page.setViewportSize({ width: viewport.width, height: viewport.height });
      await page.goto("/models");

      const disableButton = page.getByRole("button", { name: "Disable" });
      await expect(disableButton).toBeVisible();

      const row = disableButton.locator(
        "xpath=ancestor::div[contains(@class, 'overflow-hidden')][1]",
      );
      const providerFilter = page.getByRole("combobox", { name: "Provider" });
      await expect(providerFilter).toBeVisible();
      const rowBox = await row.boundingBox();
      const buttonBox = await disableButton.boundingBox();
      const providerFilterBox = await providerFilter.boundingBox();

      expect(rowBox).not.toBeNull();
      expect(buttonBox).not.toBeNull();
      expect(providerFilterBox).not.toBeNull();
      expect(buttonBox!.x + buttonBox!.width).toBeLessThanOrEqual(rowBox!.x + rowBox!.width);
      expect(providerFilterBox!.x + providerFilterBox!.width).toBeLessThanOrEqual(viewport.width);
      expect(providerFilterBox!.y + providerFilterBox!.height).toBeLessThanOrEqual(rowBox!.y);
      expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(
        await page.evaluate(() => document.documentElement.clientWidth),
      );
    });
  }

  for (const width of [390, 1440]) {
    for (const colorScheme of ["light", "dark"] as const) {
      test(`saves model reasoning independently at ${width}px in ${colorScheme}`, async ({
        page,
        context,
        baseURL,
      }) => {
        await context.addCookies([
          {
            name: "everruns_theme",
            value: colorScheme,
            domain: new URL(baseURL!).hostname,
            path: "/",
          },
        ]);
        await page.setViewportSize({ width, height: 900 });
        await page.goto("/models/defaults");
        const efforts = {
          Default: "medium",
          Small: "low",
          Coding: "high",
          Research: "high",
        } as const;
        for (const label of Object.keys(efforts) as (keyof typeof efforts)[]) {
          const effort = page.getByRole("combobox", { name: `${label} model · Reasoning` });
          await expect(effort).toHaveValue("low");
          await expect(effort.locator('option[value="none"]')).toHaveCount(0);
          await effort.selectOption(efforts[label]);
        }
        const request = page.waitForRequest(
          (request) =>
            request.method() === "PATCH" && request.url().endsWith(`/orgs/${DEFAULT_ORG_ID}`),
        );
        await page.getByRole("button", { name: "Save model defaults", exact: true }).click();
        const body = (await request).postDataJSON();
        for (const label of Object.keys(efforts) as (keyof typeof efforts)[]) {
          const role = label.toLowerCase();
          expect(body).toMatchObject({
            [`${role}_model_id`]: models[0].id,
            [`${role}_model_request_defaults`]: { reasoning_effort: efforts[label] },
          });
        }
        expect(body).not.toHaveProperty("chat_model_id");
        await page.reload();
        for (const label of Object.keys(efforts) as (keyof typeof efforts)[]) {
          await expect(
            page.getByRole("combobox", { name: `${label} model · Reasoning` }),
          ).toHaveValue(efforts[label]);
        }
        expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(
          width,
        );
        const screenshotPath = `/tmp/model-defaults-${width}-${colorScheme}@2x.png`;
        await page.getByRole("region", { name: "Chat", exact: true }).screenshot({
          path: screenshotPath,
          fullPage: true,
        });
        await test.info().attach(`model-defaults-${width}-${colorScheme}@2x`, {
          path: screenshotPath,
          contentType: "image/png",
        });
      });
    }
  }

  test("filters providers in the toolbar without discarding other URL state", async ({ page }) => {
    await page.goto("/models?mode=grid");
    const providerFilter = page.getByRole("combobox", { name: "Provider" });
    await providerFilter.click();
    await page.getByRole("option", { name: "OpenAI", exact: true }).click();
    await expect(page).toHaveURL(/mode=grid&provider=provider-openai$/);
    await expect(providerFilter).toContainText("OpenAI");
    await expect(page.getByRole("button", { name: "Disable" })).toBeVisible();
    await providerFilter.click();
    await page.getByRole("option", { name: "All providers", exact: true }).click();
    await expect(page).toHaveURL(/models\?mode=grid$/);
  });
});
