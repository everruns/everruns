beforeAll(() => {
  HTMLElement.prototype.scrollIntoView = jest.fn();
});
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import React from "react";
import { ChatPanel } from "@/components/chat/chat-panel";
import { ChatModeContext, type ChatModeState } from "@/components/chat-mode/chat-mode-context";
import { ApiError } from "@/lib/api/client";
import type { Event, ModelWithProvider } from "@/lib/api/types";

let mockIsAdmin = true;
jest.mock("@/providers/org-provider", () => ({ useOrg: () => ({ hasRole: () => mockIsAdmin }) }));
jest.mock("@/components/chat/run-request-cards", () => ({
  RunRequestCards: () => null,
}));

jest.mock("@/hooks/use-turn-work-report", () => ({
  useTurnWorkReport: () => null,
  useLiveWorkReport: () => null,
}));
jest.mock("@/components/chat/work-headline", () => ({
  WorkHeadline: ({ fallback }: { fallback: unknown }) => fallback,
}));

const mockUseSessionCommands = jest.fn();
const mockExecuteSessionCommand = jest.fn();
const mockUseFeatureFlag = jest.fn((..._args: unknown[]) => false);
const mockStartSessionVoice = jest.fn();
const mockEndSessionVoice = jest.fn();
const mockModelEffortMenu = jest.fn((_props: Record<string, unknown>): React.ReactNode => null);
const mockRefetchParticipants = jest.fn();
const mockParticipants: Array<Record<string, unknown>> = [];
const mockAgents: Array<Record<string, unknown>> = [];
const mockModels: ModelWithProvider[] = [];
let mockHasImages = false;
let mockHasFiles = false;

const availableDefaultModel: ModelWithProvider = {
  id: "model-default",
  provider_id: "provider-1",
  model_id: "gpt-5.4",
  display_name: "GPT-5.4",
  capabilities: ["chat"],
  enabled: true,
  healthy: true,
  created_at: "2025-01-01T00:00:00Z",
  updated_at: "2025-01-01T00:00:00Z",
  provider_name: "OpenAI",
  provider_type: "openai",
  is_favorite: false,
  profile: {
    name: "GPT-5.4",
    family: "gpt-5",
    attachment: false,
    reasoning: false,
    temperature: true,
    tool_call: true,
    structured_output: true,
    open_weights: false,
  },
};

const mockSessionContext = {
  agentId: "agent-1",
  events: [],
  sessionId: "session-1",
  llmModel: availableDefaultModel as ModelWithProvider | null,
  llmModelLoading: false,
  chatEvents: [] as Event[],
  toolResultsMap: new Map(),
  toolProgressMap: new Map(),
  toolOutputMap: new Map(),
  eventsLoading: false,
  isActive: false,
  reasoningEffort: "",
  setReasoningEffort: jest.fn(),
  verbosity: "",
  setVerbosity: jest.fn(),
  setIsWaitingForResponse: jest.fn(),
  isThinking: false,
  streamingText: "",
  streamingIteration: 0,
  sendMessage: {
    mutateAsync: jest.fn(),
    isPending: false,
  },
  chatSends: {
    pending: [] as unknown[],
    busy: false,
    submit: jest.fn(),
    retry: jest.fn(),
    discard: jest.fn(),
    stop: jest.fn(() => false),
  },
  cancelCurrentTurn: { mutate: jest.fn(), isPending: false },
  hasMoreEvents: false,
  loadingOlderEvents: false,
  loadOlderEvents: jest.fn(),
  getMessageText: jest.fn(() => ""),
  getToolCalls: jest.fn(() => []),
};

jest.mock("@/components/markdown/markdown-message", () => ({
  MarkdownMessage: ({ children }: { children?: React.ReactNode }) => <>{children}</>,
  InlineMarkdownMessage: ({ children }: { children?: React.ReactNode }) => <>{children}</>,
}));
jest.mock("@/hooks/use-members", () => ({ useMembers: () => ({ data: [] }) }));
jest.mock("@/app/(main)/sessions/[sessionId]/session-context", () => ({
  useSessionContext: () => mockSessionContext,
}));

// SessionTaskChips pulls in org context + an SSE subscription; this suite
// tests chat behavior, not the task strip.
// Run cards are the Chats thread surface's concern and are covered by
// run-cards.test.ts; this suite renders ChatPanel outside an OrgProvider.
jest.mock("@/hooks/use-thread-runs", () => ({
  useThreadRuns: () => [],
}));

jest.mock("@/components/session/session-task-chips", () => ({
  SessionTaskChips: () => null,
}));

// The participants rail pulls in org context + participant queries; this suite
// tests chat behavior, not the rail.
jest.mock("@/components/session/session-participants-rail", () => ({
  SessionParticipantsRail: () => null,
}));

// The composer's "no intelligence available" notice reads the model list and the
// provider policy map straight from `use-providers`, outside the `@/hooks`
// barrel this suite stubs. A healthy enabled model keeps it hidden here; its own
// behaviour is covered by no-intelligence-notice.test.tsx.
jest.mock("@/hooks/use-providers", () => ({
  useModels: () => ({
    data: [{ enabled: true, healthy: true, capabilities: ["chat"] }],
    isLoading: false,
    isError: false,
  }),
  useProvidersConfig: () => ({ data: { policies: {} }, isLoading: false }),
}));

jest.mock("@/hooks", () => ({
  useModels: () => ({ data: mockModels, isLoading: false }),
  useProviders: () => ({ data: [] }),
  useAgents: () => ({ data: mockAgents }),
  useSessionParticipants: () => ({
    data: mockParticipants,
    refetch: mockRefetchParticipants,
  }),
  useImageAttachments: () => ({
    pendingImages: [],
    allUploaded: true,
    uploadedImageIds: mockHasImages ? [{ imageId: "image-1" }] : [],
    addFiles: jest.fn(),
    removeImage: jest.fn(),
    clearImages: jest.fn(),
    hasImages: mockHasImages,
    isUploading: false,
  }),
  useFileAttachments: () => ({
    pendingFiles: [],
    allUploaded: true,
    uploadedFileIds: mockHasFiles ? [{ fileId: "file-1" }] : [],
    addFiles: jest.fn(),
    removeFile: jest.fn(),
    clearFiles: jest.fn(),
    handlePaste: jest.fn(),
    handleDragOver: jest.fn(),
    handleDrop: jest.fn(),
    hasFiles: mockHasFiles,
    isUploading: false,
  }),
  useSessionCommands: (...args: unknown[]) => mockUseSessionCommands(...args),
  useScrollManager: () => ({
    scrollContainerRef: { current: null },
    messagesEndRef: { current: null },
    hasNewMessages: false,
    dismissNewMessages: jest.fn(),
    handleScrollUp: jest.fn(),
    scrollToBottom: jest.fn(),
  }),
  useMessageScrollerVisibility: () => ({
    currentAnchorId: null,
    visibleAnchorIds: [],
    scrollToAnchor: jest.fn(),
  }),
  useTurnKeyboardNavigation: () => undefined,
  useImageDropZone: () => ({
    isDraggingOver: false,
    dropZoneProps: {
      onDragOver: jest.fn(),
      onDragEnter: jest.fn(),
      onDragLeave: jest.fn(),
      onDrop: jest.fn(),
    },
    handlePaste: jest.fn(),
  }),
}));

jest.mock("@tanstack/react-query", () => ({
  useMutation: ({ mutationFn }: { mutationFn: (...args: unknown[]) => unknown }) => ({
    mutateAsync: mutationFn,
    isPending: false,
  }),
}));

jest.mock("@/lib/api/commands", () => ({
  executeSessionCommand: (...args: unknown[]) => mockExecuteSessionCommand(...args),
}));

jest.mock("@/lib/api/messages", () => ({
  sendUserMessageWithImages: jest.fn(),
}));

jest.mock("@/providers/feature-flags-provider", () => ({
  useFeatureFlag: (...args: unknown[]) => mockUseFeatureFlag(...args),
}));

jest.mock("@/lib/api/voice", () => ({
  startSessionVoice: (...args: unknown[]) => mockStartSessionVoice(...args),
  endSessionVoice: (...args: unknown[]) => mockEndSessionVoice(...args),
}));

jest.mock("@/components/ui/button", () => ({
  buttonVariants: () => "",
  Button: ({
    children,
    ...props
  }: React.ButtonHTMLAttributes<HTMLButtonElement> & {
    children?: React.ReactNode;
  }) => <button {...props}>{children}</button>,
}));

jest.mock("@/components/ui/skeleton", () => ({
  Skeleton: ({ className }: { className?: string }) => <div className={className} />,
}));

jest.mock("@/components/ui/textarea", () => ({
  Textarea: React.forwardRef<
    HTMLTextAreaElement,
    React.TextareaHTMLAttributes<HTMLTextAreaElement>
  >(function MockTextarea(props, ref) {
    return <textarea ref={ref} {...props} />;
  }),
}));

jest.mock("@/components/chat/model-effort-menu", () => ({
  ModelEffortMenu: (props: Record<string, unknown>) => mockModelEffortMenu(props),
}));

jest.mock("@/components/ui/dialog", () => ({
  Dialog: ({
    children,
    open,
  }: {
    children: React.ReactNode;
    open?: boolean;
    onOpenChange?: (open: boolean) => void;
  }) => (open ? <div>{children}</div> : null),
  DialogContent: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
  DialogDescription: ({ children }: { children?: React.ReactNode }) => <div>{children}</div>,
  DialogFooter: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
  DialogHeader: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
  DialogTitle: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
}));

jest.mock("@/components/chat/message-info-icon", () => ({
  MessageInfoIcon: () => null,
}));

jest.mock("@/components/chat/image-attachments", () => ({
  ImageAttachments: () => null,
  MessageImage: () => null,
}));

jest.mock("@/components/thinking-indicator", () => ({
  ThinkingIndicator: () => null,
}));

jest.mock("@/components/streaming-message", () => ({
  StreamingMessage: () => null,
}));

jest.mock("@/components/chat/message-content", () => ({
  MessageContent: ({ text }: { text: string }) => <div>{text}</div>,
}));

jest.mock("@/components/chat/work-log-narration", () => ({
  WorkLogNarration: ({ children }: { children: string }) => <div>{children}</div>,
}));

jest.mock("@/components/chat/tool-activity-group", () => ({
  ToolActivityGroup: () => null,
}));

jest.mock("@/components/chat/tool-activity-timeline-group", () => ({
  ToolActivityTimelineGroup: () => null,
}));

jest.mock("@/components/chat/setup-connection-tool-call", () => ({
  SetupConnectionToolCall: () => null,
}));

beforeAll(() => {
  Object.defineProperty(window.HTMLElement.prototype, "scrollIntoView", {
    configurable: true,
    value: jest.fn(),
  });
});

beforeEach(() => {
  window.localStorage.clear();
  mockUseFeatureFlag.mockReturnValue(false);
  mockStartSessionVoice.mockReset();
  mockEndSessionVoice.mockReset();
  mockRefetchParticipants.mockReset();
  mockParticipants.length = 0;
  mockAgents.length = 0;
  mockModels.length = 0;
  mockSessionContext.llmModelLoading = false;
});

describe("ChatPanel compaction divider", () => {
  beforeEach(() => {
    jest.clearAllMocks();
    mockModelEffortMenu.mockClear();
    mockExecuteSessionCommand.mockReset();
    mockSessionContext.chatEvents = [];
    mockSessionContext.llmModel = availableDefaultModel;
    mockSessionContext.reasoningEffort = "";
    mockSessionContext.sessionId = "session-1";
    mockUseSessionCommands.mockReturnValue({ data: { commands: [] } });
  });

  it("renders compaction divider without strategy when strategy is none", () => {
    const compactedEvent = {
      id: "evt-compacted-2",
      type: "context.compacted",
      session_id: "session-1",
      ts: new Date().toISOString(),
      context: { turn_id: "turn-1" },
      data: {
        strategy_used: "none",
        messages_before: 20,
        messages_after: 20,
        duration_ms: 0,
        steps: [],
      },
    };
    mockSessionContext.chatEvents = [compactedEvent];

    render(<ChatPanel />);

    expect(screen.getByText(/Context compacted/)).toBeInTheDocument();
    expect(screen.queryByText(/20 → 20 messages/)).not.toBeInTheDocument();
    // Should NOT show "none" as a strategy
    expect(screen.queryByText(/· none/)).not.toBeInTheDocument();
  });
});

describe("ChatPanel compaction lifecycle", () => {
  it("closes progress on skipped reduction and reports failures safely", () => {
    const started = {
      id: "context-start",
      type: "context.compacting",
      session_id: "session-1",
      ts: new Date().toISOString(),
      context: { turn_id: "turn-1" },
      data: { strategy: "auto", messages_before: 120 },
    };
    mockSessionContext.chatEvents = [started];
    const { rerender } = render(<ChatPanel />);
    expect(screen.getByText("Compacting context…")).toBeInTheDocument();
    mockSessionContext.chatEvents = [
      started,
      {
        ...started,
        id: "context-skip",
        type: "context.compaction.skipped",
        data: { strategy: "auto", messages_before: 120 },
      },
    ];
    rerender(<ChatPanel />);
    expect(screen.queryByText("Compacting context…")).not.toBeInTheDocument();
    mockSessionContext.chatEvents = [
      started,
      {
        ...started,
        id: "context-failed",
        type: "context.compaction.failed",
        data: { strategy: "auto", messages_before: 120, error: "provider-private-error" },
      },
    ];
    rerender(<ChatPanel />);
    expect(
      screen.getByText("Compaction failed. Previous history was retained."),
    ).toBeInTheDocument();
    expect(screen.queryByText("provider-private-error")).not.toBeInTheDocument();
  });
});

describe("ChatPanel model change divider", () => {
  beforeEach(() => {
    jest.clearAllMocks();
    mockExecuteSessionCommand.mockReset();
    mockSessionContext.chatEvents = [];
    mockSessionContext.llmModel = availableDefaultModel;
    mockSessionContext.reasoningEffort = "";
    mockSessionContext.sessionId = "session-1";
    mockUseSessionCommands.mockReturnValue({ data: { commands: [] } });
  });

  const modelChangedEvent = (id: string, data: Record<string, unknown>) => ({
    id,
    type: "session.model.changed",
    session_id: "session-1",
    ts: new Date().toISOString(),
    context: { turn_id: "turn-1" },
    data,
  });

  it("names both models in the transcript", () => {
    mockSessionContext.chatEvents = [
      modelChangedEvent("evt-model-changed-1", {
        previous_model_id: "model_1",
        previous_model_name: "sol-1",
        model_id: "model_2",
        model_name: "terra-1",
      }),
    ];

    render(<ChatPanel />);

    expect(screen.getByText("Model changed from sol-1 to terra-1")).toBeInTheDocument();
  });

  it("prefers the org's display name over the name the event captured", () => {
    mockModels.push(
      { ...availableDefaultModel, id: "model_1", display_name: "GPT-5.6 Sol" },
      {
        ...availableDefaultModel,
        id: "model_2",
        display_name: "GPT-5.6 Terra",
      },
    );
    mockSessionContext.chatEvents = [
      modelChangedEvent("evt-model-changed-1", {
        previous_model_id: "model_1",
        previous_model_name: "sol-1",
        model_id: "model_2",
        model_name: "terra-1",
      }),
    ];

    render(<ChatPanel />);

    expect(screen.getByText("Model changed from GPT-5.6 Sol to GPT-5.6 Terra")).toBeInTheDocument();
  });

  it("falls back to the model id when the previous name is unknown", () => {
    mockSessionContext.chatEvents = [
      modelChangedEvent("evt-model-changed-1", {
        previous_model_id: "model_1",
        model_id: "model_2",
        model_name: "terra-1",
      }),
    ];

    render(<ChatPanel />);

    expect(screen.getByText("Model changed from model_1 to terra-1")).toBeInTheDocument();
  });

  it("collapses a repeated marker from a retried turn", () => {
    const change = {
      previous_model_id: "model_1",
      previous_model_name: "sol-1",
      model_id: "model_2",
      model_name: "terra-1",
    };
    mockSessionContext.chatEvents = [
      modelChangedEvent("evt-model-changed-1", change),
      modelChangedEvent("evt-model-changed-2", change),
    ];

    render(<ChatPanel />);

    expect(screen.getAllByText("Model changed from sol-1 to terra-1")).toHaveLength(1);
  });

  it("still renders a switch back to the earlier model", () => {
    mockSessionContext.chatEvents = [
      modelChangedEvent("evt-model-changed-1", {
        previous_model_id: "model_1",
        previous_model_name: "sol-1",
        model_id: "model_2",
        model_name: "terra-1",
      }),
      modelChangedEvent("evt-model-changed-2", {
        previous_model_id: "model_2",
        previous_model_name: "terra-1",
        model_id: "model_1",
        model_name: "sol-1",
      }),
    ];

    render(<ChatPanel />);

    expect(screen.getByText("Model changed from sol-1 to terra-1")).toBeInTheDocument();
    expect(screen.getByText("Model changed from terra-1 to sol-1")).toBeInTheDocument();
  });
});

describe("ChatPanel placeholder", () => {
  beforeEach(() => {
    jest.clearAllMocks();
    mockHasImages = false;
    mockHasFiles = false;
    mockExecuteSessionCommand.mockReset();
    mockSessionContext.chatEvents = [];
    mockSessionContext.llmModel = availableDefaultModel;
    mockSessionContext.reasoningEffort = "";
    mockSessionContext.chatSends.submit.mockReset();
    mockSessionContext.chatSends.submit.mockResolvedValue({ id: "message-1" });
    mockUseSessionCommands.mockReturnValue({ data: { commands: [] } });
  });

  it("does not advertise slash commands when none are available", () => {
    mockUseSessionCommands.mockReturnValue({ data: { commands: [] } });

    render(<ChatPanel />);

    expect(screen.getByPlaceholderText("Type a message... (Enter to send)")).toBeInTheDocument();
    expect(screen.getByPlaceholderText("Type a message... (Enter to send)")).toHaveAccessibleName(
      "Type a message... (Enter to send)",
    );
    expect(
      screen.queryByPlaceholderText("Type a message or / for commands... (Enter to send)"),
    ).not.toBeInTheDocument();
  });

  it("does not submit while the default model is unavailable", async () => {
    mockSessionContext.llmModel = null;
    mockSessionContext.llmModelLoading = false;

    render(<ChatPanel />);

    const textarea = screen.getByPlaceholderText("Type a message... (Enter to send)");
    fireEvent.change(textarea, { target: { value: "hello" } });
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter" });

    expect(mockSessionContext.chatSends.submit).not.toHaveBeenCalled();
    expect(screen.getByText(/Choose a model/)).toBeInTheDocument();
  });

  it("locks the composer while no model is available", () => {
    mockSessionContext.llmModel = null;
    mockSessionContext.llmModelLoading = false;

    render(<ChatPanel />);

    expect(screen.getByRole("combobox")).toBeDisabled();
    expect(
      screen.getByRole("button", {
        name: "Attach images (PNG, JPEG, GIF, WebP)",
      }),
    ).toBeDisabled();
  });

  it("waits for default model resolution before enabling submission", () => {
    mockSessionContext.llmModel = null;
    mockSessionContext.llmModelLoading = true;

    const { container } = render(<ChatPanel />);

    fireEvent.change(screen.getByRole("combobox"), {
      target: { value: "hello" },
    });

    expect(screen.getByText("Checking model availability…")).toBeInTheDocument();
    expect(container.querySelector('button[type="submit"]')).toBeDisabled();
  });

  it("keeps the composer usable while model availability is still loading", () => {
    mockSessionContext.llmModel = null;
    mockSessionContext.llmModelLoading = true;

    render(<ChatPanel />);

    expect(screen.getByRole("combobox")).not.toBeDisabled();
  });

  it("sends an explicit model when no default is available", async () => {
    mockSessionContext.llmModel = null;
    mockModels.push({ ...availableDefaultModel, id: "model-explicit" });
    mockModelEffortMenu.mockImplementationOnce((props: Record<string, unknown>) => (
      <button
        type="button"
        onClick={() => (props.onModelChange as (id: string) => void)("model-explicit")}
      >
        Choose explicit model
      </button>
    ));
    mockSessionContext.chatSends.submit.mockResolvedValueOnce(undefined);

    render(<ChatPanel />);
    fireEvent.click(screen.getByRole("button", { name: "Choose explicit model" }));
    const textarea = screen.getByRole("combobox");
    fireEvent.change(textarea, { target: { value: "hello" } });
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter" });

    await waitFor(() =>
      expect(mockSessionContext.chatSends.submit).toHaveBeenCalledWith({
        text: "hello",
        images: [],
        files: [],
        controls: {
          hints: {
            setup_connection: true,
            url_elicitation: true,
            ask_user: true,
          },
          locale: "en-US",
          model_id: "model-explicit",
        },
        addressedParticipantId: null,
      }),
    );
  });

  it("does not submit a stale explicit model that is no longer enabled", async () => {
    mockSessionContext.llmModel = null;
    mockModels.push({
      ...availableDefaultModel,
      id: "model-disabled",
      enabled: false,
    });
    window.localStorage.setItem(
      "everruns:chat:model-selection:agent-1:session-1",
      "model-disabled",
    );

    render(<ChatPanel />);

    const textarea = screen.getByRole("combobox");
    fireEvent.change(textarea, { target: { value: "hello" } });
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter" });

    expect(mockSessionContext.chatSends.submit).not.toHaveBeenCalled();
    expect(screen.getByText(/Choose a model/)).toBeInTheDocument();
  });

  it.each(["image", "file"])("advertises interactive cards with a %s attachment", async (kind) => {
    mockHasImages = kind === "image";
    mockHasFiles = kind === "file";

    render(<ChatPanel />);
    const textarea = screen.getByRole("combobox");
    fireEvent.change(textarea, {
      target: { value: "Ask me which guide to use" },
    });
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter" });

    await waitFor(() =>
      expect(mockSessionContext.chatSends.submit).toHaveBeenCalledWith({
        text: "Ask me which guide to use",
        images: mockHasImages ? [{ imageId: "image-1" }] : [],
        files: mockHasFiles ? [{ fileId: "file-1" }] : [],
        controls: {
          locale: "en-US",
          hints: {
            setup_connection: true,
            url_elicitation: true,
            ask_user: true,
          },
        },
        addressedParticipantId: null,
      }),
    );
  });

  it("keeps slash command hint when commands are available", () => {
    mockUseSessionCommands.mockReturnValue({
      data: {
        commands: [
          {
            name: "clear",
            description: "Clear the session",
            source: "system",
          },
        ],
      },
    });

    render(<ChatPanel />);

    expect(
      screen.getByPlaceholderText("Type a message or / for commands... (Enter to send)"),
    ).toBeInTheDocument();
  });

  it("addresses a message through an in-composer participant mention", async () => {
    mockParticipants.push(
      {
        id: "part_host",
        session_id: "session-1",
        principal_id: "principal-host",
        agent_id: "agent-1",
        display_name: "Host",
        kind: "agent",
        role: "host",
        joined_at: "2026-01-01T00:00:00Z",
      },
      {
        id: "part_guest_123456",
        session_id: "session-1",
        principal_id: "principal-guest",
        agent_id: "agent-2",
        display_name: "Researcher",
        kind: "agent",
        role: "member",
        joined_at: "2026-01-01T00:00:00Z",
      },
    );
    mockSessionContext.chatSends.submit.mockResolvedValueOnce(undefined);

    render(<ChatPanel />);

    const textarea = screen.getByPlaceholderText("Type a message... (Enter to send)");
    fireEvent.change(textarea, { target: { value: "@", selectionStart: 1 } });

    expect(screen.getByRole("listbox", { name: "Address a participant" })).toBeInTheDocument();
    expect(screen.getByRole("option", { name: /Researcher/ })).toBeInTheDocument();
    expect(screen.queryByRole("option", { name: /Host/ })).not.toBeInTheDocument();

    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter" });
    expect(screen.getByTestId("participant-mention-token")).toHaveTextContent("Researcher");

    fireEvent.change(textarea, {
      target: { value: "Summarize the findings", selectionStart: 22 },
    });
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter" });

    await waitFor(() =>
      expect(mockSessionContext.chatSends.submit).toHaveBeenCalledWith({
        text: "Summarize the findings",
        images: [],
        files: [],
        controls: {
          hints: {
            setup_connection: true,
            url_elicitation: true,
            ask_user: true,
          },
          locale: "en-US",
        },
        addressedParticipantId: "part_guest_123456",
      }),
    );
    await waitFor(() =>
      expect(screen.queryByTestId("participant-mention-token")).not.toBeInTheDocument(),
    );
    expect(mockRefetchParticipants).toHaveBeenCalledTimes(1);
  });

  it("disambiguates duplicate participant display names and supports mention removal", () => {
    mockParticipants.push(
      {
        id: "part_guest_aaaaaa",
        session_id: "session-1",
        principal_id: "principal-a",
        display_name: "Helper",
        kind: "agent",
        role: "member",
        joined_at: "2026-01-01T00:00:00Z",
      },
      {
        id: "part_guest_bbbbbb",
        session_id: "session-1",
        principal_id: "principal-b",
        display_name: "Helper",
        kind: "agent",
        role: "member",
        joined_at: "2026-01-01T00:00:00Z",
      },
    );

    render(<ChatPanel />);

    const textarea = screen.getByPlaceholderText("Type a message... (Enter to send)");
    fireEvent.change(textarea, {
      target: { value: "@help", selectionStart: 5 },
    });
    fireEvent.click(screen.getByRole("option", { name: /Helper \(bbbbbb\)/ }));

    expect(screen.getByTestId("participant-mention-token")).toHaveTextContent("Helper (bbbbbb)");
    fireEvent.keyDown(textarea, { key: "Backspace", code: "Backspace" });
    expect(screen.queryByTestId("participant-mention-token")).not.toBeInTheDocument();
  });

  it("shows mention empty states without interfering with slash commands", () => {
    mockUseSessionCommands.mockReturnValue({
      data: {
        commands: [{ name: "clear", description: "Clear the session", source: "system" }],
      },
    });

    render(<ChatPanel />);

    const textarea = screen.getByPlaceholderText(
      "Type a message or / for commands... (Enter to send)",
    );
    fireEvent.change(textarea, { target: { value: "@", selectionStart: 1 } });
    expect(screen.getByText("No participants available")).toBeInTheDocument();

    fireEvent.keyDown(textarea, { key: "Escape", code: "Escape" });
    expect(screen.queryByText("No participants available")).not.toBeInTheDocument();

    fireEvent.change(textarea, { target: { value: "/", selectionStart: 1 } });
    expect(
      screen.queryByRole("listbox", { name: "Address a participant" }),
    ).not.toBeInTheDocument();
  });

  it("opens the command menu when discovery finishes after slash is typed", async () => {
    let commandData: { data?: { commands: Array<Record<string, unknown>> } } = {};
    mockUseSessionCommands.mockImplementation(() => commandData);
    const { rerender } = render(<ChatPanel />);
    fireEvent.change(screen.getByRole("combobox"), { target: { value: "/" } });

    commandData = {
      data: {
        commands: [
          {
            name: "btw",
            description: "Ask a side question",
            source: "system",
          },
        ],
      },
    };
    rerender(<ChatPanel />);

    expect(await screen.findByRole("option", { name: /\/btw/ })).toBeInTheDocument();
  });

  it("drives one combined model/effort menu with reasoning support from the active model", () => {
    mockUseSessionCommands.mockReturnValue({ data: { commands: [] } });
    mockSessionContext.llmModel = {
      id: "model-1",
      provider_id: "provider-1",
      model_id: "gpt-5.4",
      display_name: "GPT-5.4",
      capabilities: ["chat"],
      enabled: true,
      healthy: true,
      created_at: "2025-01-01T00:00:00Z",
      updated_at: "2025-01-01T00:00:00Z",
      provider_name: "OpenAI",
      provider_type: "openai",
      is_favorite: false,
      profile: {
        name: "GPT-5.4",
        family: "gpt-5",
        attachment: false,
        reasoning: true,
        temperature: true,
        tool_call: true,
        structured_output: true,
        open_weights: false,
        reasoning_effort: {
          default: "medium",
          values: [{ value: "medium", name: "Medium" }],
        },
      },
    };

    render(<ChatPanel />);

    expect(mockModelEffortMenu).toHaveBeenCalled();
    const props = mockModelEffortMenu.mock.calls.at(-1)?.[0];
    expect(props?.supportsReasoning).toBe(true);
    expect(props?.modelTriggerLabel).toBe("Default · GPT-5.4");
    expect(Array.isArray(props?.recentModels)).toBe(true);
  });

  it("executes /btw without sending a chat message and shows the overlay answer", async () => {
    mockUseSessionCommands.mockReturnValue({
      data: {
        commands: [
          {
            name: "btw",
            description: "Ask a side question",
            source: "system",
            args: [
              {
                name: "question",
                description: "The side question",
                required: true,
              },
            ],
          },
        ],
      },
    });
    mockExecuteSessionCommand.mockResolvedValue({
      success: true,
      message: "Side answer",
    });

    render(<ChatPanel />);

    const textarea = screen.getByPlaceholderText(
      "Type a message or / for commands... (Enter to send)",
    );
    fireEvent.change(textarea, {
      target: { value: "/btw why is this running" },
    });
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter" });

    await waitFor(() =>
      expect(mockExecuteSessionCommand).toHaveBeenCalledWith("session-1", {
        name: "btw",
        arguments: "why is this running",
        controls: {
          hints: {
            setup_connection: true,
            url_elicitation: true,
            ask_user: true,
          },
          locale: "en-US",
        },
      }),
    );

    expect(mockSessionContext.chatSends.submit).not.toHaveBeenCalled();
    expect(await screen.findByText("Side answer")).toBeInTheDocument();
    expect(screen.getByText("/btw")).toBeInTheDocument();
  });

  it("contains command execution errors without breaking later messages", async () => {
    mockUseSessionCommands.mockReturnValue({
      data: {
        commands: [
          {
            name: "btw",
            description: "Ask a side question",
            source: "system",
            args: [
              {
                name: "question",
                description: "The side question",
                required: true,
              },
            ],
          },
        ],
      },
    });
    mockExecuteSessionCommand.mockRejectedValue(new Error("private provider diagnostic"));
    mockSessionContext.chatSends.submit.mockResolvedValue({ id: "message-1" });

    render(<ChatPanel />);
    const textarea = screen.getByRole("combobox");
    fireEvent.change(textarea, { target: { value: "/btw question" } });
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter" });

    expect(await screen.findByText("Command execution failed. Try again.")).toBeInTheDocument();
    expect(screen.queryByText("private provider diagnostic")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));

    fireEvent.change(textarea, { target: { value: "ordinary message" } });
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter" });
    await waitFor(() => expect(mockSessionContext.chatSends.submit).toHaveBeenCalled());
  });

  it("fills a required system command from the menu and waits for arguments", async () => {
    mockUseSessionCommands.mockReturnValue({
      data: {
        commands: [
          {
            name: "btw",
            description: "Ask a side question",
            source: "system",
            args: [
              {
                name: "question",
                description: "The side question",
                required: true,
              },
            ],
          },
        ],
      },
    });

    render(<ChatPanel />);
    const textarea = screen.getByRole("combobox");
    fireEvent.change(textarea, { target: { value: "/" } });
    fireEvent.click(await screen.findByRole("option", { name: /\/btw/ }));

    expect(textarea).toHaveValue("/btw ");
    expect(textarea).toHaveFocus();
    expect(mockExecuteSessionCommand).not.toHaveBeenCalled();

    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter" });
    expect(textarea).toHaveValue("/btw ");
    expect(mockExecuteSessionCommand).not.toHaveBeenCalled();
  });

  it("fills a skill command and sends it through ordinary message semantics", async () => {
    mockUseSessionCommands.mockReturnValue({
      data: {
        commands: [
          {
            name: "review",
            description: "Review the current work",
            source: "skill",
          },
        ],
      },
    });
    mockSessionContext.chatSends.submit.mockResolvedValue({ id: "message-1" });

    render(<ChatPanel />);
    const textarea = screen.getByRole("combobox");
    fireEvent.change(textarea, { target: { value: "/" } });
    fireEvent.click(await screen.findByRole("option", { name: /\/review/ }));
    expect(textarea).toHaveValue("/review ");

    fireEvent.change(textarea, { target: { value: "/review inspect this" } });
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter" });
    await waitFor(() =>
      expect(mockSessionContext.chatSends.submit).toHaveBeenCalledWith({
        text: "/review inspect this",
        images: [],
        files: [],
        controls: {
          hints: {
            setup_connection: true,
            url_elicitation: true,
            ask_user: true,
          },
          locale: "en-US",
        },
        addressedParticipantId: null,
      }),
    );
    expect(mockExecuteSessionCommand).not.toHaveBeenCalled();
  });

  it("keeps ordinary messages working when command discovery fails", async () => {
    mockUseSessionCommands.mockReturnValue({
      data: undefined,
      error: new Error("command discovery unavailable"),
    });
    mockSessionContext.chatSends.submit.mockResolvedValue({ id: "message-1" });

    render(<ChatPanel />);
    const textarea = screen.getByPlaceholderText("Type a message... (Enter to send)");
    fireEvent.change(textarea, { target: { value: "hello" } });
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter" });

    await waitFor(() => expect(mockSessionContext.chatSends.submit).toHaveBeenCalled());
  });

  it("clears composer state when the resolved session is replaced", async () => {
    mockUseSessionCommands.mockReturnValue({ data: { commands: [] } });
    const { rerender } = render(<ChatPanel />);
    const textarea = screen.getByRole("combobox");
    fireEvent.change(textarea, { target: { value: "stale draft" } });

    mockSessionContext.sessionId = "session-2";
    rerender(<ChatPanel />);

    await waitFor(() => expect(screen.getByRole("combobox")).toHaveValue(""));
    expect(mockUseSessionCommands).toHaveBeenLastCalledWith("session-2");
  });

  it("renders a chat error alert for failed turns", () => {
    mockSessionContext.chatEvents = [
      failedTurn("turn-1", {
        error: "backend temporarily unavailable",
        error_code: "dependency_unavailable",
      }),
    ];

    render(<ChatPanel />);

    expect(screen.getByText("The agent could not reply")).toBeInTheDocument();
    expect(
      screen.getByText(
        "This chat's agent or harness was archived or deleted, so it cannot run. Restore it, or start a chat with another agent.",
      ),
    ).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Start a new chat" })).toHaveAttribute(
      "href",
      "/chats/new",
    );
    expect(screen.queryByText("backend temporarily unavailable")).not.toBeInTheDocument();
  });

  it("links the page that fixes a failure only for people who can change it", () => {
    mockSessionContext.chatEvents = [
      failedTurn("turn-1", {
        error: "credit_balance_exhausted",
        error_code: "provider_quota_exhausted",
      }),
    ];

    const { unmount } = render(<ChatPanel />);

    expect(screen.getByText("The agent could not reply")).toBeInTheDocument();
    expect(screen.queryByText(/Try sending your message again/)).not.toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Open providers" })).toHaveAttribute(
      "href",
      "/models/providers",
    );
    unmount();

    mockIsAdmin = false;
    try {
      render(<ChatPanel />);
      expect(screen.getByText(/Add credits/)).toBeInTheDocument();
      expect(screen.queryByRole("link", { name: "Open providers" })).not.toBeInTheDocument();
    } finally {
      mockIsAdmin = true;
    }
  });

  it("shows the reference of a server failure and opens the trace", () => {
    mockSessionContext.chatEvents = [
      failedTurn("turn_abc", {
        error: "Something failed on the server.",
        error_code: "processing_error",
        error_fields: { reference: "turn_abc", retryable: false },
      }),
    ];

    render(<ChatPanel />);

    expect(screen.getByText(/sending the message again will not help/)).toBeInTheDocument();
    expect(screen.getByText("turn_abc")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Open the trace" })).toHaveAttribute(
      "href",
      `/sessions/${mockSessionContext.sessionId}/trace`,
    );
  });

  it("renders one alert when an error message and turn failure describe the same turn", () => {
    const context = { turn_id: "turn-1", input_message_id: "message-1" };
    mockSessionContext.chatEvents = [
      {
        id: "evt-error-message-1",
        type: "output.message.completed",
        session_id: "session-1",
        ts: new Date().toISOString(),
        context,
        data: {
          message: {
            id: "message-2",
            role: "agent",
            content: [{ type: "text", text: "Provider quota exhausted" }],
          },
          error_code: "provider_quota_exhausted",
        },
      },
      {
        id: "evt-failed-1",
        type: "turn.failed",
        session_id: "session-1",
        ts: new Date().toISOString(),
        context,
        data: {
          turn_id: "turn-1",
          error: "Provider quota exhausted",
          error_code: "provider_quota_exhausted",
        },
      },
    ];
    mockSessionContext.getMessageText.mockReturnValue(
      "The AI provider account is out of credits or quota. Add credits or raise the provider account limits to continue.",
    );

    render(<ChatPanel />);

    expect(screen.getAllByRole("alert")).toHaveLength(1);
    expect(
      screen.getByText("The AI provider account is out of credits or quota.", {
        exact: false,
      }),
    ).toBeInTheDocument();
  });

  it("hides raw failed turn diagnostics when no structured error code is available", () => {
    mockSessionContext.chatEvents = [
      {
        id: "evt-failed-raw-1",
        type: "turn.failed",
        session_id: "session-1",
        ts: new Date().toISOString(),
        context: { turn_id: "turn-1" },
        data: {
          turn_id: "turn-1",
          error: "provider token leaked in diagnostic payload",
        },
      },
    ];

    render(<ChatPanel />);

    expect(screen.getByText("The agent could not reply")).toBeInTheDocument();
    expect(screen.getByText("Message failed.")).toBeInTheDocument();
    expect(
      screen.queryByText("provider token leaked in diagnostic payload"),
    ).not.toBeInTheDocument();
  });

  it("clears the composer on Enter, before the server answers", async () => {
    mockSessionContext.chatSends.submit.mockReturnValueOnce(new Promise(() => undefined));

    render(<ChatPanel />);

    const textarea = screen.getByPlaceholderText("Type a message... (Enter to send)");
    fireEvent.change(textarea, { target: { value: "hello" } });
    fireEvent.keyDown(textarea, { key: "Enter", code: "Enter" });

    await waitFor(() => expect(textarea).toHaveValue(""));
    expect(mockSessionContext.chatSends.submit).toHaveBeenCalledTimes(1);
  });

  it("gives a draft's first send beside a page the same page context as later sends", async () => {
    const onDraftSubmit = jest.fn().mockResolvedValue(undefined);
    const draft = { binding: "agent_1", revision: "v1", dirty: false, writable: true };
    const mode: ChatModeState = {
      open: true,
      setOpen: jest.fn(),
      page: { route: "/agents/agent_1", label: "Agent" },
      pageAdapter: { describe: () => draft, read: jest.fn(), patch: jest.fn() },
      pageContainer: { current: null },
      registerPage: () => () => {},
      actions: [
        { id: "a1", label: "Opened Agent", page: { route: "/agents/agent_1", label: "Agent" } },
      ],
      recordAction: jest.fn(),
    };
    const send = (pageAware: boolean) => {
      const view = render(
        <ChatModeContext.Provider value={mode}>
          <ChatPanel pageAware={pageAware} onDraftSubmit={onDraftSubmit} />
        </ChatModeContext.Provider>,
      );
      const textarea = screen.getByPlaceholderText(/^Type a message/);
      fireEvent.change(textarea, { target: { value: "hello" } });
      fireEvent.keyDown(textarea, { key: "Enter", code: "Enter" });
      return view;
    };

    send(true).unmount();
    await waitFor(() => expect(onDraftSubmit).toHaveBeenCalledTimes(1));
    expect(onDraftSubmit.mock.calls[0][4]).toEqual({
      page_context: { route: "/agents/agent_1", label: "Agent", draft },
      page_actions: mode.actions,
    });

    // A draft outside a page (/chats/new) sends no page context.
    send(false);
    await waitFor(() => expect(onDraftSubmit).toHaveBeenCalledTimes(2));
    expect(onDraftSubmit.mock.calls[1][4]).toBeUndefined();
    expect(mockSessionContext.chatSends.submit).not.toHaveBeenCalled();
  });

  it("reports a failed send on its row with Retry", () => {
    mockSessionContext.chatSends.pending = [
      {
        clientId: "c1",
        text: "hello",
        images: [],
        files: [],
        phase: "failed",
        sentAtMs: 0,
      },
    ];
    try {
      render(<ChatPanel />);

      expect(screen.getByText("Not delivered")).toBeInTheDocument();
      fireEvent.click(screen.getByRole("button", { name: /Retry/ }));
      expect(mockSessionContext.chatSends.retry).toHaveBeenCalledWith("c1");
    } finally {
      mockSessionContext.chatSends.pending = [];
    }
  });

  it("gives the text back when Stop takes back a send before it is delivered", () => {
    mockSessionContext.chatSends.busy = true;
    mockSessionContext.chatSends.stop.mockReturnValueOnce({
      text: "hello again",
    } as never);
    try {
      render(<ChatPanel />);

      fireEvent.click(screen.getByTitle("Cancel current turn"));

      expect(screen.getByPlaceholderText("Type a message... (Enter to send)")).toHaveValue(
        "hello again",
      );
      expect(mockSessionContext.cancelCurrentTurn.mutate).not.toHaveBeenCalled();
    } finally {
      mockSessionContext.chatSends.busy = false;
    }
  });

  it("shows an actionable microphone permission error without starting voice", async () => {
    const getUserMedia = jest
      .fn()
      .mockRejectedValue(new DOMException("Permission denied", "NotAllowedError"));
    Object.defineProperty(navigator, "mediaDevices", {
      configurable: true,
      value: { getUserMedia },
    });
    Object.defineProperty(globalThis, "RTCPeerConnection", {
      configurable: true,
      value: class MockRTCPeerConnection {},
    });
    mockUseFeatureFlag.mockReturnValue(true);

    render(<ChatPanel />);

    fireEvent.click(screen.getByTitle("Start voice session"));

    expect(await screen.findByText("The agent could not reply")).toBeInTheDocument();
    expect(
      screen.getByText("Check your browser microphone permissions, then try starting voice again."),
    ).toBeInTheDocument();
    expect(
      screen.getByText(
        "Microphone access is blocked. Allow microphone access in your browser settings and try again.",
      ),
    ).toBeInTheDocument();
    expect(mockStartSessionVoice).not.toHaveBeenCalled();
  });

  it("shows a provider setup voice error for backend failures", async () => {
    const getUserMedia = jest.fn().mockResolvedValue({
      getTracks: () => [{ stop: jest.fn() }],
    });
    class MockRTCPeerConnection {
      ontrack: ((event: { streams: MediaStream[] }) => void) | null = null;
      addTrack = jest.fn();
      close = jest.fn();
      createOffer = jest.fn().mockResolvedValue({ type: "offer", sdp: "local-sdp" });
      setLocalDescription = jest.fn();
      setRemoteDescription = jest.fn();
    }
    Object.defineProperty(navigator, "mediaDevices", {
      configurable: true,
      value: { getUserMedia },
    });
    Object.defineProperty(globalThis, "RTCPeerConnection", {
      configurable: true,
      value: MockRTCPeerConnection,
    });
    mockUseFeatureFlag.mockReturnValue(true);
    mockStartSessionVoice.mockRejectedValue(new ApiError(502, "Bad Gateway", "Bad gateway"));

    render(<ChatPanel />);

    fireEvent.click(screen.getByTitle("Start voice session"));

    expect(await screen.findByText("The agent could not reply")).toBeInTheDocument();
    expect(screen.getByText("Voice service is unavailable.")).toBeInTheDocument();
    expect(
      screen.getByText(
        "The voice service could not start a realtime call. Check provider configuration, then try again.",
      ),
    ).toBeInTheDocument();
    expect(
      screen.queryByText(
        "Check your browser microphone permissions, then try starting voice again.",
      ),
    ).not.toBeInTheDocument();
  });

  it("keeps the stop control enabled when the active model becomes unavailable", async () => {
    mockSessionContext.sessionId = "session-1";
    const stopTrack = jest.fn();
    const getUserMedia = jest.fn().mockResolvedValue({
      getTracks: () => [{ stop: stopTrack }],
    });
    const close = jest.fn();
    class MockRTCPeerConnection {
      ontrack: ((event: { streams: MediaStream[] }) => void) | null = null;
      addTrack = jest.fn();
      close = close;
      createOffer = jest.fn().mockResolvedValue({ type: "offer", sdp: "local-sdp" });
      setLocalDescription = jest.fn();
      setRemoteDescription = jest.fn();
    }
    Object.defineProperty(navigator, "mediaDevices", {
      configurable: true,
      value: { getUserMedia },
    });
    Object.defineProperty(globalThis, "RTCPeerConnection", {
      configurable: true,
      value: MockRTCPeerConnection,
    });
    mockUseFeatureFlag.mockReturnValue(true);
    mockStartSessionVoice.mockResolvedValue({
      answer_sdp: "remote-sdp",
      voice_connection_id: "voice-1",
    });
    mockEndSessionVoice.mockResolvedValue(undefined);

    const { rerender } = render(<ChatPanel />);
    fireEvent.click(screen.getByTitle("Start voice session"));
    const stopButton = await screen.findByTitle("End voice session");
    expect(mockStartSessionVoice).toHaveBeenCalledWith("session-1", {
      sdp: "local-sdp",
    });

    mockSessionContext.llmModel = null;
    rerender(<ChatPanel />);

    expect(stopButton).not.toBeDisabled();
    fireEvent.click(stopButton);

    await waitFor(() => {
      expect(stopTrack).toHaveBeenCalledTimes(1);
      expect(close).toHaveBeenCalledTimes(1);
      expect(mockEndSessionVoice).toHaveBeenCalledWith("session-1", "voice-1", "client_ended");
    });
  });
});

function failedTurn(turnId: string, data: Record<string, unknown>) {
  return {
    id: `evt-failed-${turnId}`,
    type: "turn.failed",
    session_id: "session-1",
    ts: new Date().toISOString(),
    context: { turn_id: turnId },
    data: { turn_id: turnId, ...data },
  };
}

describe("ChatPanel work-log presentation", () => {
  beforeEach(() => {
    mockSessionContext.chatEvents = [
      {
        id: "reason",
        type: "reason.item",
        session_id: "session-1",
        ts: "2026-10-04T12:00:00Z",
        context: { turn_id: "turn-1" },
        data: { turn_id: "turn-1", summary: ["Checked configuration"] },
      },
      {
        id: "act",
        type: "act.started",
        session_id: "session-1",
        ts: "2026-10-04T12:00:01Z",
        context: { turn_id: "turn-1" },
        data: { headline: "Reading files", tool_calls: [] },
      },
    ];
    mockSessionContext.llmModel = availableDefaultModel;
    mockUseSessionCommands.mockReturnValue({ data: { commands: [] } });
  });

  it("keeps human Chats folded by default", () => {
    render(<ChatPanel />);
    expect(screen.getByRole("button", { name: /working/i })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    expect(screen.getAllByText("Checked configuration")).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: /working/i }));
    expect(screen.getAllByText("Checked configuration")).toHaveLength(2);
  });

  it("shows Playground work directly when folding is disabled", () => {
    render(<ChatPanel collapseWorkLog={false} />);
    expect(screen.getByText("Checked configuration")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /working/i })).not.toBeInTheDocument();
  });
});
