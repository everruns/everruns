import {
  permissionRows,
  readSettings,
  withSettings,
} from "@/components/permissions/permission-config";
import type { Agent, ToolDefinition } from "@/lib/api/types";

const group = { name: "mcp.manage", title: "Manage my MCP servers", includes: ["a.add", "a.off"] };
const tools = [
  {
    name: "add",
    hints: {
      permission: {
        name: "a.add",
        title: "Add",
        default: "ask",
        groups: [group],
        cases: [{ argument: "url", permission: { name: "a.custom", title: "Any address" } }],
      },
    },
  },
  {
    name: "off",
    hints: { permission: { name: "a.off", title: "Turn off", default: "allow", groups: [group] } },
  },
  { name: "plain", hints: {} },
] as unknown as ToolDefinition[];

const agent = (config?: Record<string, unknown>) =>
  ({
    capabilities: [{ ref: "github" }, ...(config ? [{ ref: "permissions", config }] : [])],
  }) as unknown as Agent;

describe("agent permissions", () => {
  it("lists a group with its actions, then the rest, then names only settings know", () => {
    const rows = permissionRows(tools, { "mcp.linear.*": { mode: "never" } });
    expect(rows.map((row) => [row.name, row.group ?? null])).toEqual([
      ["mcp.manage", null],
      ["a.add", "mcp.manage"],
      ["a.off", "mcp.manage"],
      ["a.custom", null],
      ["mcp.linear.*", null],
    ]);
    expect(rows[0].members).toBe(2);
  });

  it("reads both forms of a setting and keeps the reviewer notes when saving", () => {
    const current = agent({
      notes: ["svit is ours"],
      permissions: { "a.add": "never", "a.off": { mode: "ask", up_to: "once" }, bad: 3 },
    });
    const settings = readSettings(current);
    expect(settings).toEqual({
      "a.add": { mode: "never" },
      "a.off": { mode: "ask", up_to: "once" },
    });
    delete settings["a.add"];
    expect(withSettings(current, settings)[1].config).toEqual({
      notes: ["svit is ours"],
      permissions: { "a.off": { mode: "ask", up_to: "once" } },
    });
  });

  it("drops the capability entry when nothing is left to say", () => {
    expect(withSettings(agent({ permissions: { x: "ask" } }), {})).toEqual([{ ref: "github" }]);
  });
});
