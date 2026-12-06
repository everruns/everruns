"use client";

import {
  createContext,
  useContext,
  useState,
  useMemo,
  useCallback,
  useEffect,
  useRef,
  type ReactNode,
} from "react";
import { useAgent, useSession, useEvents, useModel, useSessionResolvedModel } from "@/hooks";
import { cancelTurn } from "@/lib/api/sessions";
import { sendChatMessage } from "@/lib/api/messages";
import { useChatSends, type ChatSends } from "@/hooks/use-chat-sends";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { usePathname } from "next/navigation";
import { isChatThread } from "@/lib/chat-threads";
import { useOrg } from "@/providers/org-provider";
import { AuthContext } from "@/providers/auth-provider";
import { chatRecoveryKey } from "@/lib/chat-recovery";
import { useLocale } from "@/providers/locale-provider";
import type {
  Agent,
  Session,
  SessionStatus,
  Event,
  ModelWithProvider,
  ModelRequestDefaults,
  Controls,
  ReasoningEffort,
  Verbosity,
  ToolCompletedData,
  ToolProgressData,
  ToolReviewedData,
  InputMessageData,
  OutputMessageCompletedData,
  Message,
  TokenUsage,
} from "@/lib/api/types";
import { getTextFromContent, isToolCallPart, getEventData } from "@/lib/api/types";
import { getLocalizedOutputMessageText } from "@/lib/runtime-errors";
import { latestStreamingMessage } from "@/lib/streaming-message-state";
import type { UseMutationResult } from "@tanstack/react-query";
import { useWebMcpTool } from "@/hooks/use-webmcp-tool";
import { useWebMcp } from "@/providers/webmcp-context";
import { queryKeys } from "@/lib/query-keys";
import type { WebMcpToolDefinition } from "@/lib/webmcp/types";
import { ToolReviewsContext } from "@/components/chat/tool-review-mark";
import { McpAppSessionContext } from "@/components/chat/mcp-app-view";

/** Accumulated streamed output for a single tool call */
export interface ToolOutputStreams {
  stdout: string;
  stderr: string;
}

export interface SessionContextValue {
  // IDs
  agentId: string | undefined;
  sessionId: string;
  // Data
  agent: Agent | undefined;
  session: Session | undefined;
  events: Event[] | undefined;
  llmModel: ModelWithProvider | undefined;
  modelRequestDefaults?: ModelRequestDefaults;
  chatEvents: Event[];
  toolResultsMap: Map<string, ToolCompletedData>;
  toolProgressMap: Map<string, ToolProgressData>;
  toolOutputMap: Map<string, ToolOutputStreams>;
  // Loading states
  sessionLoading: boolean;
  llmModelLoading: boolean;
  eventsLoading: boolean;
  // Derived states (updated via SSE)
  effectiveStatus: SessionStatus | undefined;
  liveUsage: TokenUsage | undefined;
  isActive: boolean;
  shouldPoll: boolean;
  supportsReasoning: boolean;
  // Reasoning effort
  reasoningEffort: ReasoningEffort | "";
  setReasoningEffort: (effort: ReasoningEffort | "") => void;
  getReasoningEffortName: (value: string) => string;
  defaultEffortName: string;
  // Verbosity
  verbosity: Verbosity | "";
  setVerbosity: (value: Verbosity | "") => void;
  // Response waiting state
  isWaitingForResponse: boolean;
  setIsWaitingForResponse: (waiting: boolean) => void;
  // Streaming state (for real-time text updates)
  isThinking: boolean;
  streamingText: string | null;
  streamingTurnId: string | null;
  streamingMessageId: string | null;
  /** Current iteration number within the active turn (1-based) */
  streamingIteration: number | null;
  /** Phase of the assistant message currently streaming, when the provider sent one. */
  streamingPhase: "commentary" | "final_answer" | null;
  // Message sending
  sendMessage: UseMutationResult<
    Message,
    Error,
    {
      sessionId: string;
      content: string;
      controls?: Controls;
      addressedParticipantId?: string | null;
    },
    unknown
  >;
  /** Sends from Enter until the event stream carries them (turn status rows). */
  chatSends: ChatSends;
  // Turn cancellation
  cancelCurrentTurn: UseMutationResult<void, Error, void, unknown>;
  // Pagination (load older events on scroll up)
  hasMoreEvents: boolean;
  loadingOlderEvents: boolean;
  loadOlderEvents: () => Promise<void>;
  totalNonDeltaCount: number | undefined;
  // Utility functions
  getMessageText: (data: InputMessageData | OutputMessageCompletedData) => string;
  getToolCalls: (
    data: OutputMessageCompletedData,
  ) => Array<{ id: string; name: string; arguments: Record<string, unknown> }>;
}

export const SessionContext = createContext<SessionContextValue | null>(null);

export function useSessionContext() {
  const context = useContext(SessionContext);
  if (!context) {
    throw new Error("useSessionContext must be used within a SessionProvider");
  }
  return context;
}

interface SessionProviderProps {
  sessionId: string;
  /** Adopted work threads must be reopened before browser-agent mutations too. */
  readOnlyWhenArchived?: boolean;
  /** Opt out of continuous external updates only for client-driven sessions. */
  followIdle?: boolean;
  draftAgent?: Agent;
  draftModel?: ModelWithProvider;
  children: ReactNode;
}

// Session provider that derives agentId from the session (for org-level routes)
export function SessionProvider({
  sessionId,
  children,
  draftAgent,
  draftModel,
  readOnlyWhenArchived = false,
  followIdle = true,
}: SessionProviderProps) {
  const pathname = usePathname();
  const { currentOrg } = useOrg();
  const auth = useContext(AuthContext);
  const webmcp = useWebMcp();
  const { locale } = useLocale();
  const org = currentOrg?.public_id;
  const queryClient = useQueryClient();

  // Fetch session first to get agent_id
  const { data: session, isLoading: sessionLoading } = useSession(sessionId);

  // Derive agentId from session (convert null to undefined)
  const agentId = session?.agent_id ?? draftAgent?.id ?? undefined;

  // Fetch agent using derived agentId
  const { data: loadedAgent, isLoading: agentLoading } = useAgent(agentId ?? "");
  const agent = loadedAgent ?? draftAgent;

  // Track if user has sent a message and is waiting for response
  const [isWaitingForResponse, setIsWaitingForResponse] = useState(false);

  // Track session status locally based on SSE events (no polling needed)
  const [localStatus, setLocalStatus] = useState<SessionStatus | null>(null);

  // Streaming state - tracks real-time text generation
  const [isThinking, setIsThinking] = useState(false);
  const [streamingText, setStreamingText] = useState<string | null>(null);
  const [streamingTurnId, setStreamingTurnId] = useState<string | null>(null);
  const [streamingMessageId, setStreamingMessageId] = useState<string | null>(null);
  const [streamingIteration, setStreamingIteration] = useState<number | null>(null);
  const [streamingPhase, setStreamingPhase] = useState<"commentary" | "final_answer" | null>(null);

  // THREAT[TM-WEB-017]: reject concurrent non-idempotent browser-agent mutations.
  const webMcpActionPendingRef = useRef(false);

  // Cancel turn mutation
  const cancelCurrentTurn = useMutation({
    mutationFn: async () => {
      if (!org) throw new Error("Organization not found");
      await cancelTurn(sessionId);
    },
    onSuccess: () => {
      // Reset waiting state since turn is cancelled
      setIsWaitingForResponse(false);
      // Update local status to idle immediately
      setLocalStatus("idle");
    },
  });

  // The server owns model precedence; the UI resolves only the returned model resource.
  const { data: resolvedModel, isLoading: resolvedModelLoading } =
    useSessionResolvedModel(sessionId);
  const { data: llmModel, isLoading: modelLoading } = useModel(resolvedModel?.model_id ?? "");
  const llmModelLoading = resolvedModelLoading || modelLoading;

  // Fetch events using paginated REST + SSE for real-time streaming
  const {
    data: events,
    isLoading: eventsLoading,
    hasMore: hasMoreEvents,
    loadingOlder: loadingOlderEvents,
    loadOlderEvents,
    totalNonDeltaCount,
  } = useEvents(sessionId, { followIdle });

  const cancelTurnRequest = useCallback(() => cancelTurn(sessionId), [sessionId]);
  const sendChat = useCallback(
    (input: Parameters<typeof sendChatMessage>[1], signal: AbortSignal) =>
      sendChatMessage(sessionId, input, { signal }),
    [sessionId],
  );
  const chatSends = useChatSends({
    sessionId,
    storageKey: auth?.user?.id && org ? chatRecoveryKey(auth.user.id, org, sessionId) : undefined,
    events,
    send: sendChat,
    cancel: cancelTurnRequest,
  });

  // Programmatic sends (A2UI actions, browser agents) go through the same
  // pending-send path as the composer, so they get a status row too.
  const sendMessage = useMutation({
    mutationFn: ({
      content,
      controls,
      addressedParticipantId,
    }: {
      sessionId: string;
      content: string;
      controls?: Controls;
      addressedParticipantId?: string | null;
    }) => chatSends.submit({ text: content, controls, addressedParticipantId }),
  });

  // Update local status from SSE, including pauses that do not idle the session.
  useEffect(() => {
    if (!events || events.length === 0) return;

    // Find the most recent session status event
    for (let i = events.length - 1; i >= 0; i--) {
      const event = events[i];
      if (event.type === "tool.call_requested") {
        setLocalStatus("waiting_for_tool_results");
        setIsWaitingForResponse(false);
        break;
      }
      if (event.type === "session.activated" || event.type === "reason.started") {
        setLocalStatus("active");
        break;
      }
      if (event.type === "session.idled") {
        setLocalStatus("idle");
        // When session becomes idle, user is no longer waiting for response
        setIsWaitingForResponse(false);
        // Also clear thinking/streaming state - session is done
        setIsThinking(false);
        setStreamingText(null);
        setStreamingTurnId(null);
        setStreamingMessageId(null);
        setStreamingPhase(null);
        break;
      }
      if (event.type === "turn.cancelled") {
        // Turn was cancelled - clear thinking state immediately
        setIsWaitingForResponse(false);
        setIsThinking(false);
        setStreamingText(null);
        setStreamingTurnId(null);
        setStreamingMessageId(null);
        setStreamingPhase(null);
        break;
      }
      if (event.type === "turn.failed") {
        // Turn failed - clear optimistic waiting/streaming state immediately.
        setIsWaitingForResponse(false);
        setIsThinking(false);
        setStreamingText(null);
        setStreamingTurnId(null);
        setStreamingMessageId(null);
        setStreamingIteration(null);
        setStreamingPhase(null);
        setLocalStatus("idle");
        break;
      }
    }
  }, [events]);

  // Project streaming state by message_id. A single turn may contain multiple
  // commentary/final assistant messages, each with an independent lifecycle.
  useEffect(() => {
    const streaming = latestStreamingMessage(events ?? []);
    setIsThinking(streaming.isThinking);
    setStreamingText(streaming.text);
    setStreamingTurnId(streaming.turnId);
    setStreamingMessageId(streaming.messageId);
    setStreamingIteration(streaming.iteration);
    setStreamingPhase(streaming.phase);
  }, [events]);

  // Reset local status and streaming state when session changes
  useEffect(() => {
    setLocalStatus(null);
    setIsThinking(false);
    setStreamingText(null);
    setStreamingTurnId(null);
    setStreamingMessageId(null);
    setStreamingIteration(null);
    setStreamingPhase(null);
  }, [sessionId]);

  // Use local status if available, otherwise fall back to session status
  // The current API enum spells this wire value without underscores. Keep the
  // UI state canonical, including when a page opens during an existing wait.
  const serverStatus: string | undefined = session?.status;
  const effectiveStatus =
    localStatus ??
    (serverStatus === "waitingfortoolresults" ? "waiting_for_tool_results" : session?.status);

  // Determine if session is actively processing
  // "active" = turn running, "waiting_for_tool_results" = paused for client-side tool
  const isActive = effectiveStatus === "active" || effectiveStatus === "waiting_for_tool_results";
  // Browser-agent messaging is offered only on a surface that has a composer.
  // Session detail is a read-only recording (EVE-854), so registering these
  // tools there would hand a browser agent a mutation the page itself refuses.
  const isChatSurface =
    !(readOnlyWhenArchived && session?.archived_at) &&
    !!session &&
    isChatThread(session) &&
    (pathname === "/chat" ||
      pathname === "/chats" ||
      pathname === `/chats/${sessionId}` ||
      pathname.startsWith(`/chats/${sessionId}/threads/`) ||
      pathname.endsWith(`/threads/${sessionId}`));
  const canSendWebMcpMessage = effectiveStatus === "idle" || effectiveStatus === "started";

  const sendMessageTool = useMemo<WebMcpToolDefinition>(
    () => ({
      name: "everruns_send_message",
      description: "Send a text message in the Everruns session displayed on this page.",
      inputSchema: {
        type: "object",
        properties: {
          message: { type: "string", description: "Text to send to the session agent." },
        },
        required: ["message"],
        additionalProperties: false,
      },
      annotations: { readOnlyHint: false, destructiveHint: false, idempotentHint: false },
      execute: async (input) => {
        webmcp.assertBinding(webmcp.bindingToken);
        if (!session || session.id !== sessionId || !canSendWebMcpMessage || !isChatSurface) {
          throw new DOMException(
            "The bound session is no longer ready for a message",
            "AbortError",
          );
        }
        if (webMcpActionPendingRef.current || sendMessage.isPending) {
          throw new Error("Another session action is already running");
        }
        if (typeof input.message !== "string" || !input.message.trim()) {
          throw new TypeError("message must be a non-empty string");
        }
        const message = input.message.trim().slice(0, 8_000);
        await webmcp.requestApproval({
          title: "Send this agent message?",
          description: `Send to ${session.title || "this session"}: “${message}” This starts a potentially billable agent turn.`,
          confirmLabel: "Send message",
        });
        webmcp.assertBinding(webmcp.bindingToken);
        webMcpActionPendingRef.current = true;
        try {
          const created = await sendMessage.mutateAsync({ sessionId, content: message });
          return { sent: true, message_id: created.id, session_id: sessionId };
        } finally {
          webMcpActionPendingRef.current = false;
        }
      },
    }),
    [canSendWebMcpMessage, isChatSurface, sendMessage, session, sessionId, webmcp],
  );

  const cancelTurnTool = useMemo<WebMcpToolDefinition>(
    () => ({
      name: "everruns_cancel_turn",
      description:
        "Cancel the currently active turn in the Everruns session displayed on this page.",
      inputSchema: { type: "object", properties: {}, additionalProperties: false },
      annotations: { readOnlyHint: false, destructiveHint: true, idempotentHint: false },
      execute: async () => {
        webmcp.assertBinding(webmcp.bindingToken);
        if (!session || session.id !== sessionId || !isActive || !isChatSurface) {
          throw new DOMException("The bound session no longer has an active turn", "AbortError");
        }
        if (webMcpActionPendingRef.current || cancelCurrentTurn.isPending) {
          throw new Error("Another session action is already running");
        }
        await webmcp.requestApproval({
          title: "Cancel the active turn?",
          description: `Stop the running turn in ${session.title || "this session"}. Partial work may be lost.`,
          confirmLabel: "Cancel turn",
          destructive: true,
        });
        webmcp.assertBinding(webmcp.bindingToken);
        webMcpActionPendingRef.current = true;
        try {
          await cancelCurrentTurn.mutateAsync();
          return { cancelled: true, session_id: sessionId };
        } finally {
          webMcpActionPendingRef.current = false;
        }
      },
    }),
    [cancelCurrentTurn, isActive, isChatSurface, session, sessionId, webmcp],
  );

  useWebMcpTool(sendMessageTool, {
    enabled: isChatSurface && canSendWebMcpMessage,
    scopeKey: `${sessionId}:${effectiveStatus}`,
  });
  useWebMcpTool(cancelTurnTool, {
    enabled: isChatSurface && isActive,
    scopeKey: `${sessionId}:${effectiveStatus}`,
  });

  // shouldPoll is no longer needed - we use SSE events for real-time status
  const shouldPoll = false;

  const [reasoningEffort, setReasoningEffort] = useState<ReasoningEffort | "">("");
  const [verbosity, setVerbosity] = useState<Verbosity | "">("");

  // Filter chat-relevant events
  const chatEvents = useMemo(() => {
    const realChatEvents = events
      ? events.filter(
          (e) =>
            e.type === "input.message" ||
            e.type === "output.message.completed" ||
            e.type === "conversation.message" ||
            e.type === "turn.failed" ||
            e.type === "reason.completed" ||
            e.type === "reason.item" ||
            e.type === "act.started" ||
            e.type === "act.completed" ||
            e.type === "tool.started" ||
            e.type === "tool.progress" ||
            e.type === "tool.completed" ||
            e.type === "tool.call_requested" ||
            e.type === "context.compacted" ||
            e.type === "context.compacting" ||
            e.type === "context.compaction.skipped" ||
            e.type === "context.compaction.failed" ||
            e.type === "session.model.changed",
        )
      : [];

    // Sort by sequence to guarantee correct chronological order regardless of
    // SSE arrival order. Events missing a sequence fall back to timestamp order.
    return realChatEvents.sort((a, b) => {
      const hasSeqA = a.sequence != null && a.sequence >= 0;
      const hasSeqB = b.sequence != null && b.sequence >= 0;
      if (hasSeqA && hasSeqB && a.sequence !== b.sequence) return a.sequence! - b.sequence!;
      if (hasSeqA !== hasSeqB) return hasSeqA ? -1 : 1;
      return a.ts.localeCompare(b.ts);
    });
  }, [events]);

  // Build tool result lookup by tool_call_id
  const toolResultsMap = useMemo(() => {
    const map = new Map<string, ToolCompletedData>();
    if (!events) return map;
    for (const event of events) {
      const data = getEventData(event, "tool.completed");
      if (data) {
        map.set(data.tool_call_id, data);
      }
    }
    return map;
  }, [events]);

  // Auto reviewer verdicts by tool_call_id; the last review of a call wins.
  const toolReviewsMap = useMemo(() => {
    const map = new Map<string, ToolReviewedData>();
    if (!events) return map;
    for (const event of events) {
      const data = getEventData(event, "tool.reviewed");
      if (data) map.set(data.tool_call_id, data);
    }
    return map;
  }, [events]);

  // Build latest tool progress lookup by tool_call_id (keeps last progress per tool)
  const toolProgressMap = useMemo(() => {
    const map = new Map<string, ToolProgressData>();
    if (!events) return map;
    for (const event of events) {
      const data = getEventData(event, "tool.progress");
      if (data) {
        map.set(data.tool_call_id, data);
      }
    }
    return map;
  }, [events]);

  // Accumulate streamed tool output by tool_call_id.
  // Uses chunk arrays and joins once per tool to avoid O(n²) string concatenation.
  const toolOutputMap = useMemo(() => {
    const chunkMap = new Map<string, { stdoutChunks: string[]; stderrChunks: string[] }>();
    if (!events) return new Map<string, ToolOutputStreams>();
    for (const event of events) {
      const data = getEventData(event, "tool.output.delta");
      if (!data) continue;
      const existing = chunkMap.get(data.tool_call_id) ?? { stdoutChunks: [], stderrChunks: [] };
      if (data.stream === "stderr") {
        existing.stderrChunks.push(data.delta);
      } else {
        // stdout and any unknown streams default to stdout
        existing.stdoutChunks.push(data.delta);
      }
      chunkMap.set(data.tool_call_id, existing);
    }
    const result = new Map<string, ToolOutputStreams>();
    for (const [toolCallId, streams] of chunkMap.entries()) {
      result.set(toolCallId, {
        stdout: streams.stdoutChunks.join(""),
        stderr: streams.stderrChunks.join(""),
      });
    }
    return result;
  }, [events]);

  // Incremental token usage accumulation — O(1) per new event instead of O(n).
  // Tracks how many events have been processed so only new events are scanned.
  const usageRef = useRef({
    sessionId: session?.id,
    maxSequenceProcessed: -1,
    processedIdsWithoutSequence: new Set<string>(),
    inputTokens: 0,
    outputTokens: 0,
    cacheReadTokens: 0,
    cacheCreationTokens: 0,
    costUsd: 0,
    hasLlmEvents: false,
  });

  // Reset accumulator when switching sessions.
  if (usageRef.current.sessionId !== session?.id) {
    usageRef.current = {
      sessionId: session?.id,
      maxSequenceProcessed: -1,
      processedIdsWithoutSequence: new Set<string>(),
      inputTokens: 0,
      outputTokens: 0,
      cacheReadTokens: 0,
      cacheCreationTokens: 0,
      costUsd: 0,
      hasLlmEvents: false,
    };
  }

  const liveUsage = useMemo((): TokenUsage | undefined => {
    if (!events || events.length === 0) {
      return session?.usage;
    }

    const acc = usageRef.current;

    // Scan only events that are newer than what we've already accumulated.
    // Keep unsequenced processed IDs bounded to the current in-memory event window.
    const retainedUnsequencedIds = new Set<string>();
    for (const event of events) {
      const eventSequence = event.sequence ?? null;
      if (eventSequence == null) {
        retainedUnsequencedIds.add(event.id);
      }
      if (eventSequence != null && eventSequence <= acc.maxSequenceProcessed) {
        continue;
      }
      if (eventSequence == null && acc.processedIdsWithoutSequence.has(event.id)) {
        continue;
      }

      const llmData = getEventData(event, "llm.generation");
      if (llmData?.metadata?.usage) {
        acc.hasLlmEvents = true;
        acc.inputTokens += llmData.metadata.usage.input_tokens;
        acc.outputTokens += llmData.metadata.usage.output_tokens;
        acc.cacheReadTokens += llmData.metadata.usage.cache_read_tokens ?? 0;
        acc.cacheCreationTokens += llmData.metadata.usage.cache_creation_tokens ?? 0;
        // Same precedence the server uses for a call's recorded cost.
        acc.costUsd +=
          llmData.metadata.usage.effective_cost_usd ??
          llmData.metadata.usage.actual_cost_usd ??
          llmData.metadata.usage.estimated_cost_usd ??
          0;
      }

      if (eventSequence != null) {
        acc.maxSequenceProcessed = Math.max(acc.maxSequenceProcessed, eventSequence);
      } else {
        acc.processedIdsWithoutSequence.add(event.id);
      }
    }

    acc.processedIdsWithoutSequence = retainedUnsequencedIds;

    if (acc.hasLlmEvents) {
      return {
        input_tokens: acc.inputTokens,
        output_tokens: acc.outputTokens,
        cache_read_tokens: acc.cacheReadTokens > 0 ? acc.cacheReadTokens : undefined,
        cache_creation_tokens: acc.cacheCreationTokens > 0 ? acc.cacheCreationTokens : undefined,
        effective_cost_usd: acc.costUsd > 0 ? acc.costUsd : undefined,
      };
    }

    return session?.usage;
  }, [events, session?.usage]);

  // Check if the model supports reasoning effort
  const supportsReasoning = !!(llmModel?.profile?.reasoning && llmModel?.profile?.reasoning_effort);
  const reasoningEffortConfig = llmModel?.profile?.reasoning_effort;

  // Get display name for a reasoning effort value
  const getReasoningEffortName = (value: string): string => {
    const effort = reasoningEffortConfig?.values.find((e) => e.value === value);
    return effort?.name ?? value;
  };

  // Get the default effort display name
  const defaultEffort =
    resolvedModel?.request_defaults?.reasoning_effort ?? reasoningEffortConfig?.default;
  const defaultEffortName = defaultEffort ? getReasoningEffortName(defaultEffort) : "Medium";

  // Extract text from message event data (stable ref — no deps)
  const getMessageText = useCallback(
    (data: InputMessageData | OutputMessageCompletedData): string => {
      const content = data.message?.content;
      if (!content) return "";
      return data.message?.role === "agent"
        ? getLocalizedOutputMessageText(locale, data as OutputMessageCompletedData)
        : getTextFromContent(content);
    },
    [locale],
  );

  // Get tool calls from message event data (stable ref — no deps)
  const getToolCalls = useCallback(
    (
      data: OutputMessageCompletedData,
    ): Array<{
      id: string;
      name: string;
      arguments: Record<string, unknown>;
    }> => {
      const content = data.message?.content;
      if (!content) return [];
      return content.filter(isToolCallPart).map((part) => ({
        id: part.id,
        name: part.name,
        arguments: part.arguments,
      }));
    },
    [],
  );

  const latestTerminalId = events?.findLast((event) =>
    ["turn.completed", "turn.failed", "turn.cancelled"].includes(event.type),
  )?.id;
  // Refresh the authoritative outcome on terminal events; worker clocks need
  // not agree with database timestamps, so do not infer freshness from time.
  useEffect(() => {
    if (latestTerminalId)
      void queryClient.invalidateQueries({ queryKey: queryKeys.sessions.detail(org, sessionId) });
  }, [latestTerminalId, org, sessionId, queryClient]);

  const value: SessionContextValue = {
    agentId,
    sessionId,
    agent,
    session,
    events,
    llmModel: llmModel ?? draftModel,
    modelRequestDefaults: resolvedModel?.request_defaults,
    chatEvents,
    toolResultsMap,
    toolProgressMap,
    toolOutputMap,
    sessionLoading: !!sessionId && (sessionLoading || (!!agentId && agentLoading)),
    llmModelLoading: !!sessionId && llmModelLoading,
    eventsLoading: !!sessionId && eventsLoading,
    effectiveStatus,
    liveUsage,
    isActive,
    shouldPoll,
    supportsReasoning,
    reasoningEffort,
    setReasoningEffort,
    getReasoningEffortName,
    defaultEffortName,
    verbosity,
    setVerbosity,
    isWaitingForResponse,
    setIsWaitingForResponse,
    isThinking,
    streamingText,
    streamingTurnId,
    streamingMessageId,
    streamingIteration,
    streamingPhase,
    sendMessage,
    chatSends,
    cancelCurrentTurn,
    hasMoreEvents,
    loadingOlderEvents,
    loadOlderEvents,
    totalNonDeltaCount,
    getMessageText,
    getToolCalls,
  };

  return (
    <SessionContext.Provider value={value}>
      <ToolReviewsContext.Provider value={toolReviewsMap}>
        <McpAppSessionContext.Provider value={sessionId || undefined}>
          {children}
        </McpAppSessionContext.Provider>
      </ToolReviewsContext.Provider>
    </SessionContext.Provider>
  );
}
