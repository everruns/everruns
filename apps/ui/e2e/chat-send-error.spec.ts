import { expect, test } from "@playwright/test";
import { mockKnowledgeApi } from "./fixtures/knowledge-app";

test.use({ deviceScaleFactor: 2 });

test("a rejected chat send explains the failure and preserves Retry", async ({
  page,
  context,
  baseURL,
}, info) => {
  test.setTimeout(60_000);
  await context.addCookies([
    { name: "access_token", value: "e2e-only", domain: new URL(baseURL!).hostname, path: "/" },
    { name: "everruns_theme", value: "dark", domain: new URL(baseURL!).hostname, path: "/" },
  ]);
  await mockKnowledgeApi(page, { layout: "classic" });
  let sends = 0;
  await page.route("**/api/v1/platform/commands/create_message", async (route) => {
    sends += 1;
    await route.fulfill({
      status: 409,
      headers: { "x-request-id": "req_fixture" },
      json: {
        title: "Conflict",
        status: 409,
        detail: "The attachment is not ready in this session",
        code: "attachment_not_ready",
      },
    });
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/chats");
  const chat = page.getByRole("region", { name: "Platform Chat", exact: true });
  const composer = chat.getByRole("combobox");
  await composer.fill("Can you review this attachment?");
  await composer.press("Enter");
  await expect(chat.getByText("The attachment is not ready in this session")).toBeVisible();
  await expect(chat.getByText(/req_fixture/)).toBeVisible();
  await expect(chat.getByRole("button", { name: "Retry" })).toBeVisible();
  expect(sends).toBe(1);
  expect(await chat.evaluate((node) => node.scrollWidth <= node.clientWidth + 1)).toBe(true);
  // The fixture runs on Next's dev server; its diagnostic portal is not app UI.
  await page.addStyleTag({ content: "nextjs-portal { display: none !important; }" });
  await info.attach("rejected chat send at 2x", {
    body: await chat.screenshot({ path: info.outputPath("chat-send-rejected@2x.png") }),
    contentType: "image/png",
  });
});
