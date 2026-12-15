import { test, expect, type Page } from "@playwright/test";
import { DEFAULT_ORG_ID, mockKnowledgeApi } from "./fixtures/knowledge-app";

test.use({ deviceScaleFactor: 2 });

// Rendering fixture: fictional organization, actors and agent.
const SET_ID = "roleset_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const AGENT_ID = "agent_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const actor = (id: string, name: string, description: string) => ({
  id,
  organization_id: DEFAULT_ORG_ID,
  usage: "end_user",
  name,
  description,
  status: "active",
  created_at: "2026-12-01T10:00:00Z",
  updated_at: "2026-12-01T10:00:00Z",
});
const actors = [
  actor("actor_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1", "Dana Reyes", "GitHub @dreyes"),
  actor("actor_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa2", "Sam Okafor", "Slack, support team"),
  actor("actor_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa3", "Lee Park", "Website chat visitor"),
];
const roleSet = {
  id: SET_ID,
  name: "Repository roles",
  description: "Who may ask the Developer agent for work and who approves merges.",
  everyone_steers: false,
  roles: [
    {
      name: "maintainer",
      description: "Owns the repository",
      can_steer: true,
      can_assign: ["contributor"],
      rules: [{ provider: "github", realm: "everruns" }],
    },
    {
      name: "contributor",
      description: "May ask for fixes",
      can_steer: true,
      can_assign: [],
      rules: [],
    },
  ],
  created_at: "2026-12-01T10:00:00Z",
  updated_at: "2026-12-01T10:00:00Z",
};
const holders = [
  {
    role: "maintainer",
    holders: [{ id: actors[0].id, name: "Dana Reyes", kind: "actor" }],
  },
  {
    role: "contributor",
    holders: [
      { id: actors[1].id, name: "Sam Okafor", kind: "actor" },
      { id: AGENT_ID, name: "Developer", kind: "agent" },
    ],
  },
];
const agent = {
  id: AGENT_ID,
  name: "developer",
  display_name: "Developer",
  description: "Fixes issues in the repository",
  system_prompt: "Fictional UI fixture",
  capabilities: [
    {
      ref: "roles",
      config: {
        role_set: "Repository roles",
        restrict: [
          { tools: ["github_merge_pull_request"], roles: ["maintainer"], on_miss: "hold" },
        ],
      },
    },
  ],
  tags: [],
  starters: [],
  initial_files: [],
  status: "active",
  created_at: "2026-12-01T10:00:00Z",
  updated_at: "2026-12-01T10:00:00Z",
};

async function mockRoles(page: Page) {
  await page.route("**/api/v1/platform/role-sets**", (route) => {
    const path = new URL(route.request().url()).pathname;
    if (path.endsWith("/holders")) return route.fulfill({ json: holders });
    if (path.endsWith(SET_ID)) return route.fulfill({ json: roleSet });
    return route.fulfill({ json: [roleSet] });
  });
  await page.route("**/api/v1/platform/role-holders/**", (route) =>
    route.fulfill({
      json: [{ role_set_id: SET_ID, role_set_name: roleSet.name, role: "contributor" }],
    }),
  );
  await page.route("**/api/v1/platform/actors?*", (route) =>
    route.fulfill({ json: { data: actors, has_more: false, total: actors.length } }),
  );
  await page.route("**/api/v1/platform/agents?*", (route) =>
    route.fulfill({ json: { data: [agent], has_more: false, total: 1 } }),
  );
  await page.route(`**/api/v1/platform/agents/${AGENT_ID}/**`, (route) =>
    route.fulfill({ json: [] }),
  );
  await page.route(`**/api/v1/platform/agents/${AGENT_ID}`, (route) =>
    route.fulfill({ json: agent }),
  );
}

test("Identities shows actors with their roles and a Roles tab for role sets", async ({
  page,
  context,
  baseURL,
}, testInfo) => {
  test.setTimeout(120000);
  await context.addCookies([
    { name: "access_token", value: "e2e-only", domain: new URL(baseURL!).hostname, path: "/" },
  ]);
  await mockKnowledgeApi(page, { layout: "classic" });
  await mockRoles(page);
  await page.setViewportSize({ width: 1440, height: 1000 });

  await page.goto("/identities");
  await expect(page.getByRole("heading", { name: "Identities", exact: true })).toBeVisible();
  const sections = page.getByRole("navigation", { name: "Identities sections" });
  await expect(sections.getByRole("link", { name: /^Actors/ })).toBeVisible();
  await expect(page.getByText("Dana Reyes", { exact: true })).toBeVisible();
  await expect(page.getByText("maintainer").first()).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath("identities-actors.png") });

  await sections.getByRole("link", { name: /^Roles/ }).click();
  await expect(page).toHaveURL(/\/identities\/roles$/, { timeout: 30000 });
  await expect(page.getByText("Repository roles").first()).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Remove contributor from Sam Okafor" }),
  ).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath("identities-roles.png") });

  await page.goto("/virtual-users");
  await expect(page).toHaveURL(/\/identities$/);
});

test("Agent Access tab picks a role set and restricts tools to roles", async ({
  page,
  context,
  baseURL,
}, testInfo) => {
  test.setTimeout(120000);
  await context.addCookies([
    { name: "access_token", value: "e2e-only", domain: new URL(baseURL!).hostname, path: "/" },
  ]);
  await mockKnowledgeApi(page, { layout: "classic" });
  await mockRoles(page);
  await page.setViewportSize({ width: 1440, height: 1000 });

  await page.goto(`/agents/${AGENT_ID}?tab=access`);
  await expect(page.getByText("Restricted to").first()).toBeVisible();
  await expect(page.locator('input[value="github_merge_pull_request"]')).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath("agent-access.png") });
});
