import { defineConfig } from "@playwright/test";
import base from "./playwright.config";

const galleries = process.env.SMOKE_GALLERIES === "1";
const live = process.env.SMOKE_LIVE === "1";
const suite = live ? "live" : galleries ? "gallery" : "console";

// Record the actual app with deterministic UI fixtures. Backend persistence is
// verified separately against the local stack; these clips do not claim OIDC/LLM coverage.
export default defineConfig({
  ...base,
  testMatch: live
    ? ["workspace-live.smoke.spec.ts"]
    : galleries
      ? ["workspace-gallery.smoke.spec.ts"]
      : [
          "workspace-surfaces.smoke.spec.ts",
          "classic-inline-chat.spec.ts",
          "chat-navigation.spec.ts",
        ],
  fullyParallel: false,
  workers: 1,
  retries: 0,
  timeout: galleries ? 180_000 : 90_000,
  outputDir: `../../.local/test-results/workspace-smoke/${suite}`,
  reporter: [
    ["list"],
    ["json", { outputFile: `../../.local/test-results/workspace-smoke/${suite}-results.json` }],
  ],
  use: {
    ...base.use,
    baseURL: process.env.PLAYWRIGHT_BASE_URL ?? "http://localhost:9120",
    video: { mode: "on", size: { width: 1440, height: 1000 } },
    screenshot: "on",
    trace: "retain-on-failure",
    viewport: { width: 1440, height: 1000 },
  },
  projects: [
    { name: "chromium", use: { browserName: "chromium", launchOptions: { slowMo: 150 } } },
  ],
  webServer: undefined,
});
