import { test, expect } from "@playwright/test";

// Rendering and retry behavior only; the Rust domain suite uses real PostgreSQL
// to verify admission, grants, visibility, quota and delivery boundaries.
test("participants browse runtime rooms and retry creation with the same key", async ({ page }) => {
  // Both collection and room routes compile on first use in the dev server.
  test.setTimeout(180_000);
  const rooms = [{ slug: "launch-review", name: "Launch review", visibility: "restricted" }];
  let created = false,
    firstKey = "";
  await page.route("**/api/application/**", async (route) => {
    const path = new URL(route.request().url()).pathname.replace("/api/application/", "");
    let data: unknown;
    if (path === "manifest") data = { name: "Studio", description: "Work together", resources: [] };
    else if (path === "collaboration")
      data = { can_create: true, templates: [{ name: "conversation" }] };
    else if (path === "rooms" && route.request().method() === "GET")
      data = { data: rooms, next: null };
    else if (path === "rooms") {
      const body = route.request().postDataJSON();
      if (!created) {
        created = true;
        firstKey = body.idempotency_key;
        await route.fulfill({ status: 503, body: "connection lost after commit" });
        return;
      }
      expect(body.idempotency_key).toBe(firstKey);
      data = { slug: body.slug, name: body.name, visibility: "restricted" };
    } else if (path === "rooms/incident-review")
      data = {
        name: "Incident review",
        topic: "Shared investigation",
        members: [
          {
            id: "rmem_reviewer",
            handle: "reviewer",
            display_name: "Reviewer",
            kind: "outside_agent",
          },
        ],
      };
    else if (path === "rooms/incident-review/messages")
      data = {
        data: [
          {
            id: "rmsg_review",
            text: "Ready to review the incident.",
            author: { display_name: "Reviewer", handle: "reviewer", kind: "outside_agent" },
            created_at: "2026-11-29T12:00:00Z",
            reply_count: 0,
            deleted: false,
          },
        ],
        has_more: false,
      };
    else {
      await route.fulfill({ status: 404, body: "Not found" });
      return;
    }
    await route.fulfill({ json: data });
  });
  await page.goto("http://studio.localhost:9140/rooms");
  await expect(page.getByRole("heading", { name: "Rooms", level: 1, exact: true })).toBeVisible();
  await expect(page.getByRole("link", { name: /Launch review/ })).toBeVisible();
  await page.screenshot({ path: "test-results/application-rooms@2x.png" });
  await page.getByLabel("Name", { exact: true }).fill("Incident review");
  await page.getByLabel("Room address").fill("incident-review");
  await page.getByRole("button", { name: "Create room", exact: true }).click();
  await expect(page.getByText("The request could not be completed", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Create room", exact: true }).click();
  await expect(page).toHaveURL(/\/rooms\/incident-review$/, { timeout: 60000 });
  await expect(page.getByRole("heading", { name: "Incident review", exact: true })).toBeVisible();
  await expect(page.locator("article").getByText("External agent", { exact: true })).toBeVisible();
});
