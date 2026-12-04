import { act, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider, keepPreviousData } from "@tanstack/react-query";
import { TextEncoder } from "node:util";
import type { ReactNode } from "react";
import { HomeAttention } from "@/components/home/home-attention";
import { NeedsAttention } from "@/components/agents/home/needs-attention";
import type { AttentionItem } from "@/lib/agents-home";
import { useWarningDismissals } from "@/hooks/use-warning-dismissals";
import {
  addWarningDismissal,
  healthWarningKey,
  warningDismissalKey,
  warningIsDismissed,
} from "@/lib/warning-dismissals";
import type { HomeAttentionItem } from "@/lib/org-home";
import type { HealthIssue } from "@/lib/api/types";

Object.assign(globalThis, { TextEncoder });
let mockOrg = "org_one";
const stored = new Map<string, unknown>();
const getPreference = jest.fn();
const setPreference = jest.fn();

jest.mock("@/lib/api/user-preferences", () => ({
  getUserPreference: (key: string) => getPreference(key),
  setUserPreference: (key: string, value: unknown) => setPreference(key, value),
}));
jest.mock("@/providers/org-provider", () => ({
  useOrg: () => ({ currentOrg: { public_id: mockOrg } }),
}));
jest.mock("@/providers/locale-provider", () => ({
  useUiTranslations: () => (key: string, values?: Record<string, unknown>) =>
    key.replace(/\{([^}]+)\}/g, (_, name) => String(values?.[name] ?? `{${name}}`)),
  useLocale: () => ({ displayLocale: "en-US" }),
}));
jest.mock("next/link", () => ({
  __esModule: true,
  default: ({ href, children, ...props }: React.ComponentPropsWithoutRef<"a">) => (
    <a href={href} {...props}>
      {children}
    </a>
  ),
}));

function wrapper() {
  const client = new QueryClient({
    defaultOptions: {
      queries: { retry: false, placeholderData: keepPreviousData },
      mutations: { retry: false },
    },
  });
  return function Wrapper({ children }: { children: ReactNode }) {
    return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
  };
}

beforeEach(() => {
  mockOrg = "org_one";
  stored.clear();
  getPreference
    .mockReset()
    .mockImplementation(async (key: string) =>
      stored.has(key) ? { key, value: stored.get(key), updated_at: "" } : null,
    );
  setPreference.mockReset().mockImplementation(async (key: string, value: unknown) => {
    stored.set(key, value);
    return { key, value, updated_at: "" };
  });
});

const warning: HomeAttentionItem = {
  key: "mcp-one",
  source: "agents",
  severity: "warning",
  title: "visti needs sign-in again",
  body: "Sign in again on the agent's MCP tab.",
  href: "/settings/health?issue=one",
  action: "Review",
};
const error: HomeAttentionItem = {
  ...warning,
  key: "model",
  severity: "error",
  title: "Model unavailable",
};

it("dismisses only the selected warning and lets the person restore it", async () => {
  render(
    <HomeAttention
      items={[error, warning, { ...warning, key: "second", title: "Other warning" }]}
      loading={false}
    />,
    { wrapper: wrapper() },
  );
  const dismiss = await screen.findByRole("button", {
    name: "Dismiss warning: visti needs sign-in again",
  });
  await waitFor(() => expect(dismiss).toBeEnabled());
  fireEvent.click(dismiss);
  await screen.findByText("1 dismissed warning");
  expect(
    screen.queryByRole("button", { name: "Dismiss warning: visti needs sign-in again" }),
  ).not.toBeInTheDocument();
  expect(
    screen.getByRole("button", { name: "Dismiss warning: Other warning" }),
  ).toBeInTheDocument();
  expect(screen.getByText("Model unavailable")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: /Dismiss warning: Model/ })).not.toBeInTheDocument();
  fireEvent.click(screen.getByText("1 dismissed warning"));
  fireEvent.click(
    screen.getByRole("button", { name: "Restore warning: visti needs sign-in again" }),
  );
  await screen.findByRole("button", { name: "Dismiss warning: visti needs sign-in again" });
});

it("keeps a warning visible on a failed save and supports retry", async () => {
  setPreference.mockRejectedValueOnce(new Error("offline"));
  render(<HomeAttention items={[warning]} loading={false} />, { wrapper: wrapper() });
  const button = await screen.findByRole("button", { name: /Dismiss warning:/ });
  await waitFor(() => expect(button).toBeEnabled());
  fireEvent.click(button);
  expect(await screen.findByRole("alert")).toHaveTextContent("Could not save dismissed warnings");
  expect(screen.getByRole("button", { name: /Dismiss warning:/ })).toBeEnabled();
  fireEvent.click(button);
  await screen.findByText("No active alerts.");
  expect(
    screen.queryByText("Agents, channels, sessions, sandboxes and limits all look fine."),
  ).not.toBeInTheDocument();
});

it("lets a read-only member dismiss their own warning on Agents", async () => {
  const item: AttentionItem = {
    key: "health:one",
    warningKey: "one",
    kind: "health",
    label: "Health",
    title: warning.title,
    body: warning.body,
    agentId: "agent_one",
    agentName: "CI Watcher",
    severity: "warning",
  };
  render(<NeedsAttention items={[item]} canManage={false} />, { wrapper: wrapper() });
  fireEvent.click(await screen.findByRole("button", { name: /1 alert needs attention/ }));
  fireEvent.click(
    screen.getByRole("button", { name: "Dismiss warning: visti needs sign-in again" }),
  );
  await waitFor(() => expect(stored.get("ui.warning-dismissals.org_one")).toEqual(["one"]));
  expect(
    screen.queryByRole("button", { name: "Dismiss warning: visti needs sign-in again" }),
  ).not.toBeInTheDocument();
});

it("shows a new occurrence and an escalated error despite a prior dismissal", async () => {
  stored.set("ui.warning-dismissals.org_one", ["old"]);
  const { rerender } = render(
    <HomeAttention items={[{ ...warning, warningKey: "old" }]} loading={false} />,
    { wrapper: wrapper() },
  );
  await screen.findByText("1 dismissed warning");
  rerender(<HomeAttention items={[{ ...warning, warningKey: "new" }]} loading={false} />);
  await screen.findByRole("button", { name: "Dismiss warning: visti needs sign-in again" });
  rerender(
    <HomeAttention
      items={[{ ...warning, warningKey: "old", severity: "error" }]}
      loading={false}
    />,
  );
  expect(screen.getByText(warning.title).closest("li")).toHaveAttribute("data-severity", "error");
  expect(screen.queryByRole("button", { name: /Dismiss warning:/ })).not.toBeInTheDocument();
});

it("persists across clients and keeps organizations separate", async () => {
  const first = renderHook(useWarningDismissals, { wrapper: wrapper() });
  await waitFor(() => expect(first.result.current.isLoading).toBe(false));
  await act(async () => {
    await first.result.current.dismiss("episode-one");
  });
  first.unmount();
  const second = renderHook(useWarningDismissals, { wrapper: wrapper() });
  await waitFor(() => expect(second.result.current.keys.has("episode-one")).toBe(true));
  mockOrg = "org_two";
  second.rerender();
  expect(second.result.current.keys.has("episode-one")).toBe(false);
  await waitFor(() => expect(second.result.current.isLoading).toBe(false));
  expect(second.result.current.keys.has("episode-one")).toBe(false);
  await act(async () => {
    await second.result.current.dismiss("episode-two");
  });
  mockOrg = "org_one";
  second.rerender();
  await waitFor(() => expect(second.result.current.keys.has("episode-one")).toBe(true));
  expect(second.result.current.keys.has("episode-two")).toBe(false);
});

it("composes simultaneous dismissals instead of overwriting the first", async () => {
  const { result } = renderHook(useWarningDismissals, { wrapper: wrapper() });
  await waitFor(() => expect(result.current.isLoading).toBe(false));
  await act(async () => {
    await Promise.all([result.current.dismiss("one"), result.current.dismiss("two")]);
  });
  await waitFor(() => expect(result.current.keys).toEqual(new Set(["one", "two"])));
  expect(stored.get("ui.warning-dismissals.org_one")).toEqual(["one", "two"]);
});

it("does not revive on polling, but a new health episode or changed condition resurfaces", () => {
  const issue = {
    id: "issue",
    episode_id: "episode-one",
    evidence: { state: "needs_sign_in", reason: "unbound" },
    last_checked_at: "before",
  } as unknown as HealthIssue;
  const key = healthWarningKey(issue);
  expect(healthWarningKey({ ...issue, last_checked_at: "after" })).toBe(key);
  expect(healthWarningKey({ ...issue, episode_id: "episode-two" })).not.toBe(key);
  expect(healthWarningKey({ ...issue, missing_scopes: ["chat:write"] })).not.toBe(key);
  expect(healthWarningKey({ ...issue, missing_scopes: ["a", "b"] })).toBe(
    healthWarningKey({ ...issue, missing_scopes: ["b", "a"] }),
  );
  expect(
    healthWarningKey({ ...issue, evidence: { state: "needs_sign_in", reason: "rejected" } }),
  ).not.toBe(key);
  expect(warningIsDismissed({ ...error, warningKey: key }, new Set([key]))).toBe(false);
});

it("bounds preference storage below the API's UTF-8 limit", () => {
  const saved = Array.from({ length: 80 }, (_, i) => `${i}:${"警".repeat(200)}`);
  const next = addWarningDismissal(saved, warningDismissalKey(warning));
  expect(new TextEncoder().encode(JSON.stringify(next)).length).toBeLessThanOrEqual(4000);
  expect(next).toContain(warningDismissalKey(warning));
});
