const mockRedirect = jest.fn();
const mockReplace = jest.fn();

jest.mock("next/navigation", () => ({
  redirect: (path: string) => mockRedirect(path),
  useRouter: () => ({ replace: mockReplace }),
}));

import { render } from "@testing-library/react";
import nextConfig from "../../next.config";
import DashboardPage from "@/app/(main)/dashboard/page";
import ChatPage from "@/app/(main)/chat/page";
import SettingsPage from "@/app/(main)/settings/page";
import ApprovalsPage from "@/app/(main)/approvals/page";
import LegacySessionChatPage from "@/app/(main)/sessions/[sessionId]/chat/page";
import SessionPage from "@/app/(main)/sessions/[sessionId]/page";
import TimelinePage from "@/app/(main)/sessions/[sessionId]/timeline/page";
import TranscriptPage from "@/app/(main)/sessions/[sessionId]/transcript/page";
import { legacyTabRedirect, tabFromPath, tabHref } from "@/lib/tab-routes";

beforeEach(() => {
  mockRedirect.mockClear();
  mockReplace.mockClear();
});

// EVE-855: retired top-level routes must resolve to their replacement rather
// than 404, so bookmarks and links in docs, Slack and old sessions keep working.
describe("retired routes", () => {
  it("sends /dashboard to Home, its replacement", () => {
    DashboardPage();
    expect(mockRedirect).toHaveBeenCalledWith("/home");
  });

  it("sends the old singleton /chat to the Chats surface", () => {
    ChatPage();
    expect(mockRedirect).toHaveBeenCalledWith("/chats");
  });

  it("redirects /settings to the canonical Settings route during server rendering", () => {
    render(<SettingsPage />);

    expect(mockRedirect).toHaveBeenCalledWith("/settings/organization");
    expect(mockReplace).not.toHaveBeenCalled();
  });

  it("keeps /virtual-users permanently redirected to /identities in Next config", async () => {
    const redirects = await nextConfig.redirects!();
    expect(redirects).toEqual(
      expect.arrayContaining([
        { source: "/virtual-users", destination: "/identities", permanent: true },
        { source: "/virtual-users/:path*", destination: "/identities/:path*", permanent: true },
      ]),
    );
  });
});

describe("session recording redirects", () => {
  it("lands the base session route on Trace", async () => {
    await SessionPage({ params: Promise.resolve({ sessionId: "session_123" }) });

    expect(mockRedirect).toHaveBeenCalledWith("/sessions/session_123/trace");
  });

  it("sends the retired Transcript and Timeline tabs to Trace", async () => {
    for (const page of [TranscriptPage, TimelinePage]) {
      mockRedirect.mockClear();
      await page({ params: Promise.resolve({ sessionId: "session_123" }) });
      expect(mockRedirect).toHaveBeenCalledWith("/sessions/session_123/trace");
    }
  });

  it("sends the retired org-wide approvals list to Sessions", () => {
    ApprovalsPage();

    expect(mockRedirect).toHaveBeenCalledWith("/sessions");
  });

  it("preserves legacy session chat bookmarks as Trace", async () => {
    await LegacySessionChatPage({ params: Promise.resolve({ sessionId: "session_123" }) });

    expect(mockRedirect).toHaveBeenCalledWith("/sessions/session_123/trace");
  });
});

const TABS = ["models", "providers", "defaults"] as const;

describe("tab routes", () => {
  it("puts the default tab at the base path and others beneath it", () => {
    expect(tabHref("/models", "models", "models")).toBe("/models");
    expect(tabHref("/models", "providers", "models")).toBe("/models/providers");
  });

  it("reads the tab from the path", () => {
    expect(tabFromPath("/models", "/models", TABS, "models")).toBe("models");
    expect(tabFromPath("/models/defaults", "/models", TABS, "models")).toBe("defaults");
    expect(tabFromPath("/models/unknown", "/models", TABS, "models")).toBe("models");
    expect(tabFromPath(null, "/models", TABS, "models")).toBe("models");
  });

  it("redirects a retired ?tab= link to the tab's path, keeping other params", () => {
    legacyTabRedirect("/models", { tab: "providers", provider: "p-1" }, TABS, "models");
    expect(mockRedirect).toHaveBeenCalledWith("/models/providers?provider=p-1");
  });

  it("sends an unknown or default ?tab= to the base path", () => {
    legacyTabRedirect("/models", { tab: "nope" }, TABS, "models");
    legacyTabRedirect("/models", { tab: "models", status: "all" }, TABS, "models");
    expect(mockRedirect.mock.calls).toEqual([["/models"], ["/models?status=all"]]);
  });

  it("leaves links without ?tab= alone", () => {
    legacyTabRedirect("/models", { provider: "p-1" }, TABS, "models");
    expect(mockRedirect).not.toHaveBeenCalled();
  });
});
