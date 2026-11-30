// Protocol fixtures qualify the shipped external widget. Deployment
// qualification separately exercises real Agents through the deployed API.
import { test, expect } from "@playwright/test";
import { readFileSync } from "node:fs";
const rendererUrl = process.env.PUBLISHED_VIEW_TEST_URL;
const source = readFileSync("../../crates/server/src/api/published_mcp/app.html", "utf8").replace(
  "__RENDERER_CONFIG__",
  JSON.stringify({
    url: rendererUrl ?? "https://renderer.example.test/view",
    origin: new URL(rendererUrl ?? "https://renderer.example.test/view").origin,
  }),
);

test("external app keeps choices through refresh, crosses hidden pages and resumes the same conversation", async ({
  page,
}) => {
  if (rendererUrl) {
    page.on("pageerror", (error) => console.log("Renderer error:", error.message));
    page.on("console", (message) => {
      if (message.type() === "error") console.log("Renderer console:", message.text());
    });
  }
  if (!rendererUrl)
    await page.route("https://renderer.example.test/view", (route) =>
      route.fulfill({
        contentType: "text/html",
        body: `<html><body><p id="plan"></p><script>const channel=new MessageChannel();channel.port1.onmessage=e=>{if(e.data.type==='everruns:published-view')document.getElementById('plan').textContent=e.data.view.data.itinerary;};parent.postMessage({type:'everruns:published-view-ready',nonce:location.hash.slice(1)},'*',[channel.port2]);</script></body></html>`,
      }),
    );
  await page.setContent(
    '<iframe id="app" title="Published app" sandbox="allow-scripts" style="width:100%;height:900px"></iframe>',
  );
  await page.evaluate(() => {
    const frame = document.getElementById("app") as HTMLIFrameElement;
    let stage = 0;
    const cursors: number[] = [];
    const delays = { nextGet: false, delivered: false };
    const answers: unknown[] = [];
    const session = () => ({
      id: "session_fixture",
      status: stage === 2 ? "idle" : "waitingforinput",
      last_turn_status: stage === 2 ? "completed" : null,
      pending_approvals: [],
      pending_questions:
        stage === 2
          ? []
          : [
              {
                tool_call_id: stage === 0 ? "destination_call" : "interests_call",
                questions:
                  stage === 0
                    ? [
                        {
                          id: "destination",
                          kind: "choice",
                          question: "Which city?",
                          options: [
                            { label: "Porto", default: true },
                            { label: "Lisbon" },
                            { label: "Barcelona" },
                          ],
                        },
                      ]
                    : [
                        {
                          id: "interests",
                          kind: "choice",
                          question: "Which interests?",
                          multi_select: true,
                          options: [
                            { label: "Architecture" },
                            { label: "Food" },
                            { label: "Nature" },
                          ],
                        },
                      ],
              },
            ],
    });
    Object.assign(window, { fixture: { cursors, answers, delays } });
    addEventListener("message", (event) => {
      if (event.source !== frame.contentWindow) return;
      const message = event.data;
      const post = (data: unknown) => frame.contentWindow?.postMessage(data, "*");
      if (message.method === "ui/initialize")
        return post({ jsonrpc: "2.0", id: message.id, result: {} });
      if (message.method === "ui/notifications/initialized")
        return post({
          jsonrpc: "2.0",
          method: "ui/notifications/tool-result",
          params: {
            structuredContent: {
              manifest: { name: "Travel Studio", interface_mode: "multi_chat" },
              session: session(),
            },
          },
        });
      if (message.method !== "tools/call") return;
      const args = message.params.arguments;
      let value: unknown;
      if (args.action === "sessions.list") value = { data: [session()] };
      else if (args.action === "session.get") {
        value = session();
        if (delays.nextGet) {
          delays.nextGet = false;
          setTimeout(() => {
            post({
              jsonrpc: "2.0",
              id: message.id,
              result: { content: [], structuredContent: value },
            });
            delays.delivered = true;
          }, 300);
          return;
        }
      } else if (args.action === "events.list") {
        const cursor = args.after_sequence ?? 0;
        cursors.push(cursor);
        value =
          cursor === 0
            ? { data: [], next_sequence: 100, has_more: true }
            : stage === 2 && cursor < 102
              ? {
                  data: [
                    {
                      id: "event_result",
                      sequence: 102,
                      type: "output.message.completed",
                      data: {
                        message: {
                          role: "agent",
                          content: [{ type: "text", text: "Lisbon · Architecture and Food" }],
                        },
                      },
                    },
                  ],
                  next_sequence: 102,
                  has_more: false,
                }
              : { data: [], next_sequence: cursor, has_more: false };
      } else if (args.action === "questions.answer") {
        answers.push(args);
        stage++;
        value = {};
      } else if (args.action === "view.get")
        value = {
          title: "Weekend",
          layout: { format: "html", source: "<p>{{itinerary}}</p>" },
          data: { itinerary: "Lisbon · Architecture and Food" },
        };
      else
        return post({
          jsonrpc: "2.0",
          id: message.id,
          result: { isError: true, content: [{ type: "text", text: "Unknown action" }] },
        });
      post({ jsonrpc: "2.0", id: message.id, result: { content: [], structuredContent: value } });
    });
  });
  await page.locator("#app").evaluate((frame, html) => {
    (frame as HTMLIFrameElement).srcdoc = html;
  }, source);
  const app = page.frameLocator("#app");
  await expect(app.getByLabel("Porto", { exact: true })).toBeChecked();
  await app.getByLabel("Lisbon", { exact: true }).check();
  await app.getByRole("textbox", { name: "Message", exact: true }).fill("Keep this draft");
  await app.getByRole("button", { name: "Refresh", exact: true }).click();
  await expect(app.getByLabel("Lisbon", { exact: true })).toBeChecked();
  await expect(app.getByRole("textbox", { name: "Message", exact: true })).toHaveValue(
    "Keep this draft",
  );
  await page.evaluate(() => {
    (window as unknown as { fixture: { delays: { nextGet: boolean } } }).fixture.delays.nextGet =
      true;
  });
  await app.getByRole("button", { name: "Refresh", exact: true }).click();
  await app.getByRole("button", { name: "Continue", exact: true }).click();
  await app.getByLabel("Architecture", { exact: true }).check();
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (window as unknown as { fixture: { delays: { delivered: boolean } } }).fixture.delays
            .delivered,
      ),
    )
    .toBe(true);
  await expect(app.getByLabel("Architecture", { exact: true })).toBeChecked();
  await app.getByLabel("Food", { exact: true }).check();
  await app.getByRole("button", { name: "Continue", exact: true }).click();
  await expect(
    app.getByRole("article").filter({ hasText: "Lisbon · Architecture and Food" }),
  ).toBeVisible();
  const rendered = app.frameLocator("#published");
  await expect(
    (rendererUrl ? rendered.frameLocator("iframe") : rendered).getByText(
      "Lisbon · Architecture and Food",
      { exact: true },
    ),
  ).toBeVisible({ timeout: 45000 });
  const evidence = await page.evaluate(
    () =>
      (
        window as unknown as {
          fixture: {
            cursors: number[];
            answers: Array<{ session_id: string; submission: unknown }>;
          };
        }
      ).fixture,
  );
  expect(evidence.cursors).toContain(100);
  expect(evidence.answers).toHaveLength(2);
  expect(evidence.answers.every((answer) => answer.session_id === "session_fixture")).toBe(true);
  expect(evidence.answers[0].submission).toMatchObject({
    tool_call_id: "destination_call",
    answers: [{ id: "destination", selected: ["Lisbon"] }],
  });
  expect(evidence.answers[1].submission).toMatchObject({
    tool_call_id: "interests_call",
    answers: [{ id: "interests", selected: ["Architecture", "Food"] }],
  });
});

test("secret questions offer a private browser conversation and the external run can be stopped", async ({
  page,
}) => {
  await page.setContent(
    '<iframe id="app" sandbox="allow-scripts" style="height:900px;width:100%"></iframe>',
  );
  await page.evaluate(() => {
    const frame = document.getElementById("app") as HTMLIFrameElement;
    let stopped = false;
    let secret = false;
    Object.assign(window, { cancelledByApp: false });
    const session = () => ({
      id: "session_fixture",
      status: stopped ? "idle" : secret ? "waitingforinput" : "active",
      last_turn_status: stopped ? "cancelled" : "completed",
      pending_approvals: [],
      pending_questions:
        stopped || !secret
          ? []
          : [
              {
                tool_call_id: "secret_call",
                questions: [{ id: "secret", kind: "secret", question: "Private credential" }],
              },
            ],
    });
    const notify = () =>
      frame.contentWindow?.postMessage(
        {
          jsonrpc: "2.0",
          method: "ui/notifications/tool-result",
          params: { structuredContent: { manifest: { name: "Private app" }, session: session() } },
        },
        "*",
      );
    Object.assign(window, {
      showSecretFixture: () => {
        secret = true;
        notify();
      },
    });
    addEventListener("message", (event) => {
      if (event.source !== frame.contentWindow) return;
      const m = event.data;
      const post = (data: unknown) => frame.contentWindow?.postMessage(data, "*");
      if (m.method === "ui/initialize") return post({ jsonrpc: "2.0", id: m.id, result: {} });
      if (m.method === "ui/notifications/initialized")
        return post({
          jsonrpc: "2.0",
          method: "ui/notifications/tool-result",
          params: { structuredContent: { manifest: { name: "Private app" }, session: session() } },
        });
      if (m.method !== "tools/call") return;
      const action = m.params.arguments.action;
      if (action === "session.cancel") {
        stopped = true;
        Object.assign(window, { cancelledByApp: true });
      }
      const value =
        action === "session.get"
          ? session()
          : action === "sessions.list"
            ? { data: [session()] }
            : action === "events.list"
              ? { data: [] }
              : {};
      post({ jsonrpc: "2.0", id: m.id, result: { content: [], structuredContent: value } });
    });
  });
  await page.locator("#app").evaluate((frame, html) => {
    (frame as HTMLIFrameElement).srcdoc = html;
  }, source);
  const app = page.frameLocator("#app");
  await expect(app.getByRole("status")).toHaveText("Agent working");
  await expect(app.getByRole("button", { name: "Stop conversation", exact: true })).toBeEnabled();
  await page.evaluate(() =>
    (window as unknown as { showSecretFixture: () => void }).showSecretFixture(),
  );
  await expect(app.getByText(/This external app cannot collect secrets/)).toBeVisible();
  await expect(app.getByRole("textbox", { name: "Private credential" })).toHaveCount(0);
  await app.getByRole("button", { name: "Stop conversation", exact: true }).click();
  await expect(app.getByRole("status")).toHaveText("cancelled");
  await expect(app.getByRole("button", { name: "Stop conversation", exact: true })).toBeDisabled();
  expect(
    await page.evaluate(() => (window as unknown as { cancelledByApp: boolean }).cancelledByApp),
  ).toBe(true);
});
