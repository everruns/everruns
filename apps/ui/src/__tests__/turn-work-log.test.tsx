import { act, fireEvent, render, screen } from "@testing-library/react";
import * as words from "@pierre/words/react";
import { TurnWorkLog, WORK_LOG_PAGE_SIZE, WorkLogEntries } from "@/components/chat/turn-work-log";
import { WorkLogNarration } from "@/components/chat/work-log-narration";

describe("TurnWorkLog", () => {
  afterEach(() => {
    jest.useRealTimers();
  });

  it("starts collapsed for completed work", () => {
    render(
      <TurnWorkLog label="Worked for 2m 4s" isActive={false}>
        <div>Read files and ran tests</div>
      </TurnWorkLog>,
    );

    const button = screen.getByRole("button", { name: /worked for 2m 4s/i });
    expect(button).toHaveAttribute("aria-expanded", "false");
  });

  it("stays collapsed while active and shows the latest step instead", () => {
    render(
      <TurnWorkLog label="Working" isActive status="Reading chat-message-list.tsx">
        <div>Inspecting the repo</div>
      </TurnWorkLog>,
    );

    expect(screen.getByRole("button", { name: /working/i })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    expect(screen.getByTestId("work-log-status")).toHaveTextContent(
      "Reading chat-message-list.tsx",
    );
  });

  it("drops the live status once the turn completes", () => {
    const { rerender } = render(
      <TurnWorkLog label="Working" isActive status="Running tests">
        <div>Inspecting the repo</div>
      </TurnWorkLog>,
    );

    rerender(
      <TurnWorkLog label="Worked for 18s" isActive={false} status="Running tests">
        <div>Inspecting the repo</div>
      </TurnWorkLog>,
    );

    expect(screen.queryByTestId("work-log-status")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: /worked for 18s/i })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
  });

  it("keeps the user's choice to open it across completion", () => {
    const { rerender } = render(
      <TurnWorkLog label="Working" isActive>
        <div>Inspecting the repo</div>
      </TurnWorkLog>,
    );

    fireEvent.click(screen.getByRole("button", { name: /working/i }));

    rerender(
      <TurnWorkLog label="Worked for 18s" isActive={false}>
        <div>Inspecting the repo</div>
      </TurnWorkLog>,
    );

    expect(screen.getByRole("button", { name: /worked for 18s/i })).toHaveAttribute(
      "aria-expanded",
      "true",
    );
  });

  it("surfaces recovered tool failures as warning-style issues, not errors", () => {
    render(
      <TurnWorkLog label="Worked for 33s" isActive={false} issueCount={2}>
        <div>Creating the support agent</div>
      </TurnWorkLog>,
    );

    expect(screen.getByRole("button", { name: /worked for 33s/i })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    const issues = screen.getByTestId("work-log-issue-count");
    expect(issues).toHaveTextContent("2 issues");
    expect(issues).toHaveClass("text-warning");
    expect(issues).not.toHaveClass("text-destructive");
    expect(issues.querySelector("svg")).toHaveAttribute("data-severity", "issue");
    expect(screen.queryByTestId("work-log-error-count")).not.toBeInTheDocument();
  });

  it("keeps destructive styling for runtime-marked errors", () => {
    render(
      <TurnWorkLog label="Worked for 33s" isActive={false} errorCount={1}>
        <div>Creating the support agent</div>
      </TurnWorkLog>,
    );

    const errors = screen.getByTestId("work-log-error-count");
    expect(errors).toHaveTextContent("1 error");
    expect(errors).toHaveClass("text-destructive");
    expect(screen.queryByTestId("work-log-issue-count")).not.toBeInTheDocument();
  });

  it("keeps attention content visible outside the fold", () => {
    render(
      <TurnWorkLog label="Working" isActive attention={<div>Approve this tool call</div>}>
        <div>Hidden detail</div>
      </TurnWorkLog>,
    );

    const attention = screen.getByText("Approve this tool call");
    expect(attention.closest("[aria-hidden='true']")).toBeNull();
    expect(screen.queryByText("Hidden detail")).not.toBeInTheDocument();
  });

  it("does not build the body until opened", () => {
    const renderBody = jest.fn(() => <div>Tool rows</div>);
    render(
      <TurnWorkLog label="Working" isActive>
        {renderBody}
      </TurnWorkLog>,
    );

    expect(renderBody).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: /working/i }));
    expect(renderBody).toHaveBeenCalled();
    expect(screen.getByText("Tool rows")).toBeInTheDocument();
  });

  it("unmounts the body once the collapse transition ends", () => {
    render(
      <TurnWorkLog label="Worked for 2s" isActive={false}>
        <div>Tool rows</div>
      </TurnWorkLog>,
    );
    const button = screen.getByRole("button", { name: /worked for 2s/i });

    fireEvent.click(button);
    fireEvent.click(button);
    expect(screen.getByText("Tool rows")).toBeInTheDocument();

    const body = document.getElementById(button.getAttribute("aria-controls") ?? "");
    fireEvent.transitionEnd(body as HTMLElement);
    expect(screen.queryByText("Tool rows")).not.toBeInTheDocument();
  });

  it("counts elapsed time while the turn runs", () => {
    jest.useFakeTimers();
    jest.setSystemTime(new Date("2026-10-03T00:00:10Z"));

    render(
      <TurnWorkLog label="Working" isActive startedAtMs={Date.parse("2026-10-03T00:00:00Z")}>
        <div>Inspecting the repo</div>
      </TurnWorkLog>,
    );

    expect(screen.getByRole("button", { name: /working for 10s/i })).toBeInTheDocument();

    act(() => {
      jest.advanceTimersByTime(5000);
    });

    expect(screen.getByRole("button", { name: /working for 15s/i })).toBeInTheDocument();
  });

  it("says the turn is waiting for a worker when it has not started for a while", () => {
    jest.useFakeTimers();
    jest.setSystemTime(new Date("2026-10-03T00:00:05Z"));

    render(
      <TurnWorkLog
        phase="starting"
        hasSteps={false}
        startedAtMs={Date.parse("2026-10-03T00:00:00Z")}
      >
        <div>Nothing yet</div>
      </TurnWorkLog>,
    );

    expect(screen.getByText("Starting")).toBeInTheDocument();

    act(() => {
      jest.advanceTimersByTime(15_000);
    });

    expect(screen.getByText("Waiting for a worker to pick this up")).toBeInTheDocument();
    expect(screen.queryByText("Starting")).not.toBeInTheDocument();
  });
});

describe("WorkLogEntries", () => {
  const entries = (count: number) =>
    Array.from({ length: count }, (_, index) => <div key={index}>{`step ${index}`}</div>);

  it("shows only the newest page and reveals earlier steps on demand", () => {
    render(<WorkLogEntries entries={entries(WORK_LOG_PAGE_SIZE + 50)} />);

    expect(screen.queryByText("step 49")).not.toBeInTheDocument();
    expect(screen.getByText("step 50")).toBeInTheDocument();
    expect(screen.getByText(`step ${WORK_LOG_PAGE_SIZE + 49}`)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /show 50 earlier steps/i }));

    expect(screen.getByText("step 0")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /earlier steps/i })).not.toBeInTheDocument();
  });

  it("renders short logs in full without the control", () => {
    render(<WorkLogEntries entries={entries(3)} />);

    expect(screen.getByText("step 0")).toBeInTheDocument();
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });
});

// jest maps @pierre/words to src/test-mocks/pierre-words.tsx, which records its props.
const markdownProps = () =>
  (words as unknown as { lastMarkdownProps: Record<string, unknown> }).lastMarkdownProps;

describe("WorkLogNarration", () => {
  it("passes links, emphasis, and line breaks through the shared Markdown pipeline", () => {
    const narration = "Created [Hourly Dad Jokes](/agents/agent_123).\nRuns every hour in **UTC**.";
    const { container } = render(<WorkLogNarration>{narration}</WorkLogNarration>);

    expect(screen.getByTestId("words-markdown")).toBeInTheDocument();
    expect(markdownProps().children).toBe(narration);
    expect(container.querySelector(".markdown-work-log")).toHaveClass("whitespace-pre-wrap");
    expect((markdownProps().components as Record<string, unknown>).a).toEqual(expect.any(Function));
  });

  it("renders unsafe links as plain text and allows no raw HTML", () => {
    render(<WorkLogNarration>{'Avoid [unsafe](javascript:alert("x")).'}</WorkLogNarration>);

    const link = (markdownProps().components as Record<string, (html: string) => string>).a;
    expect(link('<a href="javascript:alert(&quot;x&quot;)">unsafe</a>')).toBe(
      "<span>unsafe</span>",
    );
    expect(markdownProps().allowedHtml).toBeUndefined();
  });
});
