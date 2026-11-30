import { expect, test } from "@playwright/test";
import { ORG, mockOnboardingApi as setupApi } from "./fixtures/onboarding-app";

test.describe("additive provider onboarding", () => {
  test.setTimeout(120_000);
  test.use({ deviceScaleFactor: 2 });

  for (const [width, theme] of [
    [1440, "light"],
    [1440, "dark"],
    [390, "light"],
    [390, "dark"],
  ] as const) {
    test(
      "connects and chooses a model at " + width + "px in " + theme,
      async ({ page }, testInfo) => {
        await page.setViewportSize({ width, height: 1000 });
        await page.emulateMedia({ colorScheme: theme });
        const state = await setupApi(page);
        await page.goto("/orgs/" + ORG + "/setup");
        const connect = page.getByRole("button", { name: "Connect OpenAI", exact: true });
        await expect(connect).toBeVisible();
        await expect(
          page.getByRole("button", { name: "Connect Anthropic", exact: true }),
        ).toBeVisible();
        await expect(
          page.getByRole("button", { name: "Connect OpenRouter", exact: true }),
        ).toBeVisible();
        await connect.click();
        const dialog = page.getByRole("dialog");
        await expect(
          dialog.getByRole("heading", { name: "Connect OpenAI", exact: true }),
        ).toBeVisible();
        await dialog.getByLabel(/^API key/).fill("test-only-key");
        await expect(dialog.getByText(/Key valid/)).toBeVisible();
        await dialog.getByRole("button", { name: "Connect", exact: true }).click();
        await expect(
          dialog.getByRole("heading", { name: "Choose OpenAI models", exact: true }),
        ).toBeVisible();
        await dialog.getByRole("button", { name: "Enable 1 model", exact: true }).click();
        await expect(dialog).toHaveCount(0);
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth),
        ).toBe(true);
        expect(state.defaultModel).toBe("model_main");
        expect(state.updates).toHaveLength(0);
        await page.getByRole("combobox", { name: "Default model", exact: true }).click();
        await page.getByRole("option", { name: /GPT-6.2 Sol.*OpenAI/ }).click();
        await page.addStyleTag({ content: "nextjs-portal { display:none !important; }" });
        await testInfo.attach("provider-connections", {
          body: await page.screenshot({ fullPage: true, scale: "device" }),
          contentType: "image/png",
        });
        await page.getByRole("button", { name: "Continue", exact: true }).click();
        await expect(page.getByRole("link", { name: /Open Platform Chat/ })).toBeVisible();
        expect(state.providers.filter((provider) => provider.managed)).toHaveLength(1);
        expect(state.providers.filter((provider) => !provider.managed)).toHaveLength(1);
        expect(state.updates).toEqual([expect.objectContaining({ default_model_id: "model_new" })]);
        expect(state.completed).toBe(true);
      },
    );
  }

  test("rejects a bad key without storing it or changing other connections", async ({ page }) => {
    const state = await setupApi(page);
    await page.goto("/orgs/" + ORG + "/setup");
    await page.getByRole("button", { name: "Connect Anthropic", exact: true }).click();
    const dialog = page.getByRole("dialog");
    await dialog.getByLabel(/^API key/).fill("rejected");
    await expect(dialog.getByText("Key rejected", { exact: true })).toBeVisible();
    await expect(dialog.getByRole("button", { name: "Connect", exact: true })).toBeDisabled();
    expect(state.creates).toHaveLength(0);
    expect(state.defaultModel).toBe("model_main");
  });

  test("returns from OpenRouter sign-in to review its catalog in the same organization", async ({
    page,
  }) => {
    const state = await setupApi(page);
    await page.goto("/orgs/" + ORG + "/setup");
    await page.getByRole("button", { name: "Connect OpenRouter", exact: true }).click();
    const dialog = page.getByRole("dialog");
    await expect(dialog.getByRole("radio", { name: /Sign in with OpenRouter/ })).toBeChecked();
    await dialog.getByRole("button", { name: /Continue to OpenRouter/ }).click();
    await expect(page).toHaveURL(new RegExp("/orgs/" + ORG + "/setup"));
    await expect(
      page
        .getByRole("dialog")
        .getByRole("heading", { name: "Choose OpenRouter models", exact: true }),
    ).toBeVisible();
    expect(state.defaultModel).toBe("model_main");
    expect(state.updates).toHaveLength(0);
    await page
      .getByRole("dialog")
      .getByRole("button", { name: "Enable 1 model", exact: true })
      .click();
    await expect(page.getByRole("dialog")).toHaveCount(0);
    expect(state.models.find((model) => model.id === "model_new")?.enabled).toBe(true);
  });
});
