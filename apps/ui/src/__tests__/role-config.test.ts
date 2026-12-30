import { agentsUsingRoleSet, rolesConfig, withRolesConfig } from "@/components/roles/role-config";
import { describeRule, roleSetInput, type RoleSet } from "@/lib/api/roles";
import type { Agent } from "@/lib/api/types";

function agent(id: string, capabilities: Agent["capabilities"]): Agent {
  return { id, name: id, capabilities } as unknown as Agent;
}

const shell = { ref: "session_file_system", config: {} };

describe("roles capability config", () => {
  it("reads the role set and restrictions, or null without the capability", () => {
    const a = agent("a", [
      shell,
      {
        ref: "roles",
        config: { role_set: "Repository", restrict: [{ tools: ["x"], roles: ["Owner"] }] },
      },
    ]);
    expect(rolesConfig(a)?.role_set).toBe("Repository");
    expect(rolesConfig(a)?.restrict).toHaveLength(1);
    expect(rolesConfig(agent("b", [shell]))).toBeNull();
  });

  it("adds, replaces and removes the roles capability, keeping the others", () => {
    const a = agent("a", [shell]);
    const added = withRolesConfig(a, { role_set: "Support" });
    expect(added).toEqual([shell, { ref: "roles", config: { role_set: "Support" } }]);
    const b = agent("b", added);
    expect(withRolesConfig(b, { role_set: "Repository" })[1].config).toEqual({
      role_set: "Repository",
    });
    expect(withRolesConfig(b, null)).toEqual([shell]);
  });

  it("finds the agents using a set by name in any case", () => {
    const agents = [
      agent("a", [{ ref: "roles", config: { role_set: "repository" } }]),
      agent("b", [{ ref: "roles", config: { role_set: "Support" } }]),
      agent("c", [shell]),
    ];
    expect(agentsUsingRoleSet(agents, "Repository").map((x) => x.id)).toEqual(["a"]);
  });
});

describe("role set helpers", () => {
  it("describes rules the way people read them", () => {
    expect(describeRule({ provider: "github", realm: "everruns" })).toBe("GitHub owner everruns");
    expect(describeRule({ provider: "slack", realm: "T024" })).toBe("Slack workspace T024");
    expect(describeRule({ provider: "custom", realm: "x" })).toBe("custom x");
  });

  it("turns a stored set into an editable input with defaults filled", () => {
    const set = {
      id: "roleset_1",
      name: "Repository",
      everyone_steers: false,
      roles: [{ name: "Maintainer" }],
      created_at: "",
      updated_at: "",
    } as RoleSet;
    expect(roleSetInput(set)).toEqual({
      name: "Repository",
      description: null,
      everyone_steers: false,
      roles: [
        {
          name: "Maintainer",
          description: null,
          can_steer: true,
          can_approve: [],
          can_assign: [],
          rules: [],
        },
      ],
    });
  });
});
