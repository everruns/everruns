import { fireEvent, render, screen } from "@testing-library/react";
import { AgentCard } from "@/components/agents/agent-card";
import type { Agent } from "@/lib/api/types";

jest.mock("next/link", () => ({
  __esModule: true,
  default: ({
    children,
    prefetch: _prefetch,
    ...props
  }: React.AnchorHTMLAttributes<HTMLAnchorElement> & { prefetch?: boolean }) => (
    <a {...props}>{children}</a>
  ),
}));

jest.mock("@/components/markdown/markdown-message", () => ({
  InlineMarkdownMessage: ({ children }: { children: React.ReactNode }) => <>{children}</>,
}));

function agent(overrides: Partial<Agent> = {}): Agent {
  return {
    id: "agent_019fda100f037c008024046d6b3d74c0",
    name: "researcher",
    display_name: "Researcher",
    description: "Researches difficult questions",
    system_prompt: "Research carefully",
    harness_id: "harness_generic",
    default_model_id: null,
    tags: [],
    capabilities: [],
    status: "active",
    created_at: "2026-08-08T00:00:00Z",
    updated_at: "2026-08-08T00:00:00Z",
    archived_at: null,
    deleted_at: null,
    effective_harness: {
      name: "generic",
      display_name: "Generic",
      status: "active",
    },
    ...overrides,
  };
}

describe("AgentCard harness metadata", () => {
  it("names the agent's harness preset without linking to a harness page", () => {
    render(<AgentCard agent={agent()} />);

    expect(screen.getByText("Generic")).toHaveAttribute("aria-label", "Harness: Generic");
    expect(screen.queryByRole("link", { name: /Harness:/ })).not.toBeInTheDocument();
  });

  it("keeps channel state and navigation visible alongside configuration and quiet tags", () => {
    render(
      <AgentCard
        agent={agent({
          channels: [{ id: "aep_slack", channel_type: "slack", enabled: true, status: "live" }],
          tags: ["sre", "simulation", "training", "safety"],
        })}
        showEditButton
      />,
    );
    expect(screen.getByRole("link", { name: "Slack: Live" })).toHaveAttribute(
      "href",
      "/agents/agent_019fda100f037c008024046d6b3d74c0?tab=integrations",
    );
    expect(screen.getByText("Generic")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Show 1 more tags" }));
    expect(screen.getByText("safety")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Slack: Live" })).toBeInTheDocument();
  });

  it("renders the edit action as one named link", () => {
    render(<AgentCard agent={agent()} showEditButton />);

    const edit = screen.getByRole("link", { name: "Edit Researcher" });
    expect(edit).toHaveAttribute(
      "href",
      "/agents/agent_019fda100f037c008024046d6b3d74c0?mode=edit",
    );
    expect(edit.querySelector("button")).not.toBeInTheDocument();
  });

  it("renders an unresolved harness honestly without a detail link", () => {
    render(
      <AgentCard
        agent={agent({
          effective_harness: {
            name: null,
            display_name: null,
            status: "unresolved",
          },
        })}
      />,
    );

    expect(screen.getByText("unavailable harness")).toHaveAttribute(
      "title",
      "Harness could not be resolved",
    );
  });
});
