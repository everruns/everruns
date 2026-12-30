// "Fork into chat" is the one request the session recording can issue
// (EVE-854). It must hit POST /v1/platform/sessions/{id}/fork and let the server inherit
// everything the caller does not override — agent, model, goal, tags, locale —
// so the fork carries the parent's context rather than a UI-guessed subset.

import { api } from "@/lib/api/client";
import { forkSession } from "@/lib/api/sessions";
import { getSessionParticipantLabel } from "@/lib/session-participant-label";
import type { SessionParticipant } from "@/lib/api/types";

jest.mock("@/lib/api/client", () => ({
  api: { post: jest.fn(), get: jest.fn(), patch: jest.fn(), put: jest.fn(), delete: jest.fn() },
  throwApiError: jest.fn(),
}));

const mockApi = jest.mocked(api);

describe("forkSession", () => {
  beforeEach(() => {
    jest.clearAllMocks();
    mockApi.post.mockResolvedValue({ data: { id: "session_fork" } } as never);
  });

  it("posts to the session's fork endpoint", async () => {
    await expect(forkSession("session_1")).resolves.toEqual({ id: "session_fork" });

    expect(mockApi.post).toHaveBeenCalledWith("/v1/platform/sessions/session_1/fork", {});
  });

  it("sends only the overrides it is given", async () => {
    await forkSession("session_1", { title: "Recorded run (chat)" });

    expect(mockApi.post).toHaveBeenCalledWith("/v1/platform/sessions/session_1/fork", {
      title: "Recorded run (chat)",
    });
  });
});

function participant(overrides: Partial<SessionParticipant> = {}): SessionParticipant {
  return {
    id: "part_01933b5a00007000800000000000001",
    session_id: "session_01933b5a00007000800000000000001",
    kind: "user",
    principal_id: "principal_01933b5a000070008000000000000001",
    role: "member",
    joined_at: "2026-08-06T12:00:00Z",
    ...overrides,
  };
}

describe("getSessionParticipantLabel", () => {
  it("uses the participant's persisted display name", () => {
    expect(getSessionParticipantLabel(participant({ display_name: "Mykhailo Chalyi" }))).toBe(
      "Mykhailo Chalyi",
    );
  });

  it("preserves an explicit name ahead of an agent lookup", () => {
    const agentNames = new Map([["agent_1", "Current agent name"]]);
    expect(
      getSessionParticipantLabel(
        participant({ kind: "agent", agent_id: "agent_1", display_name: "Invited expert" }),
        agentNames,
      ),
    ).toBe("Invited expert");
  });

  it("uses non-misleading kind fallbacks for missing or blank names", () => {
    expect(getSessionParticipantLabel(participant({ display_name: "  " }))).toBe("User");
    expect(getSessionParticipantLabel(participant({ kind: "agent" }))).toBe("Agent");
  });
});
