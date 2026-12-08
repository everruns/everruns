import { test, expect } from "@playwright/test";

const origin = "http://studio.localhost:9140";
const assets = ["/manifest.webmanifest", "/application-icon/192", "/application-sw.js"];

test("published hosts have distinct install identities, valid icons and deep-link metadata", async ({
  page,
  request,
}) => {
  await page.route("**/api/**", (route) => route.fulfill({ status: 401, json: {} }));
  await page.goto(`${origin}/chats/planner?session=private-session`);
  await expect(page).toHaveTitle("Studio");
  await expect(page.locator('link[rel="manifest"]')).toHaveAttribute(
    "href",
    "/manifest.webmanifest",
  );
  const response = await request.get(`${origin}/manifest.webmanifest`);
  expect(response.headers()["content-type"]).toContain("application/manifest+json");
  expect(response.headers()["cache-control"]).toBe("no-store");
  const manifest = await response.json();
  expect(manifest).toMatchObject({
    id: "/",
    name: "Studio",
    start_url: "/",
    scope: "/",
    display: "standalone",
  });
  expect(JSON.stringify(manifest)).not.toMatch(/application_|resources|private-session|invited/);
  for (const size of [180, 192, 512]) {
    const icon = await request.get(`${origin}/application-icon/${size}`);
    expect(icon.status()).toBe(200);
    expect(icon.headers()["content-type"]).toBe("image/png");
    const png = await icon.body();
    expect(png.subarray(1, 4).toString()).toBe("PNG");
    expect(png.readUInt32BE(16)).toBe(size);
    expect(png.readUInt32BE(20)).toBe(size);
  }
  expect((await request.get(`${origin}/application-icon/999`)).status()).toBe(404);
  const other = await request.get("http://library.localhost:9140/manifest.webmanifest");
  expect((await other.json()).name).toBe("Library");
  // Chromium parses the actual linked manifest, independently of our JSON checks.
  const cdp = await page.context().newCDPSession(page);
  const parsed = await cdp.send("Page.getAppManifest");
  expect(parsed.errors).toEqual([]);
  expect(parsed.url).toBe(`${origin}/manifest.webmanifest`);
  await expect
    .poll(async () => (await cdp.send("Page.getInstallabilityErrors")).installabilityErrors)
    .toEqual([]);
});

test("broker, standalone chat and unknown hosts never advertise Application installs", async ({
  request,
}) => {
  for (const host of ["login", "k3m9pq2r7x", "unknown"]) {
    for (const asset of assets) {
      const response = await request.get(`http://${host}.localhost:9140${asset}`);
      expect(response.status(), `${host}${asset}`).toBe(404);
    }
  }
  const response = await request.get("http://k3m9pq2r7x.localhost:9140/");
  expect(await response.text()).not.toContain('rel="manifest"');
});

test("unpublishing removes install metadata even when host resolution was cached", async ({
  request,
}) => {
  expect((await request.get(`${origin}/manifest.webmanifest`)).status()).toBe(200);
  await request.get("http://127.0.0.1:9141/publication/unpublished");
  try {
    for (const asset of assets) expect((await request.get(`${origin}${asset}`)).status()).toBe(404);
  } finally {
    await request.get("http://127.0.0.1:9141/publication/published");
  }
});

// Suppress Chromium's automatic event so support/no-support cases are deterministic.
// Synthetic events below exercise the browser-owned prompt contract.
test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    window.addEventListener(
      "beforeinstallprompt",
      (event) => {
        if (event.isTrusted) {
          event.preventDefault();
          event.stopImmediatePropagation();
        }
      },
      { capture: true },
    );
  });
});

test("install action appears only for an available browser prompt and consumes it once", async ({
  page,
}) => {
  await page.route("**/api/**", (route) => route.fulfill({ status: 401, json: {} }));
  await page.goto(origin);
  await expect(page.getByRole("heading", { name: "A place to work together." })).toBeVisible();
  const button = page.getByRole("button", { name: "Install application", exact: true });
  await expect(button).toHaveCount(0);
  for (const outcome of ["dismissed", "accepted"]) {
    await page.evaluate((outcome) => {
      const event = new Event("beforeinstallprompt", { cancelable: true });
      Object.assign(event, {
        prompt: async () => {
          document.body.dataset.prompted = outcome;
        },
        userChoice: Promise.resolve({ outcome }),
      });
      window.dispatchEvent(event);
    }, outcome);
    await expect(button).toBeVisible();
    await button.click();
    await expect(page.locator("body")).toHaveAttribute("data-prompted", outcome);
    await expect(button).toHaveCount(0);
    await expect(
      page.getByRole("dialog", { name: "Install application", exact: true }),
    ).toHaveCount(0);
  }
});

test("no install controls or instructions appear without browser support, including on mobile", async ({
  page,
}) => {
  await page.route("**/api/**", (route) => route.fulfill({ status: 401, json: {} }));
  await page.goto(origin);
  await expect(page.getByRole("heading", { name: "A place to work together." })).toBeVisible();
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: 844 });
    if (width === 390)
      await page.getByRole("button", { name: "Application menu", exact: true }).click();
    await expect(
      page.getByRole("button", { name: "Install application", exact: true }),
    ).toHaveCount(0);
    await expect(
      page.getByRole("dialog", { name: "Install application", exact: true }),
    ).toHaveCount(0);
    await expect(page.getByText(/Add to Dock|Add to Home Screen/)).toHaveCount(0);
  }
});

test("prompt failures quietly remove the action and installation hides an available action", async ({
  page,
}, info) => {
  await page.route("**/api/**", (route) =>
    route.fulfill({
      json: {
        name: "Studio",
        description: "A shared workspace for the team.",
        resources: [
          { slug: "planner", name: "Campaign Planner", kind: "chat" },
          { slug: "editorial", name: "Editorial Desk", kind: "room" },
          { slug: "handbook", name: "Brand Handbook", kind: "memory" },
        ],
      },
    }),
  );
  await page.goto(origin);
  await expect(page.getByRole("heading", { name: "Studio", exact: true })).toBeVisible();
  const button = page.getByRole("button", { name: "Install application", exact: true });
  await page.evaluate(() => {
    const event = new Event("beforeinstallprompt", { cancelable: true });
    Object.assign(event, {
      prompt: async () => {
        throw new Error("Prompt unavailable");
      },
      userChoice: Promise.resolve({ outcome: "dismissed" }),
    });
    window.dispatchEvent(event);
  });
  await expect(button).toBeVisible();
  await page.screenshot({ path: info.outputPath("install-action@2x.png") });
  await button.click();
  await expect(button).toHaveCount(0);
  await expect(page.getByRole("dialog", { name: "Install application", exact: true })).toHaveCount(
    0,
  );
  await page.evaluate(() => {
    const event = new Event("beforeinstallprompt", { cancelable: true });
    Object.assign(event, {
      prompt: async () => {},
      userChoice: Promise.resolve({ outcome: "accepted" }),
    });
    window.dispatchEvent(event);
  });
  await expect(button).toBeVisible();
  await page.evaluate(() => window.dispatchEvent(new Event("appinstalled")));
  await expect(button).toHaveCount(0);
});

test("standalone windows omit install controls and the public shell exposes no saved private content", async ({
  page,
}) => {
  await page.addInitScript(() => Object.defineProperty(navigator, "standalone", { value: true }));
  await page.route("**/api/**", (route) => route.fulfill({ status: 401, json: {} }));
  await page.goto(origin);
  await expect(page.getByRole("heading", { name: "A place to work together." })).toBeVisible();
  await expect(page.getByRole("button", { name: "Install application", exact: true })).toHaveCount(
    0,
  );
  await page.evaluate(() => navigator.serviceWorker.ready);
  await expect
    .poll(() => page.evaluate(() => navigator.serviceWorker.controller?.scriptURL))
    .toBe(`${origin}/application-sw.js`);
  expect(await page.evaluate(() => caches.keys())).toContain("everruns-application-shell-v2");
  await page.context().setOffline(true);
  await page.reload();
  await expect(page.getByText("No saved chats on this device yet.")).toBeVisible();
});
