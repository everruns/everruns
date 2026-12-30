import { Activity } from "lucide-react";
import { HealthIcon } from "@/components/icons/facet-icons";
import {
  defaultBuildNavigation,
  defaultNavigationSections,
  navigationGroupForPath,
  visibleNavigationSections,
} from "@/lib/navigation";
import { settingsNavigationSections } from "@/lib/settings-navigation";
import type { FeatureFlags } from "@/lib/api/types";

// EVE-869: a page's group is decided in exactly one place — the sidebar section
// table. These pin the derivation the breadcrumb depends on.
describe("navigationGroupForPath", () => {
  it("carries the group down to detail and sub-routes", () => {
    expect(navigationGroupForPath("/sessions/ses-abc123")).toBe("Observability");
    expect(navigationGroupForPath("/agents/agent-1/edit")).toBe("Build");
    expect(navigationGroupForPath("/agents/all")).toBe("Build");
  });

  it("matches on segment boundaries, not string prefixes", () => {
    // `/identities` starts with `/agent` but is its own route; a naive
    // prefix match would resolve it through `/agents`.
    expect(navigationGroupForPath("/identities")).toBe("Blocks");
    expect(navigationGroupForPath("/identities/id-1")).toBe("Blocks");
  });

  it("prefers the longest matching route", () => {
    // Both `/durable` and `/durable/workers` match; the more specific wins.
    expect(navigationGroupForPath("/durable/workers")).toBe("System");
    expect(navigationGroupForPath("/system/health")).toBe("System");
  });

  it("gives no group to pages outside a labelled section", () => {
    // Chats, Overview and Settings have no group header in the sidebar, so
    // their pages take no prefix.
    expect(navigationGroupForPath("/home")).toBeUndefined();
    expect(navigationGroupForPath("/chats")).toBeUndefined();
    expect(navigationGroupForPath("/chats/thread-1")).toBeUndefined();
    expect(navigationGroupForPath("/settings/organization")).toBeUndefined();
    expect(navigationGroupForPath("/not-a-route")).toBeUndefined();
  });

  it("follows the section table, so regrouping a route needs no page change", () => {
    const regrouped = defaultNavigationSections.map((section) =>
      section.label === "Build" ? { ...section, label: "Workshop" } : section,
    );
    expect(navigationGroupForPath("/agents/agent-1", regrouped)).toBe("Workshop");
  });

  it("groups destinations as Build, Observability, Blocks and Quality", () => {
    const groups = Object.fromEntries(
      defaultNavigationSections
        .filter((section) => section.label)
        .map((section) => [section.label, section.items.map((item) => item.name)]),
    );
    expect(Object.keys(groups).slice(0, 4)).toEqual([
      "Build",
      "Observability",
      "Blocks",
      "Quality",
    ]);
    expect(groups.Build).toEqual(["Agents", "Applications", "Playground", "Extractions"]);
    expect(groups.Observability).toEqual(["Sessions", "Rooms", "Monitoring"]);
    expect(groups.Blocks).toEqual([
      "Capabilities",
      "Skills",
      "Knowledge",
      "Memory",
      "Identities",
      "Models",
      "Web search",
      "Email",
      "Sandboxes",
    ]);
  });
});

describe("Build navigation", () => {
  it("puts adoption-gated Extractions last", () => {
    expect(defaultBuildNavigation.at(-1)).toMatchObject({
      name: "Extractions",
      href: "/extractions",
      flag: "extractions",
    });
  });
});

describe("secondary navigation groups", () => {
  it.each(["Blocks", "Observability"])("starts %s collapsed", (label) => {
    expect(defaultNavigationSections.find((section) => section.label === label)).toMatchObject({
      defaultCollapsed: true,
    });
  });
});

// Two entries with the same icon in one sidebar section read as the same page
// at a glance. Lucide's Activity draws the same pulse line as Facet's Health
// icon, so it counts as Health too (Tracing once used it beside Health).
const sameDrawing = new Map<unknown, unknown>([[Activity, HealthIcon]]);

describe("sidebar icons", () => {
  it.each([
    ...settingsNavigationSections.map((section) => ["Settings", section] as const),
    ...defaultNavigationSections.map((section) => ["Main", section] as const),
  ])("%s / %s.label has no repeated icon", (_sidebar, section) => {
    const seen = new Map<unknown, string>();
    for (const item of section.items) {
      const drawing = sameDrawing.get(item.icon) ?? item.icon;
      const other = seen.get(drawing);
      expect(other ? `${item.name} repeats ${other}'s icon` : undefined).toBeUndefined();
      seen.set(drawing, item.name);
    }
  });
});

// knowledge/integrations/user-mcp-servers.md, Plan step 8: the org MCP catalog
// lives in Settings > Organization, visible only to people who manage it.
describe("MCP catalog location", () => {
  const flags = {} as FeatureFlags;
  const hasRole = () => true;

  it("lists MCP catalog under Settings > Organization for people who manage it", () => {
    const sections = visibleNavigationSections(
      settingsNavigationSections,
      flags,
      hasRole,
      false,
      (policy) => policy === "mcp_server.manage",
    );
    const organization = sections.find((section) => section.label === "Organization");
    expect(organization?.items.find((item) => item.name === "MCP catalog")?.href).toBe(
      "/settings/mcp-catalog",
    );
  });

  it("hides the Settings entry from people who cannot manage the catalog", () => {
    const visible = (can?: (policy: string) => boolean) =>
      visibleNavigationSections(settingsNavigationSections, flags, hasRole, false, can)
        .flatMap((section) => section.items)
        .some((item) => item.href === "/settings/mcp-catalog");
    expect(visible((policy) => policy === "mcp_server.view")).toBe(false);
    expect(visible(() => false)).toBe(false);
    // No policy checker at all fails closed.
    expect(visible()).toBe(false);
  });
});
