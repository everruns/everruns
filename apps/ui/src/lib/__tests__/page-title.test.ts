import { renderHook } from "@testing-library/react";
import { usePageTitle } from "@/hooks/use-page-title";
import { APP_NAME, TITLE_SEPARATOR, formatPageTitle } from "@/lib/page-title";

describe("formatPageTitle", () => {
  it("returns just the app name when no segments are provided", () => {
    expect(formatPageTitle()).toBe(APP_NAME);
  });

  it("joins multiple segments most-specific-first", () => {
    expect(formatPageTitle("New Agent", "Agents")).toBe(
      `New Agent${TITLE_SEPARATOR}Agents${TITLE_SEPARATOR}${APP_NAME}`,
    );
  });

  it("drops null and undefined segments (loading states)", () => {
    expect(formatPageTitle(null, "Agent")).toBe(`Agent${TITLE_SEPARATOR}${APP_NAME}`);
    expect(formatPageTitle("Edit", undefined, "Agent")).toBe(
      `Edit${TITLE_SEPARATOR}Agent${TITLE_SEPARATOR}${APP_NAME}`,
    );
  });

  it("drops empty and whitespace-only segments and trims the rest", () => {
    expect(formatPageTitle("", "  ", "Agent")).toBe(`Agent${TITLE_SEPARATOR}${APP_NAME}`);
    expect(formatPageTitle("  My Bot  ", "Agent")).toBe(
      `My Bot${TITLE_SEPARATOR}Agent${TITLE_SEPARATOR}${APP_NAME}`,
    );
  });

  it("drops a segment that repeats the one before it", () => {
    expect(formatPageTitle("Chat", "Chat")).toBe(`Chat${TITLE_SEPARATOR}${APP_NAME}`);
    expect(formatPageTitle("Standup", "Chat")).toBe(
      `Standup${TITLE_SEPARATOR}Chat${TITLE_SEPARATOR}${APP_NAME}`,
    );
  });
});

describe("usePageTitle", () => {
  beforeEach(() => {
    document.title = "initial";
  });

  it("joins multiple segments with the separator", () => {
    renderHook(() => usePageTitle("New Agent", "Agents"));
    expect(document.title).toBe("New Agent · Agents · Everruns");
  });

  it("treats null/undefined segments as loading and skips them", () => {
    renderHook(() => usePageTitle(null, "Agent"));
    expect(document.title).toBe("Agent · Everruns");
  });

  it("updates document.title when arguments change", () => {
    const { rerender } = renderHook(
      ({ name }: { name: string | null }) => usePageTitle(name, "Agent"),
      {
        initialProps: { name: null } as { name: string | null },
      },
    );
    expect(document.title).toBe("Agent · Everruns");

    rerender({ name: "My Bot" });
    expect(document.title).toBe("My Bot · Agent · Everruns");
  });

  it("restores the previous title on unmount", () => {
    document.title = "Outside · Everruns";
    const { unmount } = renderHook(() => usePageTitle("Inside"));
    expect(document.title).toBe("Inside · Everruns");

    unmount();
    expect(document.title).toBe("Outside · Everruns");
  });
});
