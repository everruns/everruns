import { act, render, renderHook } from "@testing-library/react";
import { useScrollManager } from "@/hooks/use-scroll-manager";

function Transcript({ ownSend, events }: { ownSend: string | null; events: number }) {
  const { scrollContainerRef, hasNewMessages } = useScrollManager({
    eventCount: events,
    eventsLoaded: true,
    hasMoreEvents: false,
    loadingOlderEvents: false,
    loadOlderEvents: () => {},
    sessionId: "session-1",
    latestOwnSendId: ownSend,
  });
  return (
    <div ref={scrollContainerRef} data-testid="scroller">
      {hasNewMessages ? "new" : "none"}
    </div>
  );
}

describe("useScrollManager", () => {
  beforeEach(() => {
    jest.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => {
      cb(0);
      return 0;
    });
  });
  afterEach(() => jest.restoreAllMocks());

  it("scrolls to the reader's own message even after they scrolled up", () => {
    const scrollTo = jest.fn();
    Object.defineProperty(HTMLElement.prototype, "scrollTo", {
      configurable: true,
      value: scrollTo,
    });
    const { getByTestId, rerender } = render(<Transcript ownSend={null} events={0} />);
    const scroller = getByTestId("scroller");
    rerender(<Transcript ownSend={null} events={3} />);

    // Reader scrolls far up to re-read an earlier reply.
    Object.defineProperties(scroller, {
      scrollHeight: { configurable: true, value: 3000 },
      clientHeight: { configurable: true, value: 600 },
      scrollTop: { configurable: true, value: 100, writable: true },
    });
    act(() => {
      scroller.dispatchEvent(new Event("scroll"));
    });
    scrollTo.mockClear();

    // New stream content alone does not move them.
    rerender(<Transcript ownSend={null} events={4} />);
    expect(scrollTo.mock.calls).toEqual([]);
    expect(scroller).toHaveTextContent("new");

    // Their own send does, and clears the pill.
    rerender(<Transcript ownSend="client-1" events={5} />);
    expect(scrollTo).toHaveBeenCalledWith({ top: 3000, behavior: "smooth" });
    expect(scroller).toHaveTextContent("none");
  });

  it("scrolls the transcript without moving its enclosing workspace", () => {
    const { result } = renderHook(() =>
      useScrollManager({
        eventCount: 0,
        eventsLoaded: false,
        hasMoreEvents: false,
        loadingOlderEvents: false,
        loadOlderEvents: jest.fn(),
        sessionId: "session_1",
      }),
    );
    const workspace = document.createElement("div");
    const transcript = document.createElement("div");
    const end = document.createElement("div");
    workspace.append(transcript);
    transcript.append(end);
    Object.defineProperty(transcript, "scrollHeight", { value: 1200 });
    Object.defineProperty(transcript, "clientHeight", { value: 400 });
    Object.defineProperty(transcript, "scrollTo", {
      configurable: true,
      value: jest.fn((options?: ScrollToOptions | number) => {
        transcript.scrollTop = Math.min(
          typeof options === "number" ? options : (options?.top ?? 0),
          800,
        );
      }),
    });
    // Native scrollIntoView may scroll every ancestor, including a split shell.
    end.scrollIntoView = jest.fn(() => {
      transcript.scrollTop = 800;
      workspace.scrollTop = 200;
    });
    result.current.scrollContainerRef.current = transcript;
    result.current.messagesEndRef.current = end;
    act(() => result.current.scrollToBottom("instant"));
    expect(transcript.scrollTop).toBe(800);
    expect(workspace.scrollTop).toBe(0);
  });
});
