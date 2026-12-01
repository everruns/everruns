import { expect, test } from "@playwright/test";

test.skip(process.env.SMOKE_LIVE !== "1", "Requires an explicitly selected local backend");

// Opt in through SMOKE_LIVE=1 against an AUTH_MODE=none local stack only.
// Creates uniquely named local resources and leaves them available for inspection.
test("real backend — Room reply and Memory edit persist after reload", async ({
  page,
  request,
  baseURL,
}, info) => {
  test.setTimeout(180_000);
  expect(new URL(baseURL!).hostname).toBe("localhost");
  const health = await request.get("/health");
  expect(health.ok()).toBe(true);
  const auth = await request.get("/api/v1/platform/auth/config");
  expect((await auth.json()).mode).toBe("none");
  const suffix = Date.now();
  const createdRoom = await request.post("/api/v1/platform/rooms", {
    data: {
      name: `Shared UI smoke ${suffix}`,
      topic: "Local browser verification",
      metadata: { source: "playground" },
    },
  });
  expect(createdRoom.ok()).toBe(true);
  const room = await createdRoom.json();
  const posted = await request.post(`/api/v1/platform/rooms/${room.id}/messages`, {
    data: { text: "## Launch review\n\nCheck the **facts and voice** before publishing." },
  });
  expect(posted.ok()).toBe(true);
  const root = (await posted.json()).message;
  const createdMemory = await request.post("/api/v1/platform/memories", {
    data: {
      name: `ui-smoke-${suffix}`,
      description: "Local shared UI smoke verification",
    },
  });
  expect(createdMemory.ok()).toBe(true);
  const memory = await createdMemory.json();
  const seed = await request.post(`/api/v1/platform/memories/${memory.id}/fs/README.md`, {
    data: { content: "# Brand Handbook\n\nWrite clearly. Be specific.", encoding: "text" },
  });
  expect(seed.ok()).toBe(true);
  await info.attach("resources.json", {
    body: JSON.stringify({ room: room.id, memory: memory.id }),
    contentType: "application/json",
  });

  await page.goto(`/playground/rooms/${room.id}`);
  await expect(page.getByRole("heading", { name: "Launch review" })).toBeVisible();
  await page.getByRole("button", { name: "Reply in thread", exact: true }).first().click();
  const input = page.locator(".er-room-composer textarea");
  const reply = `Approved from the shared Room composer ${suffix}.`;
  await input.fill(reply);
  await page.waitForTimeout(1200);
  await input.press("Control+Enter");
  await expect(input).toHaveValue("");
  await expect(page.getByText(reply, { exact: true })).toBeVisible();
  await page.reload();
  await expect(page.getByText(reply, { exact: true })).toBeVisible();
  const replies = await request.get(
    `/api/v1/platform/rooms/${room.id}/messages/${root.id}/replies`,
  );
  expect(replies.ok()).toBe(true);
  expect(JSON.stringify(await replies.json())).toContain(reply);
  await page.waitForTimeout(1200);
  await page.screenshot({ path: info.outputPath("room-persisted.png") });

  await page.goto(`/memory/${memory.id}`);
  await page.getByRole("tab", { name: "Files", exact: true }).click();
  await page.getByRole("button", { name: "README.md", exact: true }).click();
  const workspace = page.locator(".er-file-workspace");
  await expect(workspace.getByRole("heading", { name: "Brand Handbook" })).toBeVisible();
  await page.waitForTimeout(1200);
  await workspace.getByRole("button", { name: "Edit", exact: true }).click();
  const saved = `# Brand Handbook\n\nWrite clearly. Be specific.\n\nVerified against the real backend ${suffix}.`;
  await workspace.getByRole("textbox", { name: "File content" }).fill(saved);
  await page.waitForTimeout(1200);
  await workspace.getByRole("button", { name: "Save changes", exact: true }).click();
  await expect(workspace).toContainText(`Verified against the real backend ${suffix}.`);
  await page.reload();
  await page.getByRole("tab", { name: "Files", exact: true }).click();
  await page.getByRole("button", { name: "README.md", exact: true }).click();
  await expect(workspace).toContainText(`Verified against the real backend ${suffix}.`);
  const file = await request.get(`/api/v1/platform/memories/${memory.id}/fs/README.md`);
  expect(file.ok()).toBe(true);
  expect((await file.json()).content).toBe(saved);
  await page.waitForTimeout(1200);
  await page.screenshot({ path: info.outputPath("memory-persisted.png") });
});
