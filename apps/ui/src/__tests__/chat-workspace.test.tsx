import { fireEvent, render, screen, within } from "@testing-library/react";
import { ChatWorkspace } from "@/components/chat/chat-workspace";
import { ChatWorkspaceContext } from "@/components/chat/chat-workspace-context";
import { RunCard } from "@/components/chat/run-card";
import type { Session, SessionTask } from "@/lib/api/types";
import type { PublishedAgentView } from "@everruns/generative-ui";

let mockPublishedView: PublishedAgentView | null = null;
const mockViewQuery = jest.fn();
jest.mock("@/hooks/use-agent-view-settings", () => ({
  useSessionAgentView: (session?: string, agent?: string) => {
    mockViewQuery(session, agent);
    return { view: session ? mockPublishedView : null, save: jest.fn() };
  },
}));
jest.mock("@/providers/feature-flags-provider", () => ({
  useOptionalFeatureFlags: () => ({ flags: {} }),
}));
jest.mock("@everruns/generative-ui", () => ({
  PublishedView: ({ view }: { view: PublishedAgentView }) => <h2>{view.title}</h2>,
}));
jest.mock("@/hooks/use-turn-work-report", () => ({
  useTurnWorkReport: () => null,
  useLiveWorkReport: () => null,
}));
jest.mock("@/components/chat/work-headline", () => ({
  WorkHeadline: ({ fallback }: { fallback: unknown }) => fallback,
}));

const mockTaskSubscription = jest.fn();
const INITIAL_TASKS = [
  {
    id: "task_owned",
    state: "awaiting_input",
    display_name: "Approve deployment",
    input_request: { prompt: "May I deploy?" },
    updated_at: "2026-10-03T00:00:00Z",
  },
  {
    id: "task_first",
    kind: "assignment",
    state: "succeeded",
    state_detail: "resolved",
    display_name: "Draft the plan",
    links: { child_session_id: "thread_child" },
    created_at: "2026-10-02T00:00:00Z",
    updated_at: "2026-10-02T00:00:00Z",
  },
  {
    id: "task_followup",
    kind: "assignment",
    state: "succeeded",
    display_name: "Fix the login bug",
    summary: "Opened the PR",
    links: { child_session_id: "thread_child" },
    created_at: "2026-10-03T00:00:00Z",
    updated_at: "2026-10-03T00:00:00Z",
  },
] as SessionTask[];
let mockTasks: SessionTask[] = INITIAL_TASKS;
let mockSessions: Record<string, Partial<Session>> = {};
let mockPath = "/chats";
let mockTaskId: string | null = null;
let mockMainChatError: Error | null = null;
let mockAgentReference: string | null = null;
const mockPush = jest.fn();
const mockReplace = jest.fn();
jest.mock("next/navigation", () => ({
  usePathname: () => mockPath,
  useSearchParams: () => ({
    get: (key: string) => (key === "view" ? mockAgentReference : mockTaskId),
  }),
  useRouter: () => ({ push: mockPush, replace: mockReplace }),
}));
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
jest.mock("@/hooks/use-platform-chat-thread", () => ({
  usePlatformChatThread: () => ({
    thread: mockMainChatError ? undefined : { id: "permanent", agent_id: "agent_platform" },
    error: mockMainChatError,
  }),
}));
jest.mock("@/hooks/use-agents", () => ({
  useAgent: (id: string | undefined) => ({ data: id ? { id: "agent_platform" } : undefined }),
}));
jest.mock("@/hooks/use-sessions", () => ({
  useSession: (id: string) => ({
    data: id
      ? { id, source: "chat", agent_id: "agent_platform", tags: ["chat"], ...mockSessions[id] }
      : undefined,
  }),
}));
jest.mock("@/hooks/use-session-tasks", () => ({
  useSessionTasks: (id: string) => (
    mockTaskSubscription(id),
    {
      data: mockTasks,
    }
  ),
}));
jest.mock("@/components/chat/chat-thread-view", () => ({
  ChatThreadView: ({
    threadId,
    leading,
    extraActions,
  }: {
    threadId: string;
    leading?: React.ReactNode;
    extraActions?: React.ReactNode;
  }) => (
    <article data-testid={`conversation-${threadId}`}>
      {leading}
      {threadId}
      {extraActions}
    </article>
  ),
}));
jest.mock("@/app/(main)/chats/new/new-chat-page-client", () => ({
  ChatDraft: ({
    threadMode,
    extraActions,
    onCreated,
  }: {
    threadMode?: boolean;
    extraActions?: React.ReactNode;
    onCreated?: (id: string) => void;
  }) => (
    <div>
      {threadMode ? "New thread draft" : "New side chat draft"}
      {extraActions}
      {onCreated && <button onClick={() => onCreated("side_new")}>Send first message</button>}
    </div>
  ),
}));
jest.mock("@/components/chat/chat-thread-work-detail", () => ({
  ChatThreadWorkDetail: ({ task }: { task: SessionTask }) => <div>Work detail: {task.id}</div>,
}));

beforeEach(() => {
  mockTasks = INITIAL_TASKS;
  mockSessions = {};
  mockTaskSubscription.mockClear();
  mockPath = "/chats";
  mockTaskId = null;
  mockMainChatError = null;
  mockAgentReference = null;
  mockPublishedView = null;
  mockViewQuery.mockClear();
  mockPush.mockClear();
  mockReplace.mockClear();
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: () => ({ matches: false, addEventListener: jest.fn(), removeEventListener: jest.fn() }),
  });
});

it("opens a side-chat draft and its conversation despite a failed Main chat lookup", () => {
  mockMainChatError = new Error("Session not found");
  mockPath = "/chats/new";
  const { rerender } = render(<ChatWorkspace />);
  expect(screen.getByText("New side chat draft")).toBeInTheDocument();

  mockPath = "/chats/side_new";
  rerender(<ChatWorkspace />);
  expect(screen.getByTestId("conversation-side_new")).toBeInTheDocument();
  expect(mockTaskSubscription).toHaveBeenCalledWith("side_new");
});

it("opens an Agent view reference and switches to the searchable threads section", async () => {
  mockAgentReference = "agent_01933b5a000070008000000000000001";
  mockPublishedView = {
    revision: 1,
    title: "Repository sweep",
    layout: { format: "html", source: "<p>Ready.</p>" },
    data: {},
    personal_layout: null,
    allow_personalization: false,
    updated_at: null,
  };
  mockTasks = [
    ...INITIAL_TASKS,
    ...Array.from({ length: 4 }, (_, index) => ({
      ...INITIAL_TASKS[0],
      id: "other_" + index,
      display_name: "Additional work " + index,
    })),
  ];
  render(<ChatWorkspace />);
  const panel = within(screen.getByRole("region", { name: "Conversation panel" }));
  expect(mockViewQuery).toHaveBeenCalledWith("permanent", mockAgentReference);
  expect(await panel.findByRole("heading", { name: "Repository sweep" })).toBeVisible();
  expect(panel.queryByRole("textbox", { name: "Search threads" })).not.toBeInTheDocument();
  fireEvent.click(panel.getByRole("button", { name: /^Threads$/ }));
  expect(panel.getByRole("textbox", { name: "Search threads" })).toBeVisible();
});
it("stacks Threads in the chat's place when the sidebar leaves too little room", () => {
  const matchMedia = jest.fn(() => ({
    matches: true,
    addEventListener: jest.fn(),
    removeEventListener: jest.fn(),
  }));
  Object.defineProperty(window, "matchMedia", { configurable: true, value: matchMedia });
  render(<ChatWorkspace />);
  fireEvent.click(screen.getByRole("button", { name: /^Threads/ }));
  expect(matchMedia).toHaveBeenCalledWith("(max-width: 1279px)");
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  expect(screen.getByRole("region", { name: "Threads" })).toHaveClass("flex-1");
  // The chat stays mounted under Threads so its draft survives.
  expect(screen.getByTestId("conversation-permanent").parentElement).toHaveClass("hidden");
  expect(screen.queryByRole("button", { name: "Expand thread panel" })).not.toBeInTheDocument();
  // ‹ goes up one level and names where it goes.
  fireEvent.click(screen.getByRole("button", { name: "Main chat" }));
  expect(screen.queryByRole("region", { name: "Threads" })).not.toBeInTheDocument();
  expect(screen.getByTestId("conversation-permanent").parentElement).not.toHaveClass("hidden");
});

it("lists the chat's threads on the right, grouped by what they need", () => {
  render(<ChatWorkspace />);
  expect(screen.getByTestId("conversation-permanent")).toBeInTheDocument();
  expect(screen.queryByRole("link", { name: "New side chat" })).not.toBeInTheDocument();
  expect(screen.queryByRole("region", { name: "Threads" })).not.toBeInTheDocument();
  // Needs you and Ready for review are open; the button counts them.
  const toggle = screen.getByRole("button", { name: /^Threads/ });
  expect(toggle).toHaveTextContent("Threads· 2");
  fireEvent.click(toggle);
  // The conversation column clips and the threads pane stacks above it, so a
  // thread row cannot paint across the transcript.
  expect(screen.getByTestId("conversation-permanent").parentElement).toHaveClass(
    "overflow-hidden",
    "isolate",
  );
  const panel = within(screen.getByRole("region", { name: "Threads" }));
  expect(screen.getByRole("region", { name: "Threads" })).toHaveClass(
    "overflow-hidden",
    "z-10",
    "bg-background",
  );
  expect(panel.getByText(/Needs you/)).toBeInTheDocument();
  expect(panel.getByText(/Ready for review/)).toBeInTheDocument();
  // A coordinator thread is one row, grouped by its latest assignment. It keeps
  // the name it started with; the current assignment leads the preview.
  const threadRow = panel.getByRole("button", { name: /Draft the plan/ });
  expect(threadRow).toHaveTextContent("Fix the login bug · Opened the PR");
  expect(panel.getAllByRole("button", { name: /Fix the login bug/ })).toHaveLength(1);
  // Other background work keeps its detail view.
  fireEvent.click(panel.getByRole("button", { name: /Approve deployment/ }));
  expect(mockPush).toHaveBeenCalledWith("/chats?task=task_owned");
});

it("opens a thread beside the chat in wide full screen, at its own address", () => {
  const { rerender } = render(<ChatWorkspace />);
  fireEvent.click(screen.getByRole("button", { name: /^Threads/ }));
  fireEvent.click(screen.getByRole("button", { name: /Draft the plan/ }));
  expect(mockPush).toHaveBeenLastCalledWith("/chats/permanent/threads/thread_child");

  mockPath = "/chats/permanent/threads/thread_child";
  rerender(<ChatWorkspace />);
  expect(screen.getByTestId("conversation-permanent")).toBeInTheDocument();
  expect(screen.getByTestId("conversation-thread_child")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Expand thread panel" }));
  expect(screen.getByTestId("conversation-permanent").parentElement).toHaveClass("hidden");
  // Up one level: the thread closes back to the Threads list of its chat.
  fireEvent.click(screen.getByRole("button", { name: "Back to threads" }));
  expect(mockPush).toHaveBeenLastCalledWith("/chats");
  mockPath = "/chats";
  rerender(<ChatWorkspace />);
  expect(screen.queryByTestId("conversation-thread_child")).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: /Draft the plan/ })).toBeInTheDocument();
});

it("opens a thread in Chat's place beside a page and leaves the page alone", () => {
  mockPath = "/agents/agent_1";
  const onOpenThreadChange = jest.fn();
  const { rerender } = render(
    <ChatWorkspace pageAware visible onOpenThreadChange={onOpenThreadChange} />,
  );
  fireEvent.click(screen.getByRole("button", { name: /^Threads/ }));
  fireEvent.click(screen.getByRole("button", { name: /Draft the plan/ }));
  expect(onOpenThreadChange).toHaveBeenLastCalledWith("thread_child");
  expect(mockPush).not.toHaveBeenCalled();

  rerender(
    <ChatWorkspace
      pageAware
      visible
      openThreadId="thread_child"
      onOpenThreadChange={onOpenThreadChange}
      picker={<button>Switch chat</button>}
      extraActions={<button>Full screen</button>}
    />,
  );
  const threadView = screen.getByTestId("conversation-thread_child");
  expect(screen.getByTestId("conversation-permanent").parentElement).toHaveClass("hidden");
  // A thread keeps the placement buttons but never shows the picker.
  expect(within(threadView).getByRole("button", { name: "Full screen" })).toBeInTheDocument();
  expect(within(threadView).queryByRole("button", { name: "Switch chat" })).not.toBeInTheDocument();
  fireEvent.click(within(threadView).getByRole("button", { name: "Back to threads" }));
  expect(onOpenThreadChange).toHaveBeenLastCalledWith(undefined);
  expect(mockPush).not.toHaveBeenCalled();
});

it("opens background work in Chat's place beside a page", () => {
  mockPath = "/agents/agent_1";
  render(<ChatWorkspace pageAware visible onOpenThreadChange={jest.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: /^Threads/ }));
  fireEvent.click(screen.getByRole("button", { name: /Approve deployment/ }));
  expect(screen.getByText("Work detail: task_owned")).toBeInTheDocument();
  expect(mockPush).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Back to threads" }));
  expect(screen.getByRole("button", { name: /Draft the plan/ })).toBeInTheDocument();
});

it("opens the panel by itself when the chat starts a new thread", () => {
  const { rerender } = render(<ChatWorkspace />);
  expect(screen.queryByRole("region", { name: "Threads" })).not.toBeInTheDocument();
  mockTasks = [
    ...INITIAL_TASKS,
    {
      id: "task_new",
      kind: "assignment",
      state: "running",
      display_name: "Research pricing",
      links: { child_session_id: "thread_new" },
      created_at: "2026-10-04T00:00:00Z",
      updated_at: "2026-10-04T00:00:00Z",
    } as SessionTask,
  ];
  rerender(<ChatWorkspace />);
  expect(screen.getByRole("region", { name: "Threads" })).toBeInTheDocument();
  expect(screen.getByText(/Working/)).toBeInTheDocument();
});

it("explains how threads start when the chat has none", () => {
  mockTasks = [];
  render(<ChatWorkspace />);
  expect(screen.queryByRole("link", { name: "New side chat" })).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: /^Threads$/ })).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: /^Threads/ }));
  expect(
    screen.getByText("No threads yet. Ask this chat for longer work and it starts one."),
  ).toBeInTheDocument();
});

it("replaces the main conversation when selecting a side chat", () => {
  const { rerender } = render(<ChatWorkspace />);
  mockPath = "/chats/side";
  rerender(<ChatWorkspace />);
  expect(screen.queryByTestId("conversation-permanent")).not.toBeInTheDocument();
  expect(screen.getByTestId("conversation-side")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: /^Threads/ }));
  fireEvent.click(screen.getByRole("button", { name: "Close threads" }));
  expect(mockPush).not.toHaveBeenCalled();
  expect(screen.queryByRole("link", { name: "New side chat" })).not.toBeInTheDocument();
});
it("opens a fresh draft as the only conversation", () => {
  mockPath = "/chats/new";
  render(<ChatWorkspace />);
  expect(screen.queryByTestId("conversation-permanent")).not.toBeInTheDocument();
  expect(screen.getByText("New side chat draft")).toBeInTheDocument();
});
it("opens only work from the permanent conversation snapshot", () => {
  mockTaskId = "task_owned";
  const { rerender } = render(<ChatWorkspace />);
  expect(screen.getByText("Work detail: task_owned")).toBeInTheDocument();
  mockTaskId = "task_other_user";
  rerender(<ChatWorkspace />);
  expect(screen.queryByText("Work detail: task_owned")).not.toBeInTheDocument();
  expect(screen.getByText("This work is no longer available in your Chat.")).toBeInTheDocument();
});

it("scopes threads to the selected side chat rather than Main chat", () => {
  mockPath = "/chats/side";
  render(<ChatWorkspace />);
  expect(mockTaskSubscription).toHaveBeenLastCalledWith("side");
  fireEvent.click(screen.getByRole("button", { name: /^Threads/ }));
  fireEvent.click(screen.getByRole("button", { name: /Approve deployment/ }));
  expect(mockPush).toHaveBeenCalledWith("/chats/side?task=task_owned");
});
it("moves a thread's old address inside the chat that started it", () => {
  mockPath = "/chats/worker";
  mockSessions.worker = { parent_session_id: "side", agent_id: "agent_worker" };
  const onActiveChatChange = jest.fn();
  render(<ChatWorkspace onActiveChatChange={onActiveChatChange} />);
  expect(mockReplace).toHaveBeenCalledWith("/chats/side/threads/worker");
  expect(mockTaskSubscription).toHaveBeenLastCalledWith("side");
  expect(onActiveChatChange).not.toHaveBeenCalled();
  expect(screen.queryByTestId("conversation-worker")).not.toBeInTheDocument();
});
it("does not turn arbitrary parent sessions into a Chat workspace", () => {
  mockPath = "/chats/worker";
  mockSessions.worker = { parent_session_id: "unrelated", agent_id: "agent_worker" };
  mockSessions.unrelated = { source: "playground", tags: [], agent_id: "agent_worker" };
  render(<ChatWorkspace />);
  expect(mockTaskSubscription).toHaveBeenLastCalledWith(undefined);
});
it("closes stacked Threads when page-side Chat is hidden", () => {
  mockPath = "/agents/agent_1";
  const { rerender } = render(<ChatWorkspace pageAware visible />);
  fireEvent.click(screen.getByRole("button", { name: /^Threads/ }));
  expect(screen.getByRole("region", { name: "Threads" })).toBeInTheDocument();
  rerender(<ChatWorkspace pageAware visible={false} />);
  expect(screen.queryByRole("region", { name: "Threads" })).not.toBeInTheDocument();
});

it("shows a new side chat draft beside the page with the pane's header actions", () => {
  mockPath = "/agents/agent_1";
  const onNewChatCreated = jest.fn();
  render(
    <ChatWorkspace
      pageAware
      activeChatId="side_1"
      newChat={1}
      onNewChatCreated={onNewChatCreated}
      extraActions={<button>Hide chat</button>}
    />,
  );
  expect(screen.getByText("New side chat draft")).toBeInTheDocument();
  expect(screen.queryByTestId("conversation-side_1")).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Hide chat" })).toBeInTheDocument();
  // An unsent draft has no threads yet.
  expect(screen.queryByRole("button", { name: /^Threads/ })).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Send first message" }));
  expect(onNewChatCreated).toHaveBeenCalledWith("side_new");
  expect(mockPush).not.toHaveBeenCalled();
});

describe("RunCard", () => {
  const runCardTask = {
    id: "task_one",
    session_id: "session_main",
    display_name: "Work",
    kind: "external_agent",
    state: "running",
  } as SessionTask;

  it("opens the chat's work in its Threads panel", () => {
    const openTask = jest.fn();
    render(
      <ChatWorkspaceContext.Provider value={{ sessionId: "session_main", openTask }}>
        <RunCard run={{ task: runCardTask, subagentCount: 0 }} now={0} />
      </ChatWorkspaceContext.Provider>,
    );
    fireEvent.click(screen.getByRole("button", { name: "View thread" }));
    expect(openTask).toHaveBeenCalledWith(runCardTask);
  });

  it("keeps recording navigation outside the adopted permanent conversation", () => {
    render(
      <ChatWorkspaceContext.Provider value={{ sessionId: "session_other", openTask: jest.fn() }}>
        <RunCard run={{ task: runCardTask, subagentCount: 0 }} now={0} />
      </ChatWorkspaceContext.Provider>,
    );
    expect(screen.getByRole("link", { name: "Open session" })).toHaveAttribute(
      "href",
      "/sessions/session_main/resources",
    );
    expect(screen.queryByRole("button", { name: "View thread" })).not.toBeInTheDocument();
  });
});
