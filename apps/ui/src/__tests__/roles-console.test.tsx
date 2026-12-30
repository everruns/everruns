import { fireEvent, render, screen, within } from "@testing-library/react";
import { RoleSetsPanel } from "@/components/roles/role-sets-panel";
import { AgentAccessTab } from "@/components/agents/agent-access-tab";
import type { RoleSet } from "@/lib/api/roles";
import type { Agent } from "@/lib/api/types";

let mockRole = "owner";
const mockUpdateAgent = jest.fn();
const mockMutations = {
  create: { mutate: jest.fn(), isPending: false, error: null },
  update: { mutate: jest.fn(), isPending: false, error: null },
  archive: { mutate: jest.fn(), isPending: false, error: null },
  assign: { mutate: jest.fn(), isPending: false, error: null, reset: jest.fn() },
  remove: { mutate: jest.fn(), isPending: false, error: null },
};
const repository: RoleSet = {
  id: "roleset_repo",
  name: "Repository",
  description: "Who may steer the repository agents",
  everyone_steers: false,
  roles: [
    {
      name: "Maintainer",
      can_steer: true,
      can_assign: ["Contributor"],
      can_approve: [{ permission: "github.*", up_to: "chat" }],
      rules: [],
    },
    {
      name: "Contributor",
      can_steer: true,
      can_assign: [],
      rules: [{ provider: "github", realm: "everruns" }],
    },
  ],
  created_at: "",
  updated_at: "",
};
const housekeeping = {
  id: "agent_hk",
  name: "housekeeping",
  display_name: "Housekeeping",
  capabilities: [
    {
      ref: "roles",
      config: {
        role_set: "Repository",
        restrict: [{ tools: ["github_merge_*"], roles: ["Maintainer"], on_miss: "hold" }],
      },
    },
  ],
} as unknown as Agent;

jest.mock("@/providers/locale-provider", () => ({ useUiTranslations: () => (s: string) => s }));
jest.mock("@/providers/org-provider", () => ({
  useOrg: () => ({ currentOrg: { public_id: "org_test", role: mockRole } }),
}));
jest.mock("@/hooks", () => ({
  useAgents: () => ({ data: [housekeeping] }),
  useUpdateAgent: () => ({ mutate: mockUpdateAgent, isPending: false, error: null }),
}));
jest.mock("@/hooks/use-roles", () => ({
  useRoleSets: () => ({ data: [repository], isLoading: false, error: null }),
  useRoleHolders: () => ({
    data: [
      { role: "Maintainer", holders: [{ id: "identity_ann", name: "Ann", kind: "actor" }] },
      { role: "Contributor", holders: [] },
    ],
  }),
  useHeldRoles: () => ({
    data: [
      {
        role_set_id: "roleset_repo",
        role_set: "Repository",
        role: "Maintainer",
        source: "assigned",
      },
    ],
  }),
  useRoleSetMutations: () => mockMutations,
}));
// Covered by agent-permissions.test.ts; it reads the agent's tools over HTTP.
jest.mock("@/components/permissions/agent-permissions-section", () => ({
  AgentPermissionsSection: () => null,
}));
const mockRevoke = jest.fn();
jest.mock("@/hooks/use-permissions", () => ({
  usePermissionGrants: () => ({
    data: [
      {
        id: "grant_1",
        title: "Merge pull requests",
        target: { type: "github_repository", id: "everruns/styk" },
        scope: "always",
        approved_by_name: "Mia",
      },
    ],
  }),
  useRevokePermissionGrant: () => ({ mutate: mockRevoke, isPending: false, error: null }),
}));
jest.mock("@/components/virtual-user/virtual-user-select", () => ({
  VirtualUserSelect: () => null,
}));

beforeEach(() => {
  mockRole = "owner";
  jest.clearAllMocks();
});

describe("Identities > Roles", () => {
  it("shows the set's roles, rules, holders and the agents using it", () => {
    render(<RoleSetsPanel />);
    expect(screen.getByRole("heading", { name: "Repository" })).toBeInTheDocument();
    expect(screen.getByText("Used by Housekeeping")).toBeInTheDocument();
    expect(screen.getByText("GitHub owner everruns")).toBeInTheDocument();
    expect(screen.getByText("github.*")).toBeInTheDocument();
    const maintainer = screen.getByText("Maintainer", { selector: "div" }).closest("tr")!;
    expect(within(maintainer).getByText("Ann")).toBeInTheDocument();
    expect(within(maintainer).getByText("Contributor")).toBeInTheDocument();
  });

  it("lets an admin flip the everyone switch and remove a holder", () => {
    render(<RoleSetsPanel />);
    fireEvent.click(screen.getByRole("switch", { name: "Everyone may give agents work" }));
    expect(mockMutations.update.mutate).toHaveBeenCalledWith(
      expect.objectContaining({
        id: "roleset_repo",
        input: expect.objectContaining({ everyone_steers: true }),
      }),
      expect.anything(),
    );
    fireEvent.click(screen.getByRole("button", { name: "Remove Maintainer from Ann" }));
    expect(mockMutations.remove.mutate).toHaveBeenCalledWith({
      id: "roleset_repo",
      role: "Maintainer",
      holder: "identity_ann",
    });
  });

  it("is read-only for members", () => {
    mockRole = "member";
    render(<RoleSetsPanel />);
    expect(screen.queryByRole("button", { name: "Edit set" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Remove Maintainer/ })).not.toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "Everyone may give agents work" })).toBeDisabled();
  });
});

describe("Agent > Access", () => {
  it("lists what people allowed and takes it back", () => {
    render(<AgentAccessTab agent={housekeeping} canEdit />);
    expect(screen.getByText("everruns/styk")).toBeInTheDocument();
    expect(screen.getByText("Always")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Revoke" }));
    expect(mockRevoke).toHaveBeenCalledWith("grant_1");
  });

  it("shows the agent's own roles and saves edited restrictions", () => {
    render(<AgentAccessTab agent={housekeeping} canEdit />);
    expect(screen.getByText("This agent's own roles")).toBeInTheDocument();
    expect(screen.getByDisplayValue("github_merge_*")).toBeInTheDocument();

    fireEvent.change(screen.getByDisplayValue("github_merge_*"), {
      target: { value: "github_merge_*, github_delete_*" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save restrictions" }));
    const [{ request }] = mockUpdateAgent.mock.calls[0];
    expect(request.capabilities).toEqual([
      {
        ref: "roles",
        config: {
          role_set: "Repository",
          restrict: [
            {
              tools: ["github_merge_*", "github_delete_*"],
              roles: ["Maintainer"],
              on_miss: "hold",
            },
          ],
        },
      },
    ]);
  });

  it("hides the editing controls without edit rights", () => {
    render(<AgentAccessTab agent={housekeeping} canEdit={false} />);
    expect(screen.queryByRole("button", { name: "Add restriction" })).not.toBeInTheDocument();
    expect(screen.getByDisplayValue("github_merge_*")).toBeDisabled();
  });
});
