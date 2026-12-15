import { test, expect, type Page } from "@playwright/test";
// Layout fixtures use page interception; offline/worker behavior has separate real-worker checks.
test.use({ isMobile: true, hasTouch: true, serviceWorkers: "block" });
const origin = "http://studio.localhost:9140";
const root = {
  id: "session_main",
  title: "A very long conversation title that should fit on a small mobile screen",
  status: "idle",
};
const resources = [
  { kind: "chat", slug: "planner", name: "Campaign Planner", writable: false },
  { kind: "room", slug: "editorial", name: "Editorial Desk", writable: false },
  { kind: "memory", slug: "handbook", name: "Brand Handbook", writable: true },
];
const events = [
  {
    id: "evt_mobile",
    sequence: 1,
    type: "output.message.completed",
    data: {
      message: {
        id: "message_mobile",
        role: "assistant",
        content: [
          {
            type: "text",
            text:
              "## Launch plan\n\nHere is a useful first result.\n\n```text\n" +
              "long-code-".repeat(40) +
              "\n```",
          },
        ],
      },
    },
  },
];
async function mock(page: Page, mode: string, placement: string) {
  await page.route("**/api/**", async (route) => {
    const path = new URL(route.request().url()).pathname;
    if (path.endsWith("/sse"))
      return route.fulfill({
        contentType: "text/event-stream",
        body: events.map((event) => `data: ${JSON.stringify(event)}\n\n`).join(""),
      });
    let json: unknown = {};
    if (path.endsWith("/manifest"))
      json = { name: "Studio", description: "A shared workspace", resources };
    else if (path.endsWith("/chat/config"))
      json = {
        name: "Campaign Planner",
        interface_mode: mode,
        features: { files: true, threads: true },
        view_placement: placement,
      };
    else if (path.endsWith("/chat/recovery")) json = { scope: "mobile-alice" };
    else if (path.endsWith("/chat/plugins"))
      json = {
        allow_adding: false,
        allow_turning_off: true,
        plugins: [
          {
            id: "notes",
            name: "Research notes",
            description: "Read and organize notes for the launch campaign.",
            environment: "conversation",
            origin: "agent",
            enabled: true,
            fits: true,
          },
        ],
      };
    else if (path.endsWith("/chat/main")) json = root;
    else if (path.endsWith("/sessions")) json = { data: [root] };
    else if (/\/sessions\/[^/]+$/.test(path)) json = root;
    else if (path.endsWith("/work"))
      json = {
        data: [
          {
            id: "task_one",
            title: "Research notes",
            kind: "assignment",
            state: "succeeded",
            links: { child_session_id: "session_thread" },
          },
        ],
      };
    else if (path.endsWith("/chat/view"))
      json = {
        revision: 1,
        title: "Launch overview",
        layout: { format: "html", source: "<h2>Launch overview</h2><p>A clear promise.</p>" },
        data: {},
        allow_personalization: true,
      };
    else if (path.endsWith("/files"))
      json = { data: [{ name: "brief.md", path: "/workspace/brief.md", is_directory: false }] };
    else if (path.includes("/memory/"))
      json = new URL(route.request().url()).searchParams.has("file")
        ? { content: "# Brand guide\n\nKeep the writing clear." }
        : { files: [{ path: "/README.md", is_directory: false, size_bytes: 42 }] };
    else if (path.endsWith("/rooms/editorial"))
      json = { name: "Editorial Desk", topic: "Plan the launch", members: [] };
    else if (path.endsWith("/messages")) json = { data: [], has_more: false };
    await route.fulfill({ json });
  });
}
async function fits(page: Page) {
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  const input = page.getByRole("textbox", { name: "Message", exact: true });
  if (await input.count()) {
    await expect(input).toBeVisible();
    await expect
      .poll(async () => {
        const box = (await input.boundingBox())!;
        return box.x >= 0 && box.y + box.height <= (await page.evaluate(() => innerHeight));
      })
      .toBe(true);
    expect(
      await input.evaluate((node) => parseFloat(getComputedStyle(node).fontSize)),
    ).toBeGreaterThanOrEqual(16);
  }
}
for (const theme of ["current", "everruns", "chatgpt"]) {
  for (const mode of ["multi_chat", "single_with_threads"]) {
    for (const placement of ["none", "panel", "page"]) {
      test(`${theme} ${mode} ${placement}: clean mobile chat, drawers and panels`, async ({
        page,
        request,
      }, info) => {
        await request.get(`http://127.0.0.1:9141/appearance/${theme}/light`);
        await mock(page, mode, placement);
        await page.setViewportSize({ width: 390, height: 844 });
        await page.goto(origin + "/chats/planner?surface=chat");
        const composer = page.getByRole("textbox", { name: "Message", exact: true });
        await expect(composer).toBeEnabled();
        await expect(page.getByRole("heading", { name: "Launch plan", exact: true })).toBeVisible();
        for (const viewport of [
          { width: 320, height: 740 },
          { width: 740, height: 360 },
          { width: 390, height: 400 },
        ]) {
          await page.setViewportSize(viewport);
          await composer.fill("A short mobile draft");
          await fits(page);
          await expect(page.getByRole("button", { name: "Send ↑", exact: true })).toBeInViewport();
        }
        await page.setViewportSize({ width: 390, height: 844 });
        await page.getByRole("button", { name: "Application menu", exact: true }).click();
        const drawer = page.getByRole("dialog", { name: "Application navigation" });
        await expect(drawer).toBeVisible();
        await drawer.getByRole("button", { name: "Close navigation", exact: true }).click();
        await expect(drawer).toHaveCount(0);
        await page.getByRole("button", { name: "Workspace", exact: true }).click();
        await expect(
          page.getByRole("button", { name: "Close panel", exact: true }),
        ).toBeInViewport();
        expect((await page.locator(".context").boundingBox())!.width).toBe(390);
        await page.getByRole("button", { name: "Close panel", exact: true }).click();
        await fits(page);
        if (mode === "multi_chat" && placement === "none")
          await page.screenshot({ path: info.outputPath(`${theme}-mobile@2x.png`) });
        await request.get(`http://127.0.0.1:9141/appearance/${theme}/dark`);
        await page.reload();
        await expect(page.locator("html")).toHaveClass("dark");
        await expect(composer).toBeEnabled();
        await fits(page);
      });
    }
  }
  test(`${theme}: overview, room, memory and customization remain usable on narrow screens`, async ({
    page,
    request,
  }) => {
    await request.get(`http://127.0.0.1:9141/appearance/${theme}/light`);
    await mock(page, "multi_chat", "none");
    await page.setViewportSize({ width: 320, height: 740 });
    for (const path of ["/", "/rooms/editorial", "/memory/handbook"]) {
      await page.goto(origin + path);
      await expect(page.locator(".application-loading")).toHaveCount(0);
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(
        true,
      );
      if (path.includes("memory")) {
        await page.getByRole("button", { name: "README.md", exact: true }).click();
        await expect(page.getByText("Keep the writing clear.")).toBeVisible();
        await page.getByRole("button", { name: "Edit", exact: true }).click();
        await expect(
          page.getByRole("textbox", { name: "File content", exact: true }),
        ).toBeVisible();
        expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(
          true,
        );
      }
    }
    await page.goto(origin + "/chats/planner");
    await expect(page.getByRole("textbox", { name: "Message", exact: true })).toBeEnabled();
    await page.getByRole("button", { name: "Application menu", exact: true }).click();
    await page.getByRole("button", { name: "Customizations", exact: true }).click();
    await expect(page.getByRole("button", { name: "Back to the chat", exact: true })).toBeVisible();
    await expect(page.getByText("Read and organize notes for the launch campaign.")).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(
      true,
    );
  });
  for (const mode of ["multi_chat", "single_with_threads"]) {
    test(`${theme} ${mode}: standalone mobile navigation dismisses cleanly`, async ({
      page,
      request,
    }) => {
      await request.get(`http://127.0.0.1:9141/appearance/${theme}/light`);
      await request.get(`http://127.0.0.1:9141/mode/${mode}`);
      await request.get("http://127.0.0.1:9141/view/none");
      await mock(page, mode, "none");
      await page.setViewportSize({ width: 320, height: 740 });
      await page.goto("http://k3m9pq2r7x.localhost:9140");
      await expect(page.getByRole("textbox", { name: "Message", exact: true })).toBeEnabled();
      await fits(page);
      const toggle = page.getByRole("button", { name: "Toggle chats", exact: true });
      await toggle.click();
      await expect(page.getByRole("dialog", { name: "Chats", exact: true })).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(page.getByRole("dialog", { name: "Chats", exact: true })).toHaveCount(0);
      await toggle.click();
      await page
        .getByRole("dialog", { name: "Chats", exact: true })
        .getByRole("button", { name: "Close navigation", exact: true })
        .click();
      await fits(page);
    });
  }
  test(`${theme}: published landing keeps mobile chat navigation inside its Application resource`, async ({
    page,
    request,
  }) => {
    await request.get(`http://127.0.0.1:9141/appearance/${theme}/light`);
    await mock(page, "multi_chat", "page");
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(origin + "/chats/planner");
    const link = page.getByRole("link", { name: "Chat", exact: true });
    await expect(link).toHaveAttribute("href", "?surface=chat");
    await link.click();
    await expect(page).toHaveURL(/\/chats\/planner\?surface=chat/);
    await expect(page.getByRole("textbox", { name: "Message", exact: true })).toBeEnabled();
    await fits(page);
  });
}
