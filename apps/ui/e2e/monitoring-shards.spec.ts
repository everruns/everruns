import { expect, test } from "@playwright/test";
import { DEFAULT_ORG_ID, mockKnowledgeApi } from "./fixtures/knowledge-app";

// UI-only coverage: every API response below is mocked. Fleet and CP custody
// are qualified by the separate process/integration tests.
const SHARDS = [
  "feed_7e5b5983cda64f44bdf73c7069e839a1",
  "feed_13398773786642438e820fe8f41ed1b0",
] as const;
const PLANES = ["mock-plane-alpha", "mock-plane-beta"] as const;

function fleet() {
  const to = new Date().toISOString();
  const from = new Date(Date.now() - 6 * 3_600_000).toISOString();
  const shards = SHARDS.map((id, index) => ({
    shard: id,
    label: "0" as string | null, // Two different planes both use local shard 0.
    data_plane: PLANES[index]!,
    reported_at: to,
    silent: false,
    leader: `node-${index + 1}`,
    nodes: 3,
    nodes_answering: 3,
    sessions: 111 * (index + 1),
    running: 8 + index * 12,
    queued: index,
    resumed: index,
    memory_bytes: (index + 1) * 1024 ** 3,
    memory_limit_bytes: 4 * 1024 ** 3,
    cpu_cores: 0.4 + index * 0.6,
    cpu_limit_cores: 2,
    admit_p99_ms: 8 + index * 5,
    ship_lag_p99_ms: 20 + index * 15,
    term: 4,
    buckets: Array.from({ length: 8 }, (_, point) => ({
      start: new Date(Date.now() - (8 - point) * 60_000).toISOString(),
      reports: 1,
      nodes: 3,
      nodes_answering: 3,
      sessions_peak: 111 * (index + 1),
      running_peak: 4 + point + index * 10,
      queued_peak: index,
      cpu_peak_pct: 20 + point + index * 20,
      memory_peak_pct: 25 + index * 25,
      admit_p99_ms: 8 + index * 5,
      ship_lag_p99_ms: 20 + index * 15,
      turns_completed: 10 + point,
      turns_failed: 0,
      elections: 0,
      moves: 0,
    })),
  }));
  return { generated_at: to, from, to, bucket_seconds: 60, shards };
}

for (const theme of ["light", "dark"] as const) {
  test(`monitoring shards select opaque identities across planes (${theme}, mocked API)`, async ({
    browser,
    baseURL,
  }, testInfo) => {
    test.setTimeout(90_000);
    const context = await browser.newContext({
      baseURL: baseURL!,
      viewport: { width: 1440, height: 1000 },
      deviceScaleFactor: 2,
      colorScheme: theme,
      reducedMotion: "reduce",
      locale: "en-US",
    });
    const data = fleet();
    const requested: string[] = [];
    const runtimeErrors: string[] = [];
    try {
      await context.addCookies([
        { name: "everruns_theme", value: theme, url: baseURL! },
        { name: "everruns_org", value: DEFAULT_ORG_ID, url: baseURL! },
      ]);
      const page = await context.newPage();
      page.on("pageerror", (error) => runtimeErrors.push(error.message));
      page.on("console", (message) => {
        if (message.type() === "error") runtimeErrors.push(message.text());
      });
      await mockKnowledgeApi(page, { layout: "classic", role: "owner" });
      // Later handlers override the fixture's broad /api/v1 route.
      await page.route("**/api/v1/platform/agent-examples", (route) => route.fulfill({ json: [] }));
      await page.route(`**/api/v1/platform/orgs/${DEFAULT_ORG_ID}`, (route) =>
        route.fulfill({
          json: {
            id: DEFAULT_ORG_ID,
            name: "UI mock organization",
            onboarding_completed_at: data.to,
          },
        }),
      );
      await page.route("**/api/v1/platform/durable/**", async (route) => {
        const pathname = new URL(route.request().url()).pathname;
        let json: unknown;
        if (pathname === "/api/v1/platform/durable/config") {
          json = { policies: { "durable.view": true } };
        } else if (pathname === "/api/v1/platform/durable/monitoring") {
          json = {
            generated_at: data.to,
            scope: "fleet",
            window_seconds: 60,
            actors: 333,
            organizations: 2,
            actor_leases: 28,
            expired_leases: 0,
            oldest_runnable_ms: 0,
            phases: [],
            cohorts: [],
            ownership: [],
            workers: [],
            events: {},
            lease_events: {},
            cohorts_truncated: false,
            workers_truncated: false,
          };
        } else if (pathname === "/api/v1/platform/durable/monitoring/shards") {
          json = data;
        } else {
          const match = pathname.match(
            /^\/api\/v1\/platform\/durable\/monitoring\/shards\/([^/]+)\/detail$/,
          );
          if (!match) throw new Error(`Unexpected monitoring request: ${pathname}`);
          const id = decodeURIComponent(match[1]!);
          const selected = data.shards.find((shard) => shard.shard === id);
          if (!selected) throw new Error(`Unknown monitoring shard: ${id}`);
          requested.push(id);
          json = {
            shard: id,
            available: false,
            reason: `MOCK API detail: ${selected.data_plane}, local shard0.`,
            source: null,
            step_seconds: 10,
            from: data.from,
            to: data.to,
            nodes: [],
          };
        }
        await route.fulfill({ json });
      });

      await page.goto("/durable?tab=shards", { waitUntil: "networkidle" });
      await expect(page).toHaveURL(/\/durable\?tab=shards$/);
      const view = page.getByTestId("monitoring-shards");
      await expect(view).toBeVisible();
      await expect(view.getByRole("button", { name: "0", exact: true })).toHaveCount(2);
      const rows = view.locator("tbody tr");
      await expect(rows).toHaveCount(2);
      await expect(rows.nth(0)).toHaveAttribute("aria-selected", "true");
      await expect(view.getByTestId("shard-detail-unavailable")).toContainText(PLANES[0]);
      await view.getByRole("button", { name: "0", exact: true }).nth(1).click();
      await expect(rows.nth(1)).toHaveAttribute("aria-selected", "true");
      await expect(rows.nth(0)).toHaveAttribute("aria-selected", "false");
      await expect(view.getByTestId("shard-detail-unavailable")).toContainText(PLANES[1]);
      expect(requested).toContain(SHARDS[0]);
      expect(requested).toContain(SHARDS[1]);
      expect(requested).not.toContain("0");
      await expect(page.locator("html")).toHaveClass(
        theme === "dark" ? /\bdark\b/ : /^(?!.*\bdark\b).*$/,
      );
      await expect(
        view.getByRole("img", { name: "Shard load over time", exact: true }).locator("svg"),
      ).toBeVisible();
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      const png = await page.screenshot({
        fullPage: true,
        scale: "device",
        animations: "disabled",
      });
      expect(png.readUInt32BE(16)).toBe(2880);
      expect(png.readUInt32BE(20)).toBeGreaterThanOrEqual(2000);
      await testInfo.attach(`monitoring-shards-${theme}-mock-api@2x.png`, {
        body: png,
        contentType: "image/png",
      });

      // Removing the display label must not change the selected opaque key.
      data.shards[1]!.label = null;
      await view.getByRole("button", { name: "1h", exact: true }).click();
      await expect(view.getByRole("button", { name: SHARDS[1], exact: true })).toBeVisible();
      await expect(view.getByRole("heading", { name: SHARDS[1], exact: true })).toBeVisible();
      await expect(rows.nth(1)).toHaveAttribute("aria-selected", "true");
      expect(runtimeErrors).toEqual([]);
    } finally {
      await context.close();
    }
  });
}
