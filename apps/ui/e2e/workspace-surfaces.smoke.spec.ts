import { test, expect, type Page, type BrowserContext } from "@playwright/test";
import { mockKnowledgeApi } from "./fixtures/knowledge-app";
import { memoryStore } from "../src/test-utils/memory-fixtures";
import { makeInputEvent, makeOutputEvent } from "../src/app/dev/_fixtures/chat-runtime-fixtures";

// Keep the cold-route budget when these checks run outside the recording config.
test.setTimeout(90_000);

const sessionId = "session_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const roomId = "room_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const member = {
  id: "rmem_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  room_id: roomId,
  kind: "guest",
  display_name: "Alex Editor",
  handle: "alex",
  role: "member",
  joined_at: "2026-11-30T12:00:00Z",
  left: false,
  memory_recall: false,
};
const room = {
  id: roomId,
  name: "Content Studio — editorial room",
  topic: "Review the launch draft",
  metadata: { source: "playground" },
  loop_limits: { max_hops: 10 },
  auto_facts: false,
  archived: false,
  created_at: "2026-11-30T12:00:00Z",
  updated_at: "2026-11-30T12:00:00Z",
};
const message = {
  id: "rmsg_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  room_id: roomId,
  text: "## Launch review\n\nPlease check the **facts and voice** before publishing.",
  author: {
    member_id: member.id,
    display_name: member.display_name,
    handle: member.handle,
    kind: member.kind,
  },
  created_at: "2026-11-30T12:01:00Z",
  reply_count: 1,
  mentions: [],
  reactions: [],
  deleted: false,
  pinned: false,
  hops: 0,
};
const store = memoryStore({
  name: "brand-handbook",
  store: "brand-handbook",
  description: "Shared editorial facts and voice",
  entry_count: 0,
  file_count: 1,
  blocked_count: 0,
  proposal_count: 0,
});

async function setup(page: Page, context: BrowserContext, baseURL: string) {
  await context.addCookies([
    { name: "access_token", value: "e2e-only", domain: new URL(baseURL).hostname, path: "/" },
  ]);
  await mockKnowledgeApi(page, { layout: "classic" });
  let content =
    "# Brand Handbook\n\nWrite clearly. Be specific.\n\n## Audience\nSmall product teams.";
  const posts = [message];
  const replies = [
    {
      ...message,
      id: "rmsg_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
      text: "The facts are checked.",
      thread_id: message.id,
      reply_count: 0,
    },
  ];
  const events = [
    makeInputEvent({
      id: "evt_input",
      sessionId,
      sequence: 1,
      ts: "2026-11-30T12:00:00Z",
      text: "Draft a launch plan from the brand handbook.",
    }),
    makeOutputEvent({
      id: "evt_reply",
      sessionId,
      sequence: 2,
      ts: "2026-11-30T12:00:03Z",
      text: "## A focused launch\n\nLead with **one clear promise**.\n\n1. Introduce the problem.\n2. Show the workflow.\n3. Invite feedback.\n\n```ts\nconst campaign = { audience: 'small teams' };\n```",
    }),
  ];
  await page.route("**/api/v1/**", async (route) => {
    const path = new URL(route.request().url()).pathname;
    let json: unknown;
    if (path.endsWith(`/sessions/${sessionId}/events`)) json = { data: events, has_more: false };
    else if (path.endsWith("/commands"))
      json = { commands: [{ name: "review", description: "Review the launch", source: "skill" }] };
    else if (path.endsWith(`/rooms/${roomId}`)) json = room;
    else if (path.includes(`/rooms/${roomId}/members`)) json = { data: [member] };
    else if (path.includes(`/rooms/${roomId}/events`)) json = { data: [] };
    else if (path.includes(`/rooms/${roomId}/messages`) && route.request().method() === "POST") {
      const body = route.request().postDataJSON();
      const posted = {
        ...message,
        id: `rmsg_${String(posts.length + replies.length).padStart(32, "0")}`,
        text: body.text,
        reply_count: 0,
        thread_id: body.reply_to,
      };
      if (body.reply_to) replies.push(posted);
      else posts.push(posted);
      json = { message: posted, wakes: [] };
    } else if (path.includes(`/rooms/${roomId}/messages/`)) json = { data: replies };
    else if (path.endsWith(`/rooms/${roomId}/messages`)) json = { data: posts };
    else if (path.endsWith("/memory/stores")) json = { data: [store] };
    else if (path.includes(`/memories/${store.id}/entries`))
      json = { store: store.store, entries: [], invalid: [] };
    else if (path.includes(`/memories/${store.id}/history`)) json = { data: [] };
    else if (path.endsWith(`/memories/${store.id}/fs`))
      json = { data: [{ path: "/README.md", is_directory: false, size_bytes: content.length }] };
    else if (path.endsWith(`/memories/${store.id}/fs/README.md`)) {
      if (route.request().method() === "PUT") content = route.request().postDataJSON().content;
      json = { path: "/README.md", content, encoding: "text" };
    } else return route.fallback();
    await route.fulfill({ json });
  });
}
async function pause(page: Page) {
  await page.waitForTimeout(1200);
}

test("console full-page Chat — messages, Markdown, copy and composer", async ({
  page,
  context,
  baseURL,
}) => {
  await setup(page, context, baseURL!);
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.goto(`/chats/${sessionId}`);
  await expect(page.getByRole("heading", { name: "A focused launch" })).toBeVisible();
  await pause(page);
  await page.getByRole("button", { name: "Copy message", exact: true }).click();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toContain("one clear promise");
  const input = page.locator(".er-chat-composer textarea");
  await input.fill("/rev");
  await expect(page.getByRole("option", { name: /review/ })).toBeVisible();
  await pause(page);
  await page.getByRole("option", { name: /review/ }).click();
  await expect(input).toHaveValue("/review ");
  await input.fill("Draft the launch email.\nKeep it short and specific.");
  await page.evaluate(() => document.documentElement.classList.add("dark"));
  await pause(page);
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(input).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await pause(page);
});

test("console Rooms — inspection, thread, Playground composer and reply", async ({
  page,
  context,
  baseURL,
}) => {
  await setup(page, context, baseURL!);
  await page.goto(`/rooms/${roomId}`);
  await page.getByRole("tab", { name: "Messages", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Launch review" })).toBeVisible();
  await expect(page.getByText("The facts are checked.", { exact: true })).toBeVisible();
  await pause(page);
  await page.getByRole("button", { name: /Hide thread/ }).click();
  await page.getByRole("button", { name: /Show thread/ }).click();
  await page.goto(`/playground/rooms/${roomId}`);
  await expect(page.locator(".er-room-composer")).toBeVisible();
  await page.getByRole("button", { name: "Reply in thread", exact: true }).first().click();
  const input = page.locator(".er-room-composer textarea");
  await input.fill("The outline is approved for review.");
  await pause(page);
  await input.press("Control+Enter");
  await expect(input).toHaveValue("");
  await expect(
    page.getByText("The outline is approved for review.", { exact: true }),
  ).toBeVisible();
  await page.evaluate(() => document.documentElement.classList.add("dark"));
  await pause(page);
});

test("console Memory — Markdown preview, source, cancel, save and reload", async ({
  page,
  context,
  baseURL,
}) => {
  await setup(page, context, baseURL!);
  await page.goto(`/memory/${store.id}`);
  await page.getByRole("tab", { name: "Files", exact: true }).click();
  await page.getByRole("button", { name: "README.md", exact: true }).click();
  const workspace = page.locator(".er-file-workspace");
  await expect(workspace.getByRole("heading", { name: "Brand Handbook" })).toBeVisible();
  await pause(page);
  await workspace.getByRole("button", { name: "Source", exact: true }).click();
  await expect(workspace.getByRole("textbox", { name: "File content" })).toHaveAttribute(
    "readonly",
    "",
  );
  await pause(page);
  await workspace.getByRole("button", { name: "Edit", exact: true }).click();
  await workspace.getByRole("textbox", { name: "File content" }).fill("Discard this draft");
  await workspace.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(workspace).toContainText("Write clearly.");
  await workspace.getByRole("button", { name: "Edit", exact: true }).click();
  await workspace
    .getByRole("textbox", { name: "File content" })
    .fill("# Brand Handbook\n\nWrite clearly. Be specific.\n\nApproved in the smoke test.");
  await pause(page);
  await workspace.getByRole("button", { name: "Save changes", exact: true }).click();
  await expect(workspace).toContainText("Approved in the smoke test.");
  await page.reload();
  await page.getByRole("tab", { name: "Files", exact: true }).click();
  await page.getByRole("button", { name: "README.md", exact: true }).click();
  await expect(workspace).toContainText("Approved in the smoke test.");
  await page.evaluate(() => document.documentElement.classList.add("dark"));
  await pause(page);
});

test("console Playground Chat — shared transcript and composer", async ({
  page,
  context,
  baseURL,
}) => {
  await setup(page, context, baseURL!);
  await page.route(`**/api/v1/platform/sessions/${sessionId}`, (route) =>
    route.fulfill({
      json: {
        id: sessionId,
        organization_id: "org_00000000000000000000000000000001",
        agent_id: "agent_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        harness_id: "harness_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        status: "idle",
        source: "playground",
        playground_user_id: "vuser_smoke",
        tags: [],
        title: "Launch planning",
        created_at: "2026-11-30T12:00:00Z",
        updated_at: "2026-11-30T12:00:00Z",
      },
    }),
  );
  await page.route("**/api/v1/platform/virtual-users/*", (route) =>
    route.fulfill({
      json: {
        id: "vuser_smoke",
        status: "active",
        display_name: "Alex Editor",
        name: "Alex Editor",
        kind: "human",
        usage: "end_user",
      },
    }),
  );
  await page.goto(`/playground/${sessionId}`);
  await expect(page.getByRole("heading", { name: "A focused launch" })).toBeVisible();
  const input = page.locator(".er-chat-composer textarea");
  await expect(input).toBeVisible();
  await input.fill("Review the campaign against the Brand Handbook.");
  await pause(page);
  await page.evaluate(() => document.documentElement.classList.add("dark"));
  await pause(page);
});
