import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { AgentRuntimeSection } from "@/components/agents/agent-runtime-section";
import type { Capability } from "@/lib/api/types";
import { previewAgent } from "@/lib/api/agents";

jest.mock("@/lib/api/agents", () => ({ previewAgent: jest.fn() }));
jest.mock("@/components/markdown/markdown-message", () => ({
  InlineMarkdownMessage: () => null,
}));

const capabilities: Capability[] = [
  { id: "slack", name: "Slack", description: "Slack", status: "available" },
  {
    id: "compaction",
    name: "Compaction",
    description: "Summarise old turns.",
    status: "available",
    tier: "system",
  },
  {
    id: "tool_call_repair",
    name: "Tool-call repair",
    description: "Repair calls.",
    status: "available",
    tier: "system",
    locked: true,
  },
];

function renderSection(onChange = jest.fn()) {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <AgentRuntimeSection
        capabilities={capabilities}
        selected={[{ ref: "slack", config: {} }]}
        harnessId="harness_1"
        readOnly={false}
        onChange={onChange}
      />
    </QueryClientProvider>,
  );
  return onChange;
}

describe("AgentRuntimeSection", () => {
  beforeEach(() => {
    (previewAgent as jest.Mock).mockResolvedValue({
      system_prompt: "",
      tools: [],
      harness_capabilities: [
        { ref: "compaction", config: {} },
        { ref: "tool_call_repair", config: {} },
      ],
    });
  });

  it("is collapsed until opened and lists only system capabilities", async () => {
    renderSection();
    expect(screen.queryByText("Compaction")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Advanced · Runtime/ }));
    expect(screen.getByText("Compaction")).toBeInTheDocument();
    expect(screen.queryByText("Slack")).not.toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "Tool-call repair" })).toBeDisabled();
  });

  it("switches an inherited capability off with the marker", async () => {
    const onChange = renderSection();
    fireEvent.click(screen.getByRole("button", { name: /Advanced · Runtime/ }));
    const toggle = screen.getByRole("switch", { name: "Compaction" });
    await waitFor(() => expect(toggle).toHaveAttribute("aria-checked", "true"));
    fireEvent.click(toggle);
    expect(onChange).toHaveBeenCalledWith([
      { ref: "slack", config: {} },
      { ref: "compaction", config: { enabled: false } },
    ]);
  });
});
