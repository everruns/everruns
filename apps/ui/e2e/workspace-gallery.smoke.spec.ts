import { expect, test, type Page } from "@playwright/test";
import { mockKnowledgeApi } from "./fixtures/knowledge-app";

// Reference pages compile on first navigation, including in the regular CI suite.
test.setTimeout(180_000);

const pageErrors = new WeakMap<Page, string[]>();
test.afterEach(async ({ page }) => {
  expect(pageErrors.get(page) ?? [], "Uncaught browser errors").toEqual([]);
});

// Development-only references use the same console adapters and library as runtime pages.
test.beforeEach(async ({ page, context, baseURL }) => {
  const errors: string[] = [];
  pageErrors.set(page, errors);
  page.on("pageerror", (error) => errors.push(error.message));
  await context.addCookies([
    { name: "access_token", value: "e2e-only", domain: new URL(baseURL!).hostname, path: "/" },
  ]);
  await mockKnowledgeApi(page, { layout: "classic" });
});

test("original Chat gallery — transcript, image and file attachments, composer", async ({
  page,
}) => {
  await page.goto("/dev/chat-components");
  await expect(page.getByRole("heading", { name: "Chat UI", exact: true })).toBeVisible();
  await page
    .getByText("Transcript-focused runtime scene", { exact: true })
    .scrollIntoViewIfNeeded();
  await page.waitForTimeout(1200);
  const image = page.locator('img[alt="layout.png"]');
  await image.scrollIntoViewIfNeeded();
  await expect(image).toBeVisible();
  await expect(image).toHaveAttribute("src", /data:image\/svg\+xml/);
  await expect(page.locator('img[alt="sandbox-daytona.jpg"]')).toBeVisible();
  await page.waitForTimeout(1200);
  await page.evaluate(() => document.documentElement.classList.add("dark"));
  await page.getByText("Empty state and composer", { exact: true }).scrollIntoViewIfNeeded();
  await expect(page.locator(".er-chat-composer").last()).toBeVisible();
  await page.waitForTimeout(1200);
});

test("original work logs — folded, expanded, failures and full transcript", async ({ page }) => {
  await page.goto("/dev/work-log");
  await expect(page.getByRole("heading", { name: "Turn work log", exact: true })).toBeVisible();
  const log = page.locator('.er-work-log > button[aria-expanded="false"]').first();
  await log.scrollIntoViewIfNeeded();
  await page.waitForTimeout(1200);
  await log.click();
  await expect(page.locator('.er-work-log > button[aria-expanded="true"]').first()).toBeVisible();
  await page.waitForTimeout(1200);
  await page
    .getByText("Playground / Sessions: completed full log", { exact: true })
    .scrollIntoViewIfNeeded();
  await page.waitForTimeout(1200);
  await page.evaluate(() => document.documentElement.classList.add("dark"));
  await page.waitForTimeout(1200);
});

test("original Markdown and file preview galleries — streaming, GFM and source previews", async ({
  page,
}) => {
  await page.goto("/dev/markdown");
  await expect(
    page.getByRole("heading", { name: "Markdown Message Component", exact: true }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Start Streaming Demo", exact: true }).click();
  await page.waitForTimeout(1500);
  await page.getByText("Basic Formatting", { exact: true }).scrollIntoViewIfNeeded();
  await page.waitForTimeout(1200);
  await page.getByText("GitHub-Style Alerts", { exact: true }).scrollIntoViewIfNeeded();
  await page.waitForTimeout(1200);
  await page.goto("/dev/file-previews");
  await page.getByText("Markdown Preview", { exact: true }).scrollIntoViewIfNeeded();
  await expect(
    page.getByRole("heading", { name: "Project Documentation", exact: true }),
  ).toBeVisible();
  await page.waitForTimeout(1200);
  await page.evaluate(() => document.documentElement.classList.add("dark"));
  await page.waitForTimeout(1200);
});
