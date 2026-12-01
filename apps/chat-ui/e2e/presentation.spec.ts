import { test, expect } from "@playwright/test";
const chat = "http://k3m9pq2r7x.localhost:9140";
const app = "http://studio.localhost:9140";
const config = {
  name: "Studio",
  interface_mode: "multi_chat",
  features: { threads: true, files: true },
  view_placement: "none",
};
test.beforeEach(async ({ page, request }) => {
  await request.get("http://127.0.0.1:9141/mode/multi_chat");
  await request.get("http://127.0.0.1:9141/view/none");
  await request.get("http://127.0.0.1:9141/appearance/current/system");
  await page.route("**/api/**", async (route) => {
    const path = new URL(route.request().url()).pathname;
    let data: unknown = {};
    if (path.endsWith("/chat/config")) data = config;
    else if (path.endsWith("/chat/recovery")) data = { scope: "presentation-test" };
    else if (path.endsWith("/sessions")) data = { data: [] };
    else if (path.endsWith("/manifest"))
      data = {
        name: "Studio",
        description: "A shared workspace for the team.",
        resources: [
          { kind: "chat", slug: "research", name: "Research", writable: false },
          { kind: "room", slug: "team", name: "Team", writable: false },
          { kind: "memory", slug: "notes", name: "Notes", writable: true },
        ],
      };
    else if (path.endsWith("/rooms/team")) data = { topic: "Launch planning", members: [] };
    else if (path.endsWith("/messages")) data = { data: [], has_more: false };
    else if (path.endsWith("/memory/notes")) data = { files: [] };
    await route.fulfill({ json: data });
  });
});

for (const origin of [chat, app]) {
  test(`publisher appearance overrides old visitor preferences on ${origin}`, async ({
    page,
    request,
    context,
  }, testInfo) => {
    await context.addCookies([
      { name: "work_chat_theme", value: "chatgpt", url: origin },
      { name: "work_chat_mode", value: "dark", url: origin },
    ]);
    await page.emulateMedia({ colorScheme: "dark" });
    await request.get("http://127.0.0.1:9141/appearance/everruns/light");
    const response = await page.goto(origin);
    expect(await response!.text()).toContain('data-theme="everruns"');
    const html = page.locator("html");
    await expect(html).toHaveAttribute("data-theme", "everruns");
    await expect(html).not.toHaveClass("dark");
    await expect(page.getByText("Appearance", { exact: true })).toHaveCount(0);
    await expect(page.locator(".publication-rail")).toHaveCount(0);
    if (origin === chat) {
      await expect(page.locator(".sidebar .brand")).toHaveCount(1);
      await expect(page.getByRole("button", { name: "Customizations", exact: true })).toHaveCount(
        1,
      );
      expect((await page.locator(".sidebar").boundingBox())!.x).toBe(0);
    }
    await page.screenshot({ path: testInfo.outputPath("publisher-appearance@2x.png") });
    await page.reload();
    await expect(html).toHaveAttribute("data-theme", "everruns");
    await expect(html).not.toHaveClass("dark");
    await request.get("http://127.0.0.1:9141/appearance/chatgpt/dark");
    await page.emulateMedia({ colorScheme: "light" });
    await page.reload();
    await expect(html).toHaveAttribute("data-theme", "chatgpt");
    await expect(html).toHaveClass("dark");
    await request.get("http://127.0.0.1:9141/appearance/current/system");
    await page.reload();
    await expect(html).toHaveAttribute("data-theme", "current");
    await expect(html).not.toHaveClass("dark");
    await page.emulateMedia({ colorScheme: "dark" });
    await expect(html).toHaveClass("dark");
  });
}

test.describe("browser localization", () => {
  test.use({ locale: "uk-UA" });
  test("localizes Applications, rooms, memory and embedded Work Chat", async ({
    page,
    request,
  }) => {
    await request.get("http://127.0.0.1:9141/appearance/everruns/dark");
    await page.goto(app);
    await expect(page.locator("html")).toHaveAttribute("lang", "uk-UA");
    await expect(
      page
        .getByRole("navigation", { name: "Навігація застосунку", exact: true })
        .getByRole("link", { name: "Огляд", exact: true }),
    ).toBeVisible();
    await page.getByRole("link", { name: "Team", exact: true }).click();
    await expect(page.getByLabel("Написати в кімнату")).toBeVisible();
    await expect(page.getByRole("button", { name: "Надіслати повідомлення" })).toBeVisible();
    await page
      .getByRole("navigation", { name: "Навігація застосунку", exact: true })
      .getByRole("link", { name: "Огляд", exact: true })
      .click();
    await page.getByRole("link", { name: "Notes", exact: true }).click();
    await expect(page.getByLabel("Новий файл")).toBeVisible();
    await page
      .getByRole("navigation", { name: "Навігація застосунку", exact: true })
      .getByRole("link", { name: "Огляд", exact: true })
      .click();
    await page.getByRole("link", { name: "Research", exact: true }).click();
    await expect(page.getByLabel("Повідомлення", { exact: true })).toBeVisible();
    await expect(page.locator("html")).toHaveAttribute("data-theme", "everruns");
    await expect(page.locator("html")).toHaveClass("dark");
    await expect(page.getByText("Вигляд", { exact: true })).toHaveCount(0);
  });
  test("localizes question controls and preserves authored choices and submitted answers", async ({
    page,
  }) => {
    const session = {
      id: "session_question",
      status: "idle",
      title: "Research",
      pending_questions: [
        {
          tool_call_id: "question_call",
          questions: [
            {
              id: "destination",
              question: "Where should the report go?",
              allow_other: true,
              options: [{ label: "Team room", description: "Share the findings with the team" }],
            },
          ],
        },
      ],
    };
    let submitted: unknown;
    await page.route("**/api/sessions**", async (route) => {
      const path = new URL(route.request().url()).pathname;
      if (path.endsWith("/sse")) {
        await route.fulfill({ contentType: "text/event-stream", body: "" });
        return;
      }
      if (path.endsWith("/question-answers")) submitted = route.request().postDataJSON();
      await route.fulfill({
        json: path.endsWith("/sessions")
          ? { data: [session] }
          : path.endsWith("/session_question")
            ? session
            : { data: [] },
      });
    });
    await page.goto(chat);
    await page.getByRole("radio", { name: /Team room/ }).check();
    await page.getByLabel("Відповідь: Where should the report go?").fill("Also email the reviewer");
    await page.getByRole("button", { name: "Продовжити", exact: true }).click();
    await expect
      .poll(() => submitted)
      .toEqual({
        tool_call_id: "question_call",
        status: "answered",
        answers: [
          { id: "destination", selected: ["Team room"], other_text: "Also email the reviewer" },
        ],
      });
  });
  test("localizes standalone chat on mobile with publisher appearance", async ({
    page,
    request,
  }, testInfo) => {
    await request.get("http://127.0.0.1:9141/appearance/chatgpt/dark");
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(chat);
    await expect(page.getByLabel("Повідомлення", { exact: true })).toBeVisible();
    await expect(page.locator("html")).toHaveAttribute("data-theme", "chatgpt");
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(
      true,
    );
    await page.screenshot({ path: testInfo.outputPath("work-chat-uk-dark-mobile.png") });
  });
});

test("language changes update interface copy without translating authored content", async ({
  page,
}) => {
  await page.goto(chat);
  await expect(page.getByLabel("Message", { exact: true })).toBeVisible();
  await page.evaluate(() => {
    Object.defineProperty(navigator, "languages", { configurable: true, value: ["ja", "de-AT"] });
    Object.defineProperty(navigator, "language", { configurable: true, value: "ja" });
    window.dispatchEvent(new Event("languagechange"));
  });
  await expect(page.locator("html")).toHaveAttribute("lang", "de-AT");
  await expect(page.getByLabel("Nachricht", { exact: true })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Studio" })).toBeVisible();
  await expect(
    page.getByText("A thoughtful partner for research, writing, and getting work done."),
  ).toBeVisible();
});

for (const [locale, message] of [
  ["fr-CA", "Message"],
  ["es-MX", "Mensaje"],
  ["zh-CN", "消息"],
  ["en-GB", "Message"],
]) {
  test.describe(locale, () => {
    test.use({ locale });
    test("renders the preferred browser language", async ({ page }) => {
      await page.goto(chat);
      await expect(page.locator("html")).toHaveAttribute("lang", locale);
      await expect(page.getByLabel(message, { exact: true })).toBeVisible();
      if (locale === "en-GB")
        await expect(page.getByRole("button", { name: "Customisations" })).toBeVisible();
    });
  });
}
