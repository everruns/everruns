import { test, expect, type Page } from "@playwright/test";
const origin = "http://studio.localhost:9140";
const session = { id: "session_saved", title: "Campaign launch plan", status: "idle" };
const events = [
  {
    id: "evt_1",
    sequence: 1,
    type: "input.message",
    data: {
      message: {
        id: "message_1",
        role: "user",
        content: [{ type: "text", text: "What should our launch focus on?" }],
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
            text: 'Focus on a clear promise and a useful first result.\n\n```javascript\nconsole.log("cached code");\n```\n\n```mermaid\nflowchart LR; A-->B\n```',
          },
        ],
      },
    },
  },
];
test.beforeEach(async ({ page, browserName }) => {
  if (browserName !== "webkit") return;
  // WebKit doesn't route controlled-page requests through Playwright's API
  // fixture. Warm the authenticated text projection before activating the real
  // worker, then use that worker for the offline/cold-launch part of the test.
  await page.addInitScript(() => {
    const register = navigator.serviceWorker.register.bind(navigator.serviceWorker);
    const enabled = new Promise<void>((resolve) =>
      window.addEventListener("fixture-start-worker", () => resolve(), { once: true }),
    );
    navigator.serviceWorker.register = async (script, options) => {
      await enabled;
      return register(script, options);
    };
  });
});
async function fixtures(page: Page, onSend: (body: unknown) => void, scope = "alice-offline") {
  await page.context().route("**/api/**", async (route) => {
    const path = new URL(route.request().url()).pathname;
    if (!(await page.evaluate(() => navigator.onLine).catch(() => true)))
      return route.abort("internetdisconnected");
    if (path.endsWith("/sse"))
      return route.fulfill({
        contentType: "text/event-stream",
        body: events.map((event) => `data: ${JSON.stringify(event)}\n\n`).join(""),
      });
    let json: unknown = {};
    if (path.endsWith("/manifest"))
      json = {
        name: "Studio",
        description: "Our workspace",
        resources: [{ kind: "chat", slug: "planner", name: "Campaign Planner", writable: false }],
      };
    else if (path.endsWith("/chat/recovery")) json = { scope };
    else if (path.endsWith("/chat/config"))
      json = {
        name: "Campaign Planner",
        interface_mode: "multi_chat",
        features: { files: true, threads: true },
        view_placement: "none",
      };
    else if (path.endsWith("/messages") && route.request().method() === "POST") {
      onSend(route.request().postDataJSON());
      json = { id: "sent" };
    } else if (path.endsWith("/sessions"))
      json = { data: [session, { ...session, id: "session_older", title: "Audience research" }] };
    else if (/\/sessions\/[^/]+$/.test(path)) json = session;
    else if (path.endsWith("/work")) json = { data: [] };
    else if (path.endsWith("/reactions")) json = { data: [] };
    await route.fulfill({ json });
  });
}
async function ready(page: Page) {
  await expect
    .poll(() =>
      page.evaluate(() => {
        const raw = localStorage.getItem("everruns:application-offline:v1:index");
        return raw ? JSON.parse(raw).chats[0]?.messages.length : 0;
      }),
    )
    .toBe(2);
  await page.evaluate(() => window.dispatchEvent(new Event("fixture-start-worker")));
  await page.evaluate(() => navigator.serviceWorker.ready);
  await expect
    .poll(() => page.evaluate(() => navigator.serviceWorker.controller?.scriptURL))
    .toContain("application-sw.js");
  await expect
    .poll(() =>
      page.evaluate(async () => {
        const cache = await caches.open("everruns-application-shell-v2");
        return !!(await cache.match("/offline"));
      }),
    )
    .toBe(true);
}
test("offline cold launch reads previous chats and preserves drafts across windows without sending on reconnect", async ({
  page,
  context,
  browserName,
}, info) => {
  const sends: unknown[] = [];
  await fixtures(page, (body) => sends.push(body));
  await page.goto(origin + "/chats/planner");
  await expect(page.getByText("Focus on a clear promise and a useful first result.")).toBeVisible();
  await ready(page);
  await context.setOffline(true);
  const composer = page.getByRole("textbox", { name: "Message", exact: true });
  await composer.fill("A draft written without a connection");
  await expect(page.getByRole("button", { name: "Send ↑", exact: true })).toBeDisabled();
  await page.reload();
  await expect(page.getByText("Offline copy")).toBeVisible();
  await expect(page.getByText('console.log("cached code");', { exact: false })).toBeVisible();
  await expect(page.getByText("flowchart LR; A-->B", { exact: false })).toBeVisible();
  await expect(page.getByText("Focus on a clear promise and a useful first result.")).toBeVisible();
  await expect(composer).toHaveValue("A draft written without a connection");
  await composer.fill("A persistent offline draft");
  await page.close();
  const reopened = await context.newPage();
  await reopened.goto(origin + "/chats/planner?session=session_saved");
  await expect(reopened.getByRole("textbox", { name: "Message", exact: true })).toHaveValue(
    "A persistent offline draft",
  );
  await reopened.setViewportSize({ width: 390, height: 844 });
  await reopened.screenshot({ path: info.outputPath("offline-mobile@2x.png") });
  await reopened.setViewportSize({ width: 540, height: 844 });
  await reopened.screenshot({ path: info.outputPath("offline-chat@2x.png") });
  await reopened.setViewportSize({ width: 390, height: 844 });
  await context.setOffline(false);
  await expect(reopened.getByRole("link", { name: "Back to live chat" })).toBeVisible();
  expect(sends).toHaveLength(0);
  if (browserName === "webkit") {
    // WebKit doesn't expose controlled-page requests to Playwright routing.
    // Offline launch above uses the real worker; release it before re-entering
    // the authenticated API rendering fixture (which has no real login).
    await reopened.evaluate(async () => {
      for (const registration of await navigator.serviceWorker.getRegistrations())
        await registration.unregister();
    });
    await context.route("**/application-sw.js", (route) => route.abort());
  }
  await fixtures(reopened, (body) => sends.push(body));
  await reopened.getByRole("link", { name: "Back to live chat" }).click();
  await expect(reopened.getByRole("textbox", { name: "Message", exact: true })).toHaveValue(
    "A persistent offline draft",
  );
  await reopened.getByRole("button", { name: "Send ↑", exact: true }).click();
  await expect.poll(() => sends.length).toBe(1);
  expect(JSON.stringify(sends[0])).toContain("A persistent offline draft");
  await expect(reopened.getByRole("textbox", { name: "Message", exact: true })).toHaveValue("");
});
test("denied access clears saved text and drafts; CacheStorage contains no API or private documents", async ({
  page,
}) => {
  await fixtures(page, () => {});
  await page.goto(origin + "/chats/planner");
  await ready(page);
  await page.getByRole("textbox", { name: "Message", exact: true }).fill("Private draft");
  const keys = await page.evaluate(async () => {
    const cache = await caches.open("everruns-application-shell-v2");
    return (await cache.keys()).map((request) => new URL(request.url).pathname);
  });
  expect(keys.every((path) => path === "/offline" || path.startsWith("/_next/static/"))).toBe(true);
  await page
    .context()
    .route("**/api/application/manifest", (route) => route.fulfill({ status: 403, json: {} }));
  await page.reload();
  await expect
    .poll(() => page.evaluate(() => localStorage.getItem("everruns:application-offline:v1:index")))
    .toBeNull();
  expect(
    await page.evaluate(() =>
      Object.keys(localStorage).filter((key) => key.startsWith("everruns:work-chat:")),
    ),
  ).toEqual([]);
});

test("cache pruning preserves the current offline shell's required assets", async ({ page }) => {
  await fixtures(page, () => {});
  await page.goto(origin + "/chats/planner");
  await ready(page);
  const result = await page.evaluate(async () => {
    const cache = await caches.open("everruns-application-shell-v2");
    const html = await (await cache.match("/offline"))!.text();
    const required = [...html.matchAll(/(?:src|href)="(\/_next\/static\/[^"<>]+)"/g)].map((match) =>
      match[1].replaceAll("&amp;", "&"),
    );
    for (let i = 0; i < 165; i++)
      await cache.put(`/_next/static/old-${i}.js`, new Response("// old build"));
    await fetch(required[0] + "?pruning-check=1");
    return {
      available: await Promise.all(required.map(async (path) => !!(await cache.match(path)))),
      count: (await cache.keys()).length,
    };
  });
  expect(result.available.every(Boolean)).toBe(true);
  expect(result.count).toBeLessThanOrEqual(160);
});
