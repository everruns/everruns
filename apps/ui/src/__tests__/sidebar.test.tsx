import { render, screen, fireEvent, waitFor, within } from "@testing-library/react";
import { Sidebar } from "@/components/layout/sidebar";
import type { SidebarConfig, NavigationSection } from "@/components/layout/sidebar";
import { DropdownMenuItem } from "@/components/ui/dropdown-menu";
import { Settings, Zap } from "lucide-react";
import { ChatModeContext, type ChatModeState } from "@/components/chat-mode/chat-mode-context";

jest.mock("next/link", () => ({
  __esModule: true,
  useLinkStatus: () => ({ pending: mockNavigationPending }),
  default: ({
    children,
    prefetch,
    ...props
  }: React.AnchorHTMLAttributes<HTMLAnchorElement> & {
    prefetch?: boolean;
  }) => (
    <a {...props} data-prefetch={prefetch === undefined ? undefined : String(prefetch)}>
      {children}
    </a>
  ),
}));

let mockNavigationPending = false;

// Mock next/navigation
const mockPathname = jest.fn();
const mockPush = jest.fn();
const mockPrefetch = jest.fn();
jest.mock("next/navigation", () => ({
  usePathname: () => mockPathname(),
  useRouter: () => ({
    push: mockPush,
    prefetch: mockPrefetch,
    replace: jest.fn(),
    back: jest.fn(),
  }),
}));

// Mock next/image
jest.mock("next/image", () => ({
  __esModule: true,
  default: (props: { src: string; alt: string; width: number; height: number }) => (
    // eslint-disable-next-line nextjs/no-img-element
    <img src={props.src} alt={props.alt} width={props.width} height={props.height} />
  ),
}));

// Mock auth provider
const mockUseAuth = jest.fn();
jest.mock("@/providers/auth-provider", () => ({
  useAuth: () => mockUseAuth(),
}));

// Mock org provider
const mockSetCurrentOrg = jest.fn();
jest.mock("@/providers/org-provider", () => ({
  useOrg: () => ({
    currentOrg: { public_id: "org-123", name: "Test Org" },
    organizations: [{ public_id: "org-123", name: "Test Org" }],
    isLoading: false,
    setCurrentOrg: mockSetCurrentOrg,
  }),
}));

// Mock organizations hooks
const mockMutateAsync = jest.fn();
jest.mock("@/hooks/use-organizations", () => ({
  useCreateOrganization: () => ({
    mutateAsync: mockMutateAsync,
    isPending: false,
    isError: false,
    error: null,
  }),
}));

let mockApplicationLaunchers: { id: string; name: string; url: string }[] = [];
jest.mock("@/hooks/use-applications", () => ({
  useApplicationLaunchers: () => ({ data: mockApplicationLaunchers }),
}));
beforeEach(() => {
  mockApplicationLaunchers = [];
});

jest.mock("@/components/layout/mcp-connect-button", () => ({
  McpConnectButton: () => <button type="button" aria-label="Connect your coding agent" />,
  McpConnectDialog: ({ open }: { open: boolean }) =>
    open ? (
      <div role="dialog" aria-label="MCP connection details">
        MCP connection details
      </div>
    ) : null,
  McpConnectMenuItem: ({ onSelect }: { onSelect: () => void }) => (
    <button role="menuitem" onClick={onSelect}>
      Connect your coding agent
    </button>
  ),
}));

// Mock the live thread list: it queries sessions, which this suite does not stub.
const mockThreads = jest.fn<{ id: string; title: string }[], []>(() => []);
jest.mock("@/components/layout/sidebar-chat-threads", () => ({
  SidebarChatThreads: () => (
    <div data-testid="sidebar-chat-threads">
      {mockThreads().map((thread) => (
        <a key={thread.id} href={`/chats/${thread.id}`}>
          {thread.title}
        </a>
      ))}
    </div>
  ),
}));

let mockAttentionItems: unknown[] = [];
let mockAttentionError: Error | null = null;
const setLayout = jest.fn();
jest.mock("@/hooks/use-layout-preference", () => ({
  ...jest.requireActual("@/hooks/use-layout-preference"),
  useLayoutPreference: () => ({ layout: "chat_first", ready: true, setLayout, saving: false }),
  useClassicChatPreference: () => ({
    classicChat: "full_screen",
    ready: true,
    setClassicChat: jest.fn(),
    saving: false,
  }),
}));

jest.mock("@/components/home/use-home-attention", () => ({
  useHomeAttention: () => {
    if (mockAttentionError) throw mockAttentionError;
    return { items: mockAttentionItems };
  },
}));

jest.mock("@/components/layout/notification-bell", () => ({
  NotificationBell: () => <button type="button" aria-label="Notifications" />,
  NotificationIndicator: () => <span aria-label="Unread notifications" />,
  NotificationMenuSub: () => <div>Notifications</div>,
}));

// Mock feature flags provider
const mockFeatureFlags = {
  evals: true,
  extractions: true,
  skills: true,
  voice: true,
  observers: true,
  public_chat: true,
};
jest.mock("@/providers/feature-flags-provider", () => ({
  useFeatureFlags: () => mockFeatureFlags,
  useFeatureFlag: (flag: string) => mockFeatureFlags[flag as keyof typeof mockFeatureFlags],
}));

/// Mock LLM providers hook (default: providers configured, no warning)
const mockUseProviders = jest.fn(() => ({
  data: [{ id: "provider-1", name: "Test Provider" }],
  isLoading: false,
  isError: false,
}));
jest.mock("@/hooks/use-providers", () => ({
  useProviders: () => mockUseProviders(),
}));

const mockUsePolicies = jest.fn(() => ({
  data: { policies: { "durable.view": true } },
  // Annotate the return as boolean so it matches the real usePolicies().can
  // signature; without it, TS 5.5+ infers a `policyId is "durable.view"`
  // predicate from the comparison, which then rejects plain boolean mocks.
  can: (policyId: string): boolean => policyId === "durable.view",
}));
jest.mock("@/hooks/use-policies", () => ({
  usePolicies: () => mockUsePolicies(),
}));

describe("Sidebar", () => {
  beforeEach(() => {
    mockNavigationPending = false;
    mockPathname.mockReturnValue("/dashboard");
    Object.assign(mockFeatureFlags, {
      evals: true,
      extractions: true,
      skills: true,
      voice: true,
      observers: true,
      public_chat: true,
    });
    mockPush.mockClear();
    mockPrefetch.mockClear();
    mockThreads.mockReturnValue([]);
    mockUsePolicies.mockReturnValue({
      data: { policies: { "durable.view": true } },
      can: (policyId: string) => policyId === "durable.view",
    });
    mockUseAuth.mockReturnValue({
      user: null,
      requiresAuth: false,
      isAuthenticated: true,
      config: { mode: "none" },
      isLoading: false,
      logout: jest.fn(),
      logoutPending: false,
      createOrganization: undefined,
    });
  });

  it.each([
    ["Blocks", "Harnesses", "/harnesses"],
    ["Observability", "Sessions", "/sessions/session-1/trace"],
  ])("starts %s closed on its own routes and lets the user toggle it", (label, item, path) => {
    mockPathname.mockReturnValue(path);
    render(<Sidebar />);
    const toggle = screen.getByRole("button", { name: label });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("link", { name: item })).not.toBeInTheDocument();
    expect(document.getElementById(toggle.getAttribute("aria-controls")!)).toBeInTheDocument();
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("link", { name: item })).toHaveAttribute("aria-current", "page");
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("link", { name: item })).not.toBeInTheDocument();
    for (const name of ["Agents", "Applications", "Playground"]) {
      expect(screen.getByRole("link", { name })).toBeInTheDocument();
    }
  });

  it("lists side chats under Main chat for every organization", () => {
    mockThreads.mockReturnValue([{ id: "side_1", title: "Side conversation" }]);
    render(<Sidebar />);
    expect(screen.getByRole("link", { name: "Main chat" })).toHaveAttribute("href", "/chats");
    expect(screen.getByTestId("sidebar-chat-threads")).toBeInTheDocument();
    expect(screen.getByText("Side conversation")).toBeInTheDocument();
  });

  it("opens full-screen Main chat even when Chat floats or docks beside the page", () => {
    const openBeside = jest.fn();
    render(
      <ChatModeContext.Provider value={{ openBeside } as unknown as ChatModeState}>
        <Sidebar />
      </ChatModeContext.Provider>,
    );
    const link = screen.getByRole("link", { name: /Main chat/ });
    expect(link).toHaveAttribute("href", "/chats");
    // The click follows the link (not prevented) instead of opening the panel.
    expect(fireEvent.click(link)).toBe(true);
    expect(openBeside).not.toHaveBeenCalled();
  });

  it("opens admitted published Applications without management permission", () => {
    mockApplicationLaunchers = [
      { id: "application_1", name: "Content Studio", url: "https://studio.work.example.com" },
    ];
    render(<Sidebar />);
    const launchers = screen.getByRole("navigation", { name: "Published applications" });
    const link = within(launchers).getByRole("link", { name: "Content Studio" });
    expect(link).toHaveAttribute("href", "https://studio.work.example.com");
    expect(link).toHaveAttribute("target", "_blank");
    expect(link).toHaveAttribute("rel", "noreferrer");
  });

  it("omits the published Applications section when no launchers are admitted", () => {
    render(<Sidebar />);
    expect(
      screen.queryByRole("navigation", { name: "Published applications" }),
    ).not.toBeInTheDocument();
  });

  it.each([true, false])("gates Extractions on model management permission: %s", (allowed) => {
    mockUsePolicies.mockReturnValue({
      data: { policies: { "durable.view": true } },
      can: (policyId: string) => policyId === "model.manage" && allowed,
    });
    render(<Sidebar />);
    const link = screen.queryByRole("link", { name: "Extractions" });
    if (allowed) expect(link).toHaveAttribute("href", "/extractions");
    else expect(link).not.toBeInTheDocument();
  });

  it("hides Extractions until the organization adopts it", () => {
    mockFeatureFlags.extractions = false;
    mockUsePolicies.mockReturnValue({
      data: { policies: { "durable.view": true } },
      can: (policyId: string) => policyId === "model.manage",
    });
    render(<Sidebar />);
    expect(screen.queryByRole("link", { name: "Extractions" })).not.toBeInTheDocument();
  });

  it("keeps search row focused on search only", () => {
    render(<Sidebar />);

    const brandRow = screen.getByAltText("Everruns").closest("a")?.parentElement;
    const searchRow = screen.getByRole("search", { name: "Sidebar search" });

    expect(brandRow).not.toBeNull();
    expect(within(searchRow).getByRole("button", { name: /search/i })).toBeInTheDocument();
    expect(within(brandRow!).queryByLabelText("Connect your coding agent")).not.toBeInTheDocument();
    expect(within(brandRow!).queryByLabelText("Notifications")).not.toBeInTheDocument();
    expect(within(searchRow).queryByLabelText("Connect your coding agent")).not.toBeInTheDocument();
    expect(within(searchRow).queryByLabelText("Notifications")).not.toBeInTheDocument();
  });

  it("renders notifications as an account-row indicator and MCP in the profile menu", () => {
    mockUseAuth.mockReturnValue({
      user: { name: "Test User", email: "test@example.com", avatar_url: null },
      requiresAuth: true,
      isAuthenticated: true,
      config: { mode: "password" },
      isLoading: false,
      logout: jest.fn(),
      logoutPending: false,
      createOrganization: undefined,
    });

    render(<Sidebar />);

    const footer = screen.getByRole("contentinfo", { name: "Sidebar footer" });
    expect(within(footer).getByRole("button", { name: /test user/i })).toBeInTheDocument();
    expect(within(footer).getByLabelText("Unread notifications")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /test user/i }));
    expect(screen.getByText("Notifications")).toBeInTheDocument();
    expect(screen.getByText("Connect your coding agent")).toBeInTheDocument();
  });

  it("renders a local identity menu with applicable actions in no-auth mode", async () => {
    mockUseAuth.mockReturnValue({
      user: { name: "Anonymous", email: "anonymous@local", avatar_url: null },
      requiresAuth: false,
      isAuthenticated: true,
      config: { mode: "none" },
      isLoading: false,
      logout: jest.fn(),
      logoutPending: false,
      createOrganization: undefined,
    });

    render(<Sidebar />);

    const footer = screen.getByRole("contentinfo", { name: "Sidebar footer" });
    const trigger = within(footer).getByRole("button", { name: /anonymous/i });
    expect(trigger).toHaveTextContent("Local user");

    fireEvent.click(trigger);
    expect(screen.getByRole("menuitem", { name: "Account" })).toBeInTheDocument();
    expect(screen.getByRole("menuitem", { name: "Changelog" })).toHaveAttribute(
      "href",
      "https://everruns.com/docs/changelog/",
    );
    expect(screen.getByRole("menuitem", { name: "Connect your coding agent" })).toBeInTheDocument();
    expect(
      screen.queryByRole("menuitem", { name: /personal access tokens/i }),
    ).not.toBeInTheDocument();
    expect(screen.queryByRole("menuitem", { name: /sign out/i })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("menuitem", { name: "Connect your coding agent" }));
    expect(
      await screen.findByRole("dialog", { name: /mcp connection details/i }),
    ).toBeInTheDocument();
  });

  it("preserves authentication-only actions in authenticated mode", () => {
    mockUseAuth.mockReturnValue({
      user: { name: "Test User", email: "test@example.com", avatar_url: null },
      requiresAuth: true,
      isAuthenticated: true,
      config: { mode: "password" },
      isLoading: false,
      logout: jest.fn(),
      logoutPending: false,
      createOrganization: undefined,
    });

    render(<Sidebar />);
    fireEvent.click(screen.getByRole("button", { name: /test user/i }));

    expect(screen.getByRole("menuitem", { name: /personal access tokens/i })).toBeInTheDocument();
    expect(screen.getByRole("menuitem", { name: /sign out/i })).toBeInTheDocument();
    expect(screen.getByRole("menuitem", { name: "Connect your coding agent" })).toBeInTheDocument();
  });

  it("renders only the version when no current user is available", () => {
    render(<Sidebar />);

    const footer = screen.getByRole("contentinfo", { name: "Sidebar footer" });
    expect(within(footer).getByText(/^Everruns v\d+\.\d+\.\d+$/)).toBeInTheDocument();
    expect(within(footer).queryByRole("button")).not.toBeInTheDocument();
  });

  it("routes the Account menu item to /settings/profile", () => {
    mockUseAuth.mockReturnValue({
      user: { name: "Test User", email: "test@example.com", avatar_url: null },
      requiresAuth: true,
      isAuthenticated: true,
      config: { mode: "password" },
      isLoading: false,
      logout: jest.fn(),
      logoutPending: false,
      createOrganization: undefined,
    });

    render(<Sidebar />);

    fireEvent.click(screen.getByRole("button", { name: /test user/i }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Account" }));

    expect(mockPush).toHaveBeenCalledWith("/settings/profile");
  });

  it("opens the public docs from the Documentation menu item", () => {
    mockUseAuth.mockReturnValue({
      user: { name: "Test User", email: "test@example.com", avatar_url: null },
      requiresAuth: true,
      isAuthenticated: true,
      config: { mode: "password" },
      isLoading: false,
      logout: jest.fn(),
      logoutPending: false,
      createOrganization: undefined,
    });
    const open = jest.spyOn(window, "open").mockImplementation(() => null);

    render(<Sidebar />);

    fireEvent.click(screen.getByRole("button", { name: /test user/i }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Documentation" }));

    expect(open).toHaveBeenCalledWith("https://everruns.com/docs", "_blank", "noopener,noreferrer");
    open.mockRestore();
  });

  it("links the Changelog menu item to the public changelog", () => {
    mockUseAuth.mockReturnValue({
      user: { name: "Test User", email: "test@example.com", avatar_url: null },
      requiresAuth: true,
      isAuthenticated: true,
      config: { mode: "password" },
      isLoading: false,
      logout: jest.fn(),
      logoutPending: false,
      createOrganization: undefined,
    });

    render(<Sidebar />);

    fireEvent.click(screen.getByRole("button", { name: /test user/i }));
    const changelog = screen.getByRole("menuitem", { name: "Changelog" });

    expect(changelog).toHaveAttribute("href", "https://everruns.com/docs/changelog/");
    expect(changelog).toHaveAttribute("target", "_blank");
    expect(changelog).toHaveAttribute("rel", "noopener noreferrer");
  });

  it("hides opt-in feature navigation when its flags are disabled", () => {
    Object.assign(mockFeatureFlags, {
      evals: false,
      skills: false,
      observers: false,
    });

    render(<Sidebar />);

    expect(screen.queryByText("Evals")).not.toBeInTheDocument();
    expect(screen.queryByText("Skills")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Blocks" }));
    expect(screen.queryByText("Skills")).not.toBeInTheDocument();
    // Memory needs no flag since memory v2.
    expect(screen.getByRole("link", { name: "Memory" })).toHaveAttribute("href", "/memory");
    expect(screen.getByRole("link", { name: "Knowledge" })).toHaveAttribute("href", "/knowledge");
    expect(screen.queryByText("Quality")).not.toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Approvals" })).not.toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Main chat" })).toHaveAttribute("href", "/chats");
  });

  it.each(["/chats", "/chats/new", "/chats/history", "/sessions"])(
    "keeps permanent Chat a distinct entry on %s",
    (pathname) => {
      mockPathname.mockReturnValue(pathname);
      render(<Sidebar />);

      const chat = screen.getByRole("link", { name: "Main chat" });
      const agents = screen.getByRole("link", { name: "Agents" });
      expect(chat).toHaveAttribute("href", "/chats");
      // Chat shares the row inset with every other item. Its hover rail
      // matches too, except while it is the current page.
      expect(chat.className).toContain("px-3");
      expect(chat.className).not.toContain("mx-2.5");
      if (pathname === "/chats") {
        expect(chat).toHaveAttribute("aria-current", "page");
        expect(chat).toHaveClass("border-l-primary");
        expect(chat).toHaveClass("bg-primary/5");
      } else {
        expect(chat).not.toHaveAttribute("aria-current");
        expect(chat).not.toHaveClass("border-l-primary");
        expect(chat.className).toContain("hover:bg-card/80");
        expect(agents.className).toContain("hover:bg-card/80");
      }
    },
  );

  it("snaps the active item instead of transitioning it after the page commits", () => {
    mockPathname.mockReturnValue("/harnesses");
    render(<Sidebar />);

    fireEvent.click(screen.getByRole("button", { name: "Blocks" }));
    fireEvent.click(screen.getByRole("button", { name: "Observability" }));
    const harnesses = screen.getByRole("link", { name: "Harnesses" });
    const sessions = screen.getByRole("link", { name: "Sessions" });
    expect(harnesses.className).not.toMatch(/transition/);
    expect(sessions.className).not.toMatch(/transition/);
    expect(harnesses.className).toContain("border-l-primary");
    expect(sessions.className).not.toContain("border-l-primary");
  });

  it("shows navigation feedback while keeping the current route selected", () => {
    mockNavigationPending = true;
    mockPathname.mockReturnValue("/agents");
    render(<Sidebar />);

    expect(screen.getAllByRole("status")[0]).toHaveTextContent("Loading page");
    expect(screen.getByRole("link", { name: /^Agents/ })).toHaveAttribute("aria-current", "page");
    fireEvent.click(screen.getByRole("button", { name: "Blocks" }));
    expect(screen.getByRole("link", { name: /^Harnesses/ })).not.toHaveAttribute("aria-current");
  });

  it("does not show navigation feedback when links are idle", () => {
    render(<Sidebar />);

    expect(screen.queryByText("Loading page")).not.toBeInTheDocument();
  });

  it("disables automatic viewport prefetch for every sidebar navigation link", () => {
    render(<Sidebar />);

    expect(screen.getByAltText("Everruns").closest("a")).toHaveAttribute("data-prefetch", "false");
    const navigation = screen.getByRole("navigation");
    const links = within(navigation).getAllByRole("link");
    for (const link of links) {
      expect(link).toHaveAttribute("data-prefetch", "false");
    }
  });

  it("prefetches only the intended link on hover or keyboard focus", () => {
    render(<Sidebar />);

    fireEvent.click(screen.getByRole("button", { name: "Observability" }));
    fireEvent.mouseEnter(screen.getByRole("link", { name: "Sessions" }));
    expect(mockPrefetch).toHaveBeenCalledTimes(1);
    expect(mockPrefetch).toHaveBeenLastCalledWith("/sessions");

    fireEvent.focus(screen.getByRole("link", { name: "Agents" }));
    expect(mockPrefetch).toHaveBeenCalledTimes(2);
    expect(mockPrefetch).toHaveBeenLastCalledWith("/agents");
  });

  it("preserves Settings no-prefetch behavior on hover and focus", () => {
    render(<Sidebar />);

    const settingsLink = screen.getByRole("link", { name: "Settings" });
    fireEvent.mouseEnter(settingsLink);
    fireEvent.focus(settingsLink);

    expect(mockPrefetch).not.toHaveBeenCalled();
  });

  it("highlights the active navigation item", () => {
    mockPathname.mockReturnValue("/agents");
    render(<Sidebar />);

    const agentsLink = screen.getByRole("link", { name: /agents/i });
    expect(agentsLink).toHaveClass("border-l-primary");
    expect(agentsLink).toHaveClass("bg-primary/5");
  });

  it("highlights navigation for nested routes", () => {
    mockPathname.mockReturnValue("/agents/123/sessions/456");
    render(<Sidebar />);

    const agentsLink = screen.getByRole("link", { name: /agents/i });
    expect(agentsLink).toHaveClass("border-l-primary");
    expect(agentsLink).toHaveClass("bg-primary/5");
  });

  it.each([
    "/settings/organization",
    "/settings/members",
    "/settings/features",
    "/settings/profile",
    "/settings/user-profile",
    "/settings/connections",
    "/settings/mcp-servers",
    "/settings/ai-clients",
    "/settings/personal-access-tokens",
  ])("keeps Settings active on %s", (pathname) => {
    mockPathname.mockReturnValue(pathname);
    render(<Sidebar />);

    expect(screen.getByRole("link", { name: "Settings" })).toHaveClass("border-l-primary");
  });

  // Duplicate of "renders only the version when no current user is available"
  // removed here (same default render, same version-text assertion).

  // Pure-styling and hardcoded-count change-detectors removed (compact-shell
  // utility classes, exact nav-item count, nav overflow classes): they broke on
  // cosmetic refactors while asserting no behavior. Active-state/routing tests
  // that verify *which* item is highlighted are kept below.

  it("links Sandboxes as one Blocks entry", () => {
    mockPathname.mockReturnValue("/sandboxes/templates/template-1");
    render(<Sidebar />);
    fireEvent.click(screen.getByRole("button", { name: "Blocks" }));
    expect(screen.getByRole("link", { name: "Sandboxes" })).toHaveAttribute("href", "/sandboxes");
    expect(screen.queryByRole("link", { name: "Fleet" })).not.toBeInTheDocument();
  });

  it("hangs the side chats directly under Main chat, then Overview with no group header", () => {
    mockThreads.mockReturnValue([{ id: "sess_1", title: "Standup" }]);

    render(<Sidebar />);

    const navigation = screen.getByRole("navigation");
    const links = within(navigation).getAllByRole("link");
    expect(links[0]).toHaveAttribute("href", "/chats");
    expect(links[1]).toHaveAttribute("href", "/chats/sess_1");
    expect(links[2]).toHaveAttribute("href", "/home");
    expect(links[2]).toHaveTextContent("Overview");
  });

  it("shows how many Overview items need attention, and nothing at zero", () => {
    const { unmount } = render(<Sidebar />);
    expect(screen.queryByLabelText(/need attention/)).not.toBeInTheDocument();
    unmount();

    mockAttentionItems = [{ id: "a" }, { id: "b" }];
    render(<Sidebar />);
    expect(screen.getByLabelText("2 need attention")).toHaveTextContent("2");
    mockAttentionItems = [];
  });

  it("drops the Overview count rather than the sidebar when its data is malformed", () => {
    mockAttentionError = new TypeError("examples.filter is not a function");
    const consoleError = jest.spyOn(console, "error").mockImplementation(() => {});
    try {
      render(<Sidebar />);
      expect(screen.getByRole("link", { name: /Overview/ })).toHaveAttribute("href", "/home");
      expect(screen.queryByLabelText(/need attention/)).not.toBeInTheDocument();
    } finally {
      mockAttentionError = null;
      consoleError.mockRestore();
    }
  });

  it("hides System navigation items by default (collapsed)", () => {
    render(<Sidebar />);

    fireEvent.click(screen.getByRole("button", { name: "Observability" }));
    expect(screen.getByRole("link", { name: "Monitoring" })).toHaveAttribute("href", "/monitoring");
    expect(document.querySelector('a[href="/durable"]')).not.toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Health" })).not.toBeInTheDocument();
    expect(screen.queryByText("Workers")).not.toBeInTheDocument();
    expect(screen.queryByText("Workflows")).not.toBeInTheDocument();
    expect(screen.queryByText("Schedules")).not.toBeInTheDocument();
  });

  it("shows System navigation items when expanded, Health first", () => {
    render(<Sidebar />);

    const toggle = screen.getByRole("button", { name: /^system$/i });
    fireEvent.click(toggle);
    fireEvent.click(screen.getByRole("button", { name: "Observability" }));

    expect(screen.getByRole("link", { name: "Health" })).toHaveAttribute("href", "/system/health");
    expect(
      screen.getAllByRole("link", { name: "Monitoring" }).map((link) => link.getAttribute("href")),
    ).toEqual(["/monitoring", "/durable"]);
    expect(screen.getByText("Workers")).toBeInTheDocument();
    expect(screen.getByText("Workflows")).toBeInTheDocument();
    expect(screen.getByText("Schedules")).toBeInTheDocument();
  });

  it("collapses the System section again on second click", () => {
    render(<Sidebar />);

    const toggle = screen.getByRole("button", { name: /^system$/i });
    fireEvent.click(toggle);
    expect(screen.getByText("Workers")).toBeInTheDocument();

    fireEvent.click(toggle);
    expect(screen.queryByText("Workers")).not.toBeInTheDocument();
  });

  it("highlights durable navigation for nested routes", () => {
    mockPathname.mockReturnValue("/durable/workers");
    render(<Sidebar />);

    fireEvent.click(screen.getByRole("button", { name: "System" }));
    const workersLink = screen.getByRole("link", { name: /workers/i });
    expect(workersLink).toHaveClass("border-l-primary");
    expect(workersLink).toHaveClass("bg-primary/5");
  });

  it("hides System when durable policy is denied", () => {
    mockUsePolicies.mockReturnValue({
      data: { policies: { "durable.view": false } },
      can: () => false,
    });

    render(<Sidebar />);

    expect(screen.queryByRole("button", { name: /^system$/i })).not.toBeInTheDocument();
  });
});

describe("Sidebar with config", () => {
  beforeEach(() => {
    mockPathname.mockReturnValue("/dashboard");
    mockPush.mockClear();
  });

  it("replaces navigation when config.navigation is provided", () => {
    const customNav: NavigationSection[] = [
      {
        label: "Custom",
        items: [{ name: "Custom Page", href: "/custom", icon: Settings }],
      },
    ];

    render(<Sidebar config={{ navigation: customNav }} />);

    expect(screen.getByText("Custom")).toBeInTheDocument();
    expect(screen.getByText("Custom Page")).toBeInTheDocument();
    // Default items should not appear
    expect(screen.queryByText("Build")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^system$/i })).not.toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Custom Page" })).toHaveAttribute(
      "data-prefetch",
      "false",
    );
  });

  it("appends extraSections after default navigation", () => {
    const extra: NavigationSection[] = [
      {
        label: "Billing",
        items: [{ name: "Usage", href: "/billing/usage", icon: Zap }],
      },
    ];

    render(<Sidebar config={{ extraSections: extra }} />);

    // Default items still present
    fireEvent.click(screen.getByRole("button", { name: "Observability" }));
    expect(screen.getByText("Sessions")).toBeInTheDocument();
    expect(screen.getByText("Build")).toBeInTheDocument();
    // Extra section appended
    expect(screen.getByText("Billing")).toBeInTheDocument();
    expect(screen.getByText("Usage")).toBeInTheDocument();
  });

  it("appends extraSections after custom navigation when both provided", () => {
    const customNav: NavigationSection[] = [
      { items: [{ name: "Home", href: "/home", icon: Settings }] },
    ];
    const extra: NavigationSection[] = [
      {
        label: "Extra",
        items: [{ name: "Extra Item", href: "/extra", icon: Zap }],
      },
    ];

    render(<Sidebar config={{ navigation: customNav, extraSections: extra }} />);

    expect(screen.getByText("Home")).toBeInTheDocument();
    expect(screen.getByText("Extra")).toBeInTheDocument();
    expect(screen.getByText("Extra Item")).toBeInTheDocument();
    // Default items replaced
    expect(screen.queryByText("Sessions")).not.toBeInTheDocument();
  });

  it("does not render CreateOrganizationDialog when custom createOrg is provided", () => {
    const createOrgMock = jest.fn();
    const config: Partial<SidebarConfig> = {
      orgActions: { createOrg: createOrgMock },
    };

    render(<Sidebar config={config} />);

    // Dialog title should not be in the DOM when custom handler overrides default
    expect(screen.queryByText("Create a new organization")).not.toBeInTheDocument();
    // The org selector trigger should still render
    expect(screen.getByText("Test Org")).toBeInTheDocument();
  });

  it("appends custom profile menu items when config.profileMenu.items is provided", () => {
    mockUseAuth.mockReturnValue({
      user: { name: "Test User", email: "test@example.com", avatar_url: null },
      requiresAuth: true,
      isAuthenticated: true,
      config: { mode: "password" },
      isLoading: false,
      logout: jest.fn(),
      logoutPending: false,
      createOrganization: undefined,
    });

    const config: Partial<SidebarConfig> = {
      profileMenu: {
        items: ({ navigate }) => (
          <DropdownMenuItem onClick={() => navigate("/billing")}>Billing</DropdownMenuItem>
        ),
      },
    };

    render(<Sidebar config={config} />);

    fireEvent.click(screen.getByRole("button", { name: /test user/i }));

    const billingItem = screen.getByText("Billing");
    expect(billingItem).toBeInTheDocument();

    fireEvent.click(billingItem);
    expect(mockPush).toHaveBeenCalledWith("/billing");
  });

  it("highlights active item with exact match when exact is true", () => {
    mockPathname.mockReturnValue("/custom");
    const customNav: NavigationSection[] = [
      {
        items: [
          { name: "Exact Match", href: "/custom", icon: Settings, exact: true },
          { name: "Child Page", href: "/custom/child", icon: Zap },
        ],
      },
    ];

    render(<Sidebar config={{ navigation: customNav }} />);

    const exactLink = screen.getByRole("link", { name: /exact match/i });
    expect(exactLink).toHaveClass("border-l-primary");
    expect(exactLink).toHaveClass("bg-primary/5");
  });

  it("does not highlight exact-match item on child route", () => {
    mockPathname.mockReturnValue("/custom/child");
    const customNav: NavigationSection[] = [
      {
        items: [{ name: "Exact Only", href: "/custom", icon: Settings, exact: true }],
      },
    ];

    render(<Sidebar config={{ navigation: customNav }} />);

    const link = screen.getByRole("link", { name: /exact only/i });
    expect(link).not.toHaveClass("border-l-primary");
    expect(link).toHaveClass("border-l-transparent");
  });

  it("renders empty config same as no config", () => {
    const { container: withConfig } = render(<Sidebar config={{}} />);
    const { container: withoutConfig } = render(<Sidebar />);

    // Both should have the same nav items
    const withConfigLinks = withConfig.querySelectorAll("a");
    const withoutConfigLinks = withoutConfig.querySelectorAll("a");
    expect(withConfigLinks.length).toBe(withoutConfigLinks.length);
  });
});

describe("Create Organization dialog", () => {
  beforeEach(() => {
    mockPathname.mockReturnValue("/dashboard");
    mockPush.mockClear();
    mockMutateAsync.mockClear();
    mockSetCurrentOrg.mockClear();
  });

  it("redirects to setup page after successful org creation", async () => {
    mockMutateAsync.mockResolvedValue({
      id: "org_new123",
      name: "New Org",
    });

    render(<Sidebar />);

    // Open the org dropdown
    const orgTrigger = screen.getByText("Test Org");
    fireEvent.click(orgTrigger);

    // Click "Create Organization"
    const createBtn = screen.getByText("Create Organization");
    fireEvent.click(createBtn);

    // Fill in the org name
    const input = screen.getByPlaceholderText("Organization name");
    fireEvent.change(input, { target: { value: "New Org" } });

    // Submit the form
    const submitBtn = screen.getByRole("button", { name: "Create" });
    fireEvent.click(submitBtn);

    await waitFor(() => {
      expect(mockMutateAsync).toHaveBeenCalledWith({ name: "New Org" });
      expect(mockSetCurrentOrg).toHaveBeenCalledWith({
        public_id: "org_new123",
        name: "New Org",
        role: "owner",
      });
      expect(mockPush).toHaveBeenCalledWith("/orgs/org_new123/setup");
    });
  });

  it("does not redirect when org creation is cancelled", () => {
    render(<Sidebar />);

    // Open the org dropdown
    const orgTrigger = screen.getByText("Test Org");
    fireEvent.click(orgTrigger);

    // Click "Create Organization"
    const createBtn = screen.getByText("Create Organization");
    fireEvent.click(createBtn);

    // Click Cancel
    const cancelBtn = screen.getByRole("button", { name: "Cancel" });
    fireEvent.click(cancelBtn);

    expect(mockPush).not.toHaveBeenCalled();
    expect(mockMutateAsync).not.toHaveBeenCalled();
  });

  it("shows chat warning badge when no LLM providers configured", () => {
    mockUseProviders.mockReturnValue({
      data: [],
      isLoading: false,
      isError: false,
    });

    render(<Sidebar />);

    const warningBtn = screen.getByRole("button", {
      name: /no provider connected/i,
    });
    expect(warningBtn).toBeInTheDocument();

    // Restore default mock
    mockUseProviders.mockReturnValue({
      data: [{ id: "provider-1", name: "Test Provider" }],
      isLoading: false,
      isError: false,
    });
  });

  // Sentry EVERRUNS-1Z: a rejected logout escaped the async click handler, so
  // nothing rendered, the user stayed on an authenticated page, and the
  // rejection was reported to Sentry as unhandled.
  describe("logout failure", () => {
    const renderMenuWithFailingLogout = (reason: unknown) => {
      const logout = jest.fn().mockRejectedValue(reason);
      mockUseAuth.mockReturnValue({
        user: { email: "test@example.com", name: "Test User" },
        requiresAuth: true,
        isAuthenticated: true,
        config: { mode: "builtin" },
        isLoading: false,
        logout,
        logoutPending: false,
        createOrganization: undefined,
      });
      render(<Sidebar />);
      fireEvent.click(screen.getByRole("button", { name: /test user/i }));
      fireEvent.click(screen.getByText("Sign out"));
      return logout;
    };

    it("keeps the user in the app and reports a retryable failure", async () => {
      const unhandled = jest.fn();
      window.addEventListener("unhandledrejection", unhandled);
      const consoleError = jest.spyOn(console, "error").mockImplementation(() => {});

      const logout = renderMenuWithFailingLogout(new Error("Logout failed"));

      expect(await screen.findByRole("alert")).toHaveTextContent(
        "Sign out failed. Your session may still be active. Try again.",
      );
      expect(logout).toHaveBeenCalled();
      expect(consoleError).toHaveBeenCalledWith("Logout failed", expect.any(Error));
      expect(unhandled).not.toHaveBeenCalled();
      expect(mockPush).not.toHaveBeenCalledWith("/login");

      consoleError.mockRestore();
      window.removeEventListener("unhandledrejection", unhandled);
    });

    it("handles a non-Error rejection without presenting logout as successful", async () => {
      const consoleError = jest.spyOn(console, "error").mockImplementation(() => {});

      renderMenuWithFailingLogout("boom");

      expect(await screen.findByRole("alert")).toBeInTheDocument();
      expect(mockPush).not.toHaveBeenCalledWith("/login");

      consoleError.mockRestore();
    });

    it("retries logout and navigates only after it succeeds", async () => {
      const consoleError = jest.spyOn(console, "error").mockImplementation(() => {});
      const logout = jest
        .fn()
        .mockRejectedValueOnce(new Error("Network unavailable"))
        .mockResolvedValueOnce(undefined);
      mockUseAuth.mockReturnValue({
        user: { email: "test@example.com", name: "Test User" },
        requiresAuth: true,
        isAuthenticated: true,
        config: { mode: "builtin" },
        isLoading: false,
        logout,
        logoutPending: false,
        createOrganization: undefined,
      });
      render(<Sidebar />);
      fireEvent.click(screen.getByRole("button", { name: /test user/i }));
      fireEvent.click(screen.getByText("Sign out"));

      fireEvent.click(await screen.findByRole("button", { name: "Try sign out again" }));

      await waitFor(() => expect(mockPush).toHaveBeenCalledWith("/login"));
      expect(logout).toHaveBeenCalledTimes(2);
      consoleError.mockRestore();
    });
  });
});
