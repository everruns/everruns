import { act, render, screen } from "@testing-library/react";
import { Suspense, type ReactNode } from "react";
import AgentSetupPage from "@/app/(main)/agents/[agentId]/setup/page";

const mockUseAgent = jest.fn();
let mockTemplate = "pr-reviewer";

jest.mock("next/navigation", () => ({
  useSearchParams: () => new URLSearchParams({ template: mockTemplate }),
}));
jest.mock("@/hooks/use-agents", () => ({
  useAgent: (...args: unknown[]) => mockUseAgent(...args),
}));
jest.mock("@/hooks", () => ({ usePageTitle: () => undefined }));
jest.mock("@/components/agents/agent-template-setup", () => ({
  AgentTemplateSetup: () => <div>Legacy template setup</div>,
}));
jest.mock("@/components/agents/agent-package-setup", () => ({
  AgentPackageSetup: () => <div>Saved package setup</div>,
}));
jest.mock("@/components/layout", () => ({
  PageContainer: ({ children }: { children: ReactNode }) => <main>{children}</main>,
  PageMasthead: ({ title }: { title: ReactNode }) => <h1>{title}</h1>,
  BackLink: ({ children }: { children: ReactNode }) => <span>{children}</span>,
}));

async function renderPage() {
  const params = Promise.resolve({ agentId: "agent_test" });
  await act(async () => {
    render(
      <Suspense fallback={<div>Resolving route</div>}>
        <AgentSetupPage params={params} />
      </Suspense>,
    );
    await params;
  });
}

describe("agent setup URL compatibility", () => {
  beforeEach(() => {
    mockTemplate = "pr-reviewer";
    mockUseAgent.mockReturnValue({
      data: { name: "reviewer", tags: ["example:pr-reviewer"] },
      isLoading: false,
    });
  });

  it.each(["setup:pending", "setup:adopted"])(
    "resumes saved package setup for %s even with a legacy template query",
    async (tag) => {
      mockUseAgent.mockReturnValue({
        data: { name: "reviewer", tags: ["example:pr-reviewer", tag] },
        isLoading: false,
      });
      await renderPage();
      expect(screen.getByText("Saved package setup")).toBeInTheDocument();
      expect(screen.queryByText("Legacy template setup")).not.toBeInTheDocument();
    },
  );

  it("preserves the legacy wizard for agents created before package setup", async () => {
    await renderPage();
    expect(screen.getByText("Legacy template setup")).toBeInTheDocument();
  });

  it("waits for persisted agent state before choosing a legacy wizard", async () => {
    mockUseAgent.mockReturnValue({ data: undefined, isLoading: true });
    await renderPage();
    expect(screen.getByText("Loading…")).toBeInTheDocument();
    expect(screen.queryByText("Legacy template setup")).not.toBeInTheDocument();
  });

  it("opens package setup directly when there is no legacy query", async () => {
    mockTemplate = "";
    await renderPage();
    expect(screen.getByText("Saved package setup")).toBeInTheDocument();
  });
});
