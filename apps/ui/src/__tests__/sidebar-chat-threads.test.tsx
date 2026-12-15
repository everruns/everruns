import { fireEvent, render, screen, within } from "@testing-library/react";
import { SidebarChatThreads } from "@/components/layout/sidebar-chat-threads";
import { useChatThreads } from "@/hooks/use-chat-threads";
import { SIDEBAR_THREAD_LIMIT } from "@/lib/chat-threads";
import type { Session } from "@/lib/api/types";
import { LocaleProvider } from "@/providers/locale-provider";
import { ChatModeContext, type ChatModeState } from "@/components/chat-mode/chat-mode-context";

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

jest.mock("@/hooks/use-chat-threads", () => ({
  useChatThreads: jest.fn(),
}));

// The Platform Chat thread is ensured here (see the component's header); its
// own suite covers that behaviour.
jest.mock("@/hooks/use-platform-chat-thread", () => ({
  usePlatformChatThread: () => ({ thread: undefined, isLoading: false }),
}));

const mockUseChatThreads = jest.mocked(useChatThreads);

function thread(id: string, title: string): Session {
  return {
    id,
    organization_id: "org_1",
    harness_id: "harness_1",
    agent_id: "agent_1",
    owner_principal_id: "principal_1",
    title,
    tags: ["chat"],
    model_id: null,
    status: "idle",
    created_at: "2026-08-09T10:00:00Z",
    updated_at: "2026-08-09T10:00:00Z",
    started_at: null,
    finished_at: null,
  } as Session;
}

function setThreads(threads: Session[]) {
  mockUseChatThreads.mockReturnValue({ threads, isLoading: false, isRead: true, error: null });
}

describe("SidebarChatThreads", () => {
  beforeEach(() => jest.clearAllMocks());
  afterEach(() => localStorage.clear());

  it("localizes shortcut labels while preserving authored thread titles", () => {
    localStorage.setItem("everruns.ui-language", "uk");
    setThreads(
      Array.from({ length: SIDEBAR_THREAD_LIMIT + 1 }, (_, index) =>
        thread(`sess_${index}`, index === 0 ? "New subchat" : `Thread ${index}`),
      ),
    );

    render(
      <LocaleProvider>
        <SidebarChatThreads pathname="/chats/history" />
      </LocaleProvider>,
    );

    expect(screen.getByRole("link", { name: "Новий додатковий чат" })).toHaveAttribute(
      "title",
      "Новий додатковий чат",
    );
    expect(screen.getByRole("link", { name: "Усі чати" })).toHaveAttribute(
      "href",
      "/chats/history",
    );
    expect(screen.getByRole("link", { name: "New subchat" })).toHaveAttribute(
      "href",
      "/chats/sess_0",
    );
  });

  it("identifies side chats as a separate group and marks the selected conversation", () => {
    setThreads([thread("sess_a", "Alpha"), thread("sess_b", "Beta")]);

    render(<SidebarChatThreads pathname="/chats/sess_a" />);

    const sideChats = within(screen.getByRole("group", { name: "Side chats" }));
    expect(sideChats.getByText("Side chats")).toBeInTheDocument();
    expect(sideChats.getByRole("link", { name: "Alpha" })).toHaveAttribute("aria-current", "page");
    expect(sideChats.getByRole("link", { name: "Beta" })).not.toHaveAttribute("aria-current");
    expect(sideChats.getByRole("link", { name: "New side chat" })).toBeInTheDocument();
    expect(sideChats.getByText("Side chats").parentElement).toContainElement(
      sideChats.getByRole("link", { name: "New side chat" }),
    );
    expect(sideChats.queryByText("New side chat")).not.toBeInTheDocument();
  });

  it("caps the list and offers the way out to all chats", () => {
    setThreads(Array.from({ length: 6 }, (_, index) => thread(`sess_${index}`, `Thread ${index}`)));

    render(<SidebarChatThreads pathname="/chats/history" />);

    expect(screen.getByText("Thread 0")).toBeInTheDocument();
    expect(screen.getByText(`Thread ${SIDEBAR_THREAD_LIMIT - 1}`)).toBeInTheDocument();
    expect(screen.queryByText(`Thread ${SIDEBAR_THREAD_LIMIT}`)).not.toBeInTheDocument();
    expect(screen.getByRole("link", { name: "View all chats" })).toHaveAttribute(
      "href",
      "/chats/history",
    );
    expect(screen.getByRole("link", { name: "New side chat" })).toHaveAttribute(
      "href",
      "/chats/new",
    );
  });

  it.each([0, 1, 5])("hides All chats with %i side chats", (count) => {
    setThreads(
      Array.from({ length: count }, (_, index) => thread(`sess_${index}`, `Thread ${index}`)),
    );

    render(<SidebarChatThreads pathname="/chats/history" />);

    expect(screen.queryByRole("link", { name: "View all chats" })).not.toBeInTheDocument();
    expect(screen.getByRole("link", { name: "New side chat" })).toHaveAttribute(
      "href",
      "/chats/new",
    );
  });

  it("marks pinned threads", () => {
    mockUseChatThreads.mockReturnValue({
      threads: [{ ...thread("sess_pinned", "Pinned thread"), is_pinned: true }],
      isLoading: false,
      isRead: true,
      error: null,
    });

    render(<SidebarChatThreads pathname="/chats/history" />);

    expect(screen.getByLabelText("Pinned")).toBeInTheDocument();
  });

  it("holds the order steady while the pointer is inside the list", () => {
    const first = thread("sess_a", "Alpha");
    const second = thread("sess_b", "Beta");
    setThreads([first, second]);

    const { rerender, container } = render(<SidebarChatThreads pathname="/chats/history" />);
    const list = container.firstElementChild as HTMLElement;

    fireEvent.mouseEnter(list);
    // A turn lands on Beta and re-sorts the query result under the cursor.
    setThreads([second, first]);
    rerender(<SidebarChatThreads pathname="/chats/history" />);

    const titles = screen
      .getAllByRole("link")
      .filter((link) => link.getAttribute("href") !== "/chats/new")
      .map((link) => link.textContent);
    expect(titles.slice(0, 2)).toEqual(["Alpha", "Beta"]);

    fireEvent.mouseLeave(list);
    rerender(<SidebarChatThreads pathname="/chats/history" />);

    const reordered = screen
      .getAllByRole("link")
      .filter((link) => link.getAttribute("href") !== "/chats/new")
      .map((link) => link.textContent);
    expect(reordered.slice(0, 2)).toEqual(["Beta", "Alpha"]);
  });

  it("opens side chats and + full screen even when Chat floats or docks beside the page", () => {
    setThreads([thread("sess_a", "Alpha")]);
    const openBeside = jest.fn();
    const openNewChat = jest.fn();
    render(
      <ChatModeContext.Provider value={{ openBeside, openNewChat } as unknown as ChatModeState}>
        <SidebarChatThreads pathname="/agents" />
      </ChatModeContext.Provider>,
    );

    const side = screen.getByRole("link", { name: "Alpha" });
    const add = screen.getByRole("link", { name: "New side chat" });
    expect(side).toHaveAttribute("href", "/chats/sess_a");
    expect(add).toHaveAttribute("href", "/chats/new");
    // Clicks follow the links (not prevented) instead of opening the panel.
    expect(fireEvent.click(side)).toBe(true);
    expect(fireEvent.click(add)).toBe(true);
    expect(openBeside).not.toHaveBeenCalled();
    expect(openNewChat).not.toHaveBeenCalled();
  });

  it("renders nothing while the first load is in flight", () => {
    mockUseChatThreads.mockReturnValue({
      threads: [],
      isLoading: true,
      isRead: false,
      error: null,
    });

    const { container } = render(<SidebarChatThreads pathname="/chats/history" />);

    expect(container).toBeEmptyDOMElement();
  });
});
