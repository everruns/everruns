import { defineConfig } from "@playwright/test";
import base from "./playwright.config";
export default defineConfig({
  ...base,
  timeout: process.env.CHAT_TEST_PRODUCTION === "1" ? 90_000 : 180_000,
  testMatch: ["application-layout.spec.ts", "chat.spec.ts", "presentation.spec.ts"],
  outputDir: "../../.local/test-results/workspace-smoke/published",
  reporter: [
    ["list"],
    ["json", { outputFile: "../../.local/test-results/workspace-smoke/published-results.json" }],
  ],
  use: {
    ...base.use,
    video: { mode: "on", size: { width: 1440, height: 1000 } },
    screenshot: "on",
    trace: "retain-on-failure",
    launchOptions: { slowMo: 150 },
  },
});
