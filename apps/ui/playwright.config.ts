import { defineConfig, devices } from "@playwright/test";

const baseURL = process.env.PLAYWRIGHT_BASE_URL ?? "http://localhost:9100";
const useExternalServer = !!process.env.PLAYWRIGHT_BASE_URL;

/**
 * Playwright configuration for UI e2e tests.
 *
 * Usage:
 *   pnpm run e2e          # Run tests
 *   pnpm run e2e:ui       # Run with UI mode
 *   pnpm run e2e:headed   # Run in headed mode
 */
export default defineConfig({
  testDir: "./e2e",
  outputDir: "./e2e/test-results",

  // Run tests in parallel
  fullyParallel: true,

  // Fail the build on CI if you accidentally left test.only in the source code
  forbidOnly: !!process.env.CI,

  // Retry on CI only
  retries: process.env.CI ? 2 : 0,

  // Opt out of parallel tests on CI
  workers: process.env.CI ? 1 : undefined,

  // Reporter to use
  reporter: [["html", { outputFolder: "./e2e/playwright-report" }], ["list"]],

  // Shared settings for all projects
  use: {
    // Base URL to use in actions like `await page.goto('/')`
    baseURL,

    // Collect trace when retrying the failed test
    trace: "on-first-retry",

    // Take screenshot on failure
    screenshot: "only-on-failure",
  },

  // Configure projects for browsers
  projects: [
    {
      name: "chromium",
      use: {
        ...devices["Desktop Chrome"],
        launchOptions: {
          // Allow overriding chromium for restricted sandbox environments.
          executablePath: process.env.PLAYWRIGHT_CHROMIUM_PATH,
          // --single-process is intentionally omitted: it causes the browser
          // context to be torn down mid-test on modern chromium, surfacing as
          // flaky "Target page, context or browser has been closed" errors.
          args: [
            "--no-sandbox",
            "--disable-setuid-sandbox",
            "--disable-gpu",
            "--disable-software-rasterizer",
            "--disable-dev-shm-usage",
          ],
        },
      },
    },
  ],

  // Locally, tests share the dev server. CI builds the console first: over a whole run `next dev`
  // grows past 10 GB and stops answering for half a minute while it saves its cache to disk, which
  // timed out whichever test was running.
  webServer: useExternalServer
    ? undefined
    : {
        command: process.env.CI ? "pnpm run e2e:serve" : "pnpm run dev",
        url: baseURL,
        env: { ...process.env, AUTH_MODE: process.env.AUTH_MODE ?? "none" },
        reuseExistingServer: !process.env.CI,
        timeout: (process.env.CI ? 600 : 120) * 1000,
      },
});
