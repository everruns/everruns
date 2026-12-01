import { test, expect } from "@playwright/test";
const origin = "http://studio.localhost:9140";
const resources = [
  { kind: "chat", slug: "planner", name: "Campaign Planner", writable: false },
  { kind: "chat", slug: "writer", name: "Writing Partner", writable: false },
  { kind: "room", slug: "editorial", name: "Editorial Desk", writable: false },
  { kind: "memory", slug: "handbook", name: "Brand Handbook", writable: false },
];
const session = { id: "session_launch", title: "Fieldnote launch plan", status: "idle" };
const events = [
  {
    id: "evt_1",
    sequence: 1,
    type: "input.message",
    data: {
      message: {
        id: "message_1",
        role: "user",
        content: [
          { type: "text", text: "Turn our product announcement into a focused launch campaign." },
        ],
      },
    },
  },
  {
    id: "evt_2",
    sequence: 2,
    type: "output.message.completed",
    data: {
      message: {
        id: "message_2",
        role: "assistant",
        content: [
          {
            type: "text",
            text: "## A launch built around one clear promise\n\nLet’s introduce **Fieldnote** as a useful starting point for small product teams. The campaign should show how interview notes become a draft the team can review.\n\n### Start with these three pieces\n\n1. **Launch email** — lead with the problem, then show the workflow.\n2. **Product story** — demonstrate a real transcript and its supporting excerpts.\n3. **Social posts** — share one specific example at a time.\n\nI’ll use the Brand Handbook to keep the facts and voice consistent.",
          },
        ],
      },
    },
  },
];

for (const theme of ["everruns", "chatgpt"]) {
  for (const single of [false, true]) {
    test(`${theme}: ${single ? "one Chat" : "multiple Chats"} shares one navigation sidebar`, async ({
      page,
      request,
    }, info) => {
      await request.get(`http://127.0.0.1:9141/appearance/${theme}/light`);
      let memoryContent =
        "# Brand Handbook\n\nWrite clearly. Be specific.\n\n## Our audience\nSmall product teams working with customer interviews.";
      const writes: unknown[] = [];
      await page.route("**/api/**", async (route) => {
        const url = new URL(route.request().url()),
          path = url.pathname;
        if (path.endsWith("/sse")) {
          return route.fulfill({
            contentType: "text/event-stream",
            body: events.map((e) => `data: ${JSON.stringify(e)}\n\n`).join(""),
          });
        }
        let data: unknown = {};
        if (path.endsWith("/manifest"))
          data = {
            name: "Content Studio",
            description: "Plan, write, and review a launch campaign together.",
            resources: single
              ? resources
                  .filter((r) => r.slug !== "writer")
                  .map((r) => ({ ...r, writable: r.kind === "memory" }))
              : resources,
          };
        else if (path.endsWith("/chat/config"))
          data = {
            name: "Campaign Planner",
            interface_mode: "multi_chat",
            features: { threads: false, files: false },
            view_placement: "none",
            appearance: { theme: "current", color_mode: "dark" },
          };
        else if (path.endsWith("/chat/plugins"))
          data = { plugins: [], allow_adding: false, allow_turning_off: false };
        else if (path.endsWith("/rooms/editorial"))
          data = {
            name: "Editorial Desk",
            topic: "Review the launch",
            members: [
              { id: "reviewer", display_name: "Reviewer", handle: "reviewer", kind: "agent" },
            ],
          };
        else if (path.endsWith("/rooms/editorial/messages"))
          data = {
            data: [
              {
                id: "room_message",
                text: "**Review this draft**",
                created_at: "2026-11-30T12:00:00Z",
                author: { display_name: "Reviewer", kind: "agent" },
                reply_count: 1,
                deleted: false,
              },
            ],
            has_more: false,
          };
        else if (path.endsWith("/rooms/editorial/replies/room_message"))
          data = {
            data: [
              {
                id: "reply",
                text: "The facts are checked.",
                created_at: "2026-11-30T12:01:00Z",
                author: { display_name: "Writer", kind: "user" },
                reply_count: 0,
                deleted: false,
              },
            ],
            has_more: false,
          };
        else if (path.endsWith("/chat/recovery")) data = { scope: "layout-test" };
        else if (path.endsWith("/sessions"))
          data = {
            data: [
              session,
              { ...session, id: "session_previous", title: "Audience and positioning" },
            ],
          };
        else if (/\/sessions\/[^/]+$/.test(path)) data = session;
        else if (path.includes("/memory/")) {
          if (route.request().method() === "PUT") {
            const body = route.request().postDataJSON();
            writes.push(body);
            memoryContent = body.content;
          }
          data = url.searchParams.has("file")
            ? { content: memoryContent }
            : { files: [{ path: "/README.md", is_directory: false, size_bytes: 100 }] };
        } else if (path.endsWith("/events")) data = { data: events };
        else if (path.endsWith("/work")) data = { data: [] };
        await route.fulfill({ json: data });
      });
      const response = await page.goto(origin + "/chats/planner");
      if (process.env.CHAT_TEST_PRODUCTION === "1") {
        const policy = response!.headers()["content-security-policy"];
        expect(policy).toContain("'wasm-unsafe-eval'");
        expect(policy).not.toContain("'unsafe-eval'");
      }
      const nav = page.getByRole("navigation", { name: "Application navigation", exact: true });
      await expect(nav.getByRole("button", { name: session.title, exact: true })).toBeVisible();
      await expect(nav.getByRole("combobox")).toHaveCount(0);
      await expect(page.locator(".app > .sidebar")).toHaveCount(0);
      await expect(page.locator(".publication-rail")).toHaveCount(0);
      const sidebar = page.locator(".application-sidebar");
      expect((await sidebar.boundingBox())!.x).toBe(0);
      await expect(sidebar.locator(".application-wordmark")).toHaveCount(1);
      await expect(page.getByRole("link", { name: "Overview", exact: true })).toHaveCount(1);
      const customizations = sidebar.getByRole("button", { name: "Customizations", exact: true });
      await expect(customizations).toHaveCount(1);
      await expect(nav.getByRole("button", { name: "Customizations", exact: true })).toHaveCount(0);
      await expect(sidebar.locator(".application-sidebar-footer")).toContainText("Customizations");
      const memoryLink = await nav
        .getByRole("link", { name: "Brand Handbook", exact: true })
        .boundingBox();
      const customizationBox = await customizations.boundingBox();
      const signOut = await sidebar
        .getByRole("button", { name: "Sign out", exact: true })
        .boundingBox();
      expect(customizationBox!.y).toBeGreaterThan(memoryLink!.y + memoryLink!.height);
      expect(signOut!.y).toBeGreaterThan(customizationBox!.y + customizationBox!.height);

      await expect(nav.getByRole("link", { name: "Campaign Planner", exact: true })).toHaveCount(
        single ? 0 : 1,
      );
      await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
      await expect(page.locator("html")).not.toHaveClass("dark");
      await expect(
        page.getByRole("heading", { name: "A launch built around one clear promise" }),
      ).toBeVisible();
      const side = await nav.boundingBox(),
        main = await page.locator(".app > main").boundingBox();
      expect(side!.x + side!.width).toBeLessThanOrEqual(main!.x);
      await page.screenshot({
        path: info.outputPath(`${theme}-${single ? "single" : "multi"}-chat@2x.png`),
      });
      await request.get(`http://127.0.0.1:9141/appearance/${theme}/dark`);
      await page.reload();
      await expect(page.locator("html")).toHaveClass("dark");
      await expect(nav.getByRole("button", { name: session.title, exact: true })).toBeVisible();
      await page.screenshot({ path: info.outputPath(`${theme}-dark@2x.png`) });
      await nav.getByRole("button", { name: "Audience and positioning", exact: true }).click();
      await expect(page).toHaveURL(/session=session_previous/);
      await page.setViewportSize({ width: 390, height: 844 });
      await page.getByRole("button", { name: "Application menu", exact: true }).click();
      await customizations.click();
      await expect(nav).not.toBeVisible();
      await expect(page.locator(".application-content")).not.toHaveAttribute("inert", "");
      await page.setViewportSize({ width: 1440, height: 1000 });
      await nav.getByRole("link", { name: "Brand Handbook", exact: true }).click();
      await page.getByRole("button", { name: "README.md", exact: true }).click();
      await expect(customizations).toHaveCount(0);
      await expect(
        page.locator(".er-file-preview").getByRole("heading", { name: "Brand Handbook" }),
      ).toBeVisible();
      const title = await page.locator(".application-memory > header h1").boundingBox();
      const description = await page.locator(".application-memory > header p").boundingBox();
      expect(description!.y).toBeGreaterThanOrEqual(title!.y + title!.height);
      await expect(page.getByRole("button", { name: "Edit", exact: true })).toHaveCount(
        single ? 1 : 0,
      );
      if (single) {
        await page.getByRole("button", { name: "Edit", exact: true }).click();
        await page.getByRole("textbox", { name: "File content" }).fill("Discard this draft");
        await page.getByRole("button", { name: "Cancel", exact: true }).click();
        await expect(page.locator(".er-file-preview")).toContainText("Write clearly.");
        expect(writes).toHaveLength(0);
        await page.getByRole("button", { name: "Edit", exact: true }).click();
        await page
          .getByRole("textbox", { name: "File content" })
          .fill("# Updated handbook\n\nA saved change.");
        await page.getByRole("button", { name: "Save changes", exact: true }).click();
        await expect(page.locator(".er-file-preview")).toContainText("A saved change.");
        expect(writes).toEqual([
          { path: "/README.md", content: "# Updated handbook\n\nA saved change.", create: false },
        ]);
        await page.getByRole("button", { name: "README.md", exact: true }).click();
        await expect(page.locator(".er-file-preview")).toContainText("A saved change.");
      }
      await page.screenshot({ path: info.outputPath(`${theme}-memory@2x.png`) });
      await page.getByRole("button", { name: "Source", exact: true }).click();
      await expect(page.getByRole("textbox", { name: "File content" })).toHaveAttribute(
        "readonly",
        "",
      );
      await nav.getByRole("link", { name: "Editorial Desk", exact: true }).click();
      await expect(
        page.locator(".er-room-message strong", { hasText: "Review this draft" }),
      ).toBeVisible();
      await page.getByRole("button", { name: "Replies: 1", exact: true }).click();
      await expect(page.getByText("The facts are checked.", { exact: true })).toBeVisible();
      await expect(page.locator(".application-composer .er-composer-input")).toBeVisible();
      await page.setViewportSize({ width: 390, height: 844 });
      await expect(nav).not.toBeVisible();
      await page.getByRole("button", { name: "Application menu", exact: true }).click();
      await expect(nav).toBeVisible();
      await page.setViewportSize({ width: 1440, height: 1000 });
      await expect(page.locator(".application-content")).not.toHaveAttribute("inert", "");
      await page.setViewportSize({ width: 390, height: 844 });
      await expect(nav).not.toBeVisible();
      await page.getByRole("button", { name: "Application menu", exact: true }).click();
      await page.keyboard.press("Escape");
      await expect(nav).not.toBeVisible();
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(
        true,
      );
      await page.screenshot({ path: info.outputPath(`${theme}-mobile@2x.png`) });
    });
  }
}
