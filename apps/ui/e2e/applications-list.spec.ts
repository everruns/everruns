import { test, expect } from "@playwright/test";
import { mockKnowledgeApi } from "./fixtures/knowledge-app";

test.use({ deviceScaleFactor: 2 });

// Rendering fixture: no production organization or publication changes.
const studio = {
  id: "application_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  name: "Content Studio",
  slug: "content-studio",
  description:
    "Turn a product announcement into a launch campaign. Plan with Campaign Planner, draft with Writing Partner, and review together in Editorial Desk. Brand Handbook keeps the facts and voice consistent.",
  status: "published",
  public_url: "https://content-studio-a37f09c16e82.example.test",
  url_aliases: ["https://content-studio.example.test"],
  config: { membership: "org_users", invites: [], show_in_sidebar: true, automations: false },
  resources: ["chat", "chat", "room", "memory", "memory"].map((kind, index) => ({
    kind,
    slug: `resource-${index}`,
    name: `Resource ${index}`,
    resource_id: `resource_${index}`,
    writable: false,
  })),
  version: 1,
  created_at: "2026-11-29T12:00:00Z",
  updated_at: "2026-11-29T12:00:00Z",
};

test("Applications uses shared cards, filters and separate public/management links", async ({
  page,
  context,
  baseURL,
}, testInfo) => {
  test.setTimeout(120000);
  await context.addCookies([
    { name: "access_token", value: "e2e-only", domain: new URL(baseURL!).hostname, path: "/" },
  ]);
  await mockKnowledgeApi(page, { layout: "classic" });
  await page.route("**/api/v1/platform/applications?*", (route) =>
    route.fulfill({
      json: [
        studio,
        {
          ...studio,
          id: "application_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
          name: "Research Lab",
          slug: "research-lab",
          status: "draft",
          public_url: null,
        },
        {
          ...studio,
          id: "application_cccccccccccccccccccccccccccccccc",
          name: "Old studio",
          slug: "old-studio",
          status: "archived",
        },
      ],
    }),
  );
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.goto("/applications");
  await expect(page.getByRole("heading", { name: "Applications", exact: true })).toBeVisible();
  await expect(page.getByRole("link", { name: "Open application", exact: true })).toHaveAttribute(
    "href",
    studio.public_url,
  );
  await expect(page.getByRole("link", { name: "Edit", exact: true })).toHaveCount(3);
  await page.getByRole("tab", { name: "Published", exact: true }).click();
  await expect(page.getByRole("link", { name: "Research Lab", exact: true })).toHaveCount(0);
  await expect(page.getByText("2 Chats · 1 Room · 2 Memories", { exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "New application", exact: true })).toHaveClass(
    /bg-accent/,
  );
  await testInfo.attach("applications-light", {
    body: await page.screenshot({
      animations: "disabled",
      path: testInfo.outputPath("applications-light.png"),
    }),
    contentType: "image/png",
  });
  await page.evaluate(() => document.documentElement.classList.add("dark"));
  await testInfo.attach("applications-dark", {
    body: await page.screenshot({
      animations: "disabled",
      path: testInfo.outputPath("applications-dark.png"),
    }),
    contentType: "image/png",
  });
  await page.getByRole("searchbox", { name: "Search applications" }).fill("no-match");
  await expect(page.getByText("No applications match your filters.")).toBeVisible();
  await page.getByRole("button", { name: "Clear filters" }).click();
  await page.getByRole("tab", { name: "Archived", exact: true }).click();
  await expect(page.getByRole("link", { name: "Old studio", exact: true })).toBeVisible();
  await expect(page.getByRole("link", { name: "Open application", exact: true })).toHaveCount(0);
  await page.getByRole("tab", { name: "Published", exact: true }).click();
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(page.getByRole("link", { name: "Content Studio", exact: true })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await testInfo.attach("applications-mobile", {
    body: await page.screenshot({
      fullPage: true,
      animations: "disabled",
      path: testInfo.outputPath("applications-mobile.png"),
    }),
    contentType: "image/png",
  });

  await page.route(`**/api/v1/platform/applications/${studio.id}`, (route) =>
    route.fulfill({ json: { ...studio, resources: [] } }),
  );
  const mcpUrl = `https://api.example.test/mcp/applications/${studio.id}`;
  await page.route(`**/api/v1/applications/${studio.id}/config`, (route) =>
    route.fulfill({ json: { mcp_url: mcpUrl } }),
  );
  await page.route("**/api/v1/platform/rooms*", (route) =>
    route.fulfill({ json: { data: [], has_more: false, total: 0 } }),
  );
  await page.route("**/api/v1/platform/memories*", (route) =>
    route.fulfill({ json: { data: [], has_more: false, total: 0 } }),
  );
  await page.getByRole("link", { name: "Content Studio", exact: true }).click();
  // The editor compiles on first navigation in the development server.
  await expect(page.getByRole("heading", { name: "MCP App", exact: true })).toBeVisible({
    timeout: 30_000,
  });
  await expect(page.getByText(mcpUrl, { exact: true })).toBeVisible();
  await page.getByRole("tab", { name: "Settings", exact: true }).click();
  await expect(page.getByLabel("URL slug", { exact: false })).toHaveValue(studio.slug);
  await expect(page.getByLabel("URL slug", { exact: false })).toHaveAttribute("readonly", "");
  await expect(page.getByText("Default address", { exact: true })).toBeVisible();
  await expect(page.getByText("Previous addresses", { exact: true })).toBeVisible();
  await expect(page.getByText(studio.url_aliases[0], { exact: true })).toBeVisible();
  await page.getByText("Previous addresses", { exact: true }).scrollIntoViewIfNeeded();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await testInfo.attach("application-addresses-mobile", {
    body: await page.screenshot({
      fullPage: true,
      animations: "disabled",
      path: testInfo.outputPath("application-addresses-mobile.png"),
    }),
    contentType: "image/png",
  });
  await page.setViewportSize({ width: 1440, height: 1100 });
  await page.evaluate(() => document.documentElement.classList.remove("dark"));
  await testInfo.attach("application-addresses-light", {
    body: await page
      .locator("section")
      .filter({ has: page.getByLabel("URL slug") })
      .last()
      .screenshot({
        animations: "disabled",
        path: testInfo.outputPath("application-addresses-light.png"),
      }),
    contentType: "image/png",
  });
});
