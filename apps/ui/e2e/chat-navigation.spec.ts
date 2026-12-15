import { expect, test, type BrowserContext, type Page } from "@playwright/test";
import { PLAYBOOKS_ID, mockKnowledgeApi } from "./fixtures/knowledge-app";

// Chat navigation rules (knowledge/ui/chat-mode.md, "Navigation rules"): a
// thread opens inside its chat, never in the page; ‹ goes up one level; full
// screen carries the thread in /chats/{chat}/threads/{thread}. Fictional
// API fixtures only.
const MAIN = "session_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const THREAD = "session_cccccccccccccccccccccccccccccccc";

async function open(context: BrowserContext, page: Page, baseURL: string) {
  await context.addCookies([
    { name: "access_token", value: "e2e-only", domain: new URL(baseURL).hostname, path: "/" },
  ]);
  await mockKnowledgeApi(page, { layout: "classic", classicChat: "docked" });
  // Registered after the fixture, so these answer first.
  await page.route("**/api/v1/**", async (route) => {
    const pathname = new URL(route.request().url()).pathname;
    if (pathname === `/api/v1/platform/sessions/${MAIN}/tasks`) {
      await route.fulfill({
        json: [
          {
            id: "task_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            session_id: MAIN,
            kind: "assignment",
            state: "running",
            display_name: "Compare escalation playbooks",
            summary: "Reading the VIP escalation playbook",
            links: { child_session_id: THREAD },
            created_at: "2026-11-29T10:00:00Z",
            updated_at: "2026-11-29T10:05:00Z",
          },
        ],
      });
    } else if (pathname === `/api/v1/platform/sessions/${THREAD}`) {
      await route.fulfill({
        json: {
          id: THREAD,
          organization_id: "org_00000000000000000000000000000001",
          agent_id: "agent_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
          harness_id: "harness_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
          status: "idle",
          source: "chat",
          tags: ["chat"],
          title: "Compare escalation playbooks",
          parent_session_id: MAIN,
          created_at: "2026-11-29T10:00:00Z",
          updated_at: "2026-11-29T10:05:00Z",
        },
      });
    } else await route.fallback();
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(`/knowledge/${PLAYBOOKS_ID}?file=%2Fvip-escalation.md`);
  await expect(page.getByText("Budgets cap what a Session may spend.")).toBeVisible();
}

test("a thread opens inside docked Chat, keeps the page, and carries to full screen", async ({
  context,
  page,
  baseURL,
}, testInfo) => {
  test.setTimeout(90_000);
  await open(context, page, baseURL!);
  const shell = page.locator(".chat-mode-shell");
  const chat = page.getByRole("region", { name: "Platform Chat", exact: true });
  const pageUrl = page.url();
  await page.keyboard.press("Control+j");
  await expect(shell).toHaveAttribute("data-layout", "classic-docked");
  // One header: the picker at the start, Threads · N, then placement buttons.
  await expect(chat.getByRole("button", { name: "Switch chat" })).toBeVisible();

  await chat.getByRole("button", { name: /^Threads/ }).click();
  await chat.getByRole("button", { name: /Compare escalation playbooks/ }).click();
  await expect(chat.getByRole("button", { name: "Back to threads" })).toBeVisible();
  // The thread replaced the chat in its own column; the page and address stay.
  await expect(page.getByText("Budgets cap what a Session may spend.")).toBeVisible();
  expect(page.url()).toBe(pageUrl);
  await expect(chat.getByRole("button", { name: "Switch chat" })).toBeHidden();
  await testInfo.attach("thread in docked chat", {
    body: await page.screenshot({ path: testInfo.outputPath("thread-docked.png") }),
    contentType: "image/png",
  });

  await chat.getByRole("button", { name: "Full screen", exact: true }).click();
  await page.waitForURL(`**/chats/${MAIN}/threads/${THREAD}`);
  await expect(shell).toHaveAttribute("data-layout", "classic-chat");
  // Wide full screen: the thread sits beside its chat.
  await expect(chat.getByRole("button", { name: "Switch chat" })).toBeVisible();
  await expect(chat.getByRole("button", { name: "Back to threads" })).toBeVisible();

  await page.keyboard.press("Control+Shift+j");
  await page.waitForURL(pageUrl);
  await expect(shell).toHaveAttribute("data-layout", "classic-docked");
  await expect(chat.getByRole("button", { name: "Back to threads" })).toBeVisible();

  // ‹ goes up one level at a time: Threads, then the chat.
  await chat.getByRole("button", { name: "Back to threads" }).click();
  await chat.getByRole("button", { name: "Main chat" }).click();
  await expect(chat.getByRole("button", { name: "Switch chat" })).toBeVisible();
  expect(page.url()).toBe(pageUrl);
});

test("the Classic sidebar opens Main chat full screen, not in docked Chat", async ({
  context,
  page,
  baseURL,
}, testInfo) => {
  test.setTimeout(90_000);
  await open(context, page, baseURL!);
  const shell = page.locator(".chat-mode-shell");
  await expect(shell).toHaveAttribute("data-layout", "classic");

  await page.getByRole("link", { name: /^Main chat/ }).click();
  await page.waitForURL(/\/chats$/);
  await expect(shell).toHaveAttribute("data-layout", "classic-chat");
  await expect(page.getByText("Budgets cap what a Session may spend.")).toBeHidden();
  await testInfo.attach("sidebar main chat full screen", {
    body: await page.screenshot({ path: testInfo.outputPath("sidebar-main-chat.png") }),
    contentType: "image/png",
  });
});
