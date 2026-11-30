"use client";

// One chat, its Threads and one open thread (knowledge/ui/chat-mode.md). Every
// Platform Chat conversation, Main chat and side chats alike, is a coordinator:
// Threads lists the threads the open chat started, grouped by what they need.
// The hierarchy is Chat > Threads > Thread and ‹ goes up one level. Threads
// open inside their chat, never in the page: beside the chat in wide full
// screen, otherwise stacked in the chat's place in the same column or card.
// Full screen keeps the open thread in the address
// (/chats/{chat}/threads/{thread}); beside a page the page owns the address,
// so the shell keeps the open thread per browser tab.

import { useLocale as useFormattingLocale, useUiTranslations } from "@/providers/locale-provider";

import { useEffect, useRef, useState, type ReactNode } from "react";
import dynamic from "next/dynamic";
import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { ChevronLeft, Maximize2, Minimize2, PanelRight, X } from "lucide-react";
import { useSessionAgentView } from "@/hooks/use-agent-view-settings";
import { useAgent } from "@/hooks/use-agents";
import { usePlatformChatThread } from "@/hooks/use-platform-chat-thread";
import { useSession } from "@/hooks/use-sessions";
import { useSessionTasks } from "@/hooks/use-session-tasks";
import { ChatThreadView } from "@/components/chat/chat-thread-view";
import { WorkHeadline } from "@/components/chat/work-headline";
import { ChatDraft } from "@/app/(main)/chats/new/new-chat-page-client";
import { ChatThreadWorkDetail } from "@/components/chat/chat-thread-work-detail";
import { ChatWorkspaceContext } from "@/components/chat/chat-workspace-context";
import { ChatErrorAlert } from "@/components/chat/chat-error-alert";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Skeleton } from "@/components/ui/skeleton";
import {
  THREAD_GROUPS,
  assignmentGroup,
  checklistSummary,
  coordinatorThreads,
  currentAssignmentLabel,
  isAssignment,
  threadRowTitle,
  workGroup,
} from "@/lib/chat-thread-work";
import { isChatThread, PLATFORM_CHAT_AGENT_NAME, threadTitle } from "@/lib/chat-threads";
import { formatRelativeTime } from "@/lib/formatting";
import { cn } from "@/lib/utils";
import type { SessionTask } from "@/lib/api/types";

const PublishedView = dynamic(
  () => import("@everruns/generative-ui").then((module) => module.PublishedView),
  { ssr: false },
);

type WorkRow = {
  id: string;
  title: string;
  preview: string;
  group: string;
  updated: string;
  /** Coordinator thread (a child conversation) rather than other background work. */
  threadId?: string;
  /** Session whose live work report replaces the preview while it runs. */
  liveSessionId?: string;
};

export function threadRows(tasks: SessionTask[]): WorkRow[] {
  return [
    // Coordinator threads: one row per thread, opened as a conversation.
    ...coordinatorThreads(tasks).map((thread) => {
      const { threadId, latest } = thread;
      const status =
        latest.input_request?.prompt ??
        latest.error?.message ??
        checklistSummary(latest) ??
        latest.summary ??
        latest.state;
      const current = currentAssignmentLabel(thread);
      const group = assignmentGroup(latest);
      return {
        id: threadId,
        threadId,
        title: threadRowTitle(thread),
        group,
        preview: current ? `${current} · ${status}` : status,
        updated: latest.updated_at,
        liveSessionId: group === "Working" ? threadId : undefined,
      };
    }),
    // Other background work the chat started (tools, monitors) keeps its detail view.
    ...tasks
      .filter((task) => !isAssignment(task))
      .map((task) => ({
        id: task.id,
        title: task.display_name || "Background work",
        group: workGroup(task),
        preview:
          task.input_request?.prompt ??
          task.error?.message ??
          task.summary ??
          task.state_detail ??
          task.state,
        updated: task.updated_at,
      })),
  ].sort((a, b) => b.updated.localeCompare(a.updated));
}

/** Parses /chats/{chat} and /chats/{chat}/threads/{thread}. */
export function chatRouteParts(pathname: string) {
  if (pathname !== "/chats" && !pathname.startsWith("/chats/")) return undefined;
  const [segment, child, threadId] = pathname.slice("/chats/".length).split("/");
  return { segment: segment || undefined, threadId: child === "threads" ? threadId : undefined };
}

export function ChatWorkspace({
  activeChatId,
  pageAware = false,
  visible = true,
  onPageMessage,
  onActiveChatChange,
  newChat,
  onNewChatCreated,
  openThreadId: besideThreadId,
  onOpenThreadChange,
  picker,
  extraActions,
  notice,
}: {
  activeChatId?: string;
  /**
   * Beside a page: show an empty side chat draft instead of the active chat.
   * A new number starts a fresh draft; the draft creates its session on first
   * send and hands it to `onNewChatCreated`, so the page never changes.
   */
  newChat?: number;
  onNewChatCreated?: (id: string) => void;
  pageAware?: boolean;
  visible?: boolean;
  onPageMessage?: () => void;
  onActiveChatChange?: (id: string) => void;
  /** Beside a page: the thread open in Chat's place (full screen reads the address). */
  openThreadId?: string;
  onOpenThreadChange?: (id: string | undefined) => void;
  /** Chat picker, at the start of the chat's header. A thread never shows it. */
  picker?: ReactNode;
  /** Placement buttons, at the end of every header in the column or card. */
  extraActions?: ReactNode;
  notice?: ReactNode;
} = {}) {
  const { displayLocale } = useFormattingLocale();
  const ui = useUiTranslations();
  const pathname = usePathname();
  const router = useRouter();
  const searchParams = useSearchParams();
  const { thread, error } = usePlatformChatThread({ ensure: true });
  const { data: platformAgent } = useAgent(thread ? undefined : PLATFORM_CHAT_AGENT_NAME);
  const platformAgentId = thread?.agent_id ?? platformAgent?.id;
  const [open, setOpen] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [compact, setCompact] = useState(false);
  const [search, setSearch] = useState("");
  const [besideTaskId, setBesideTaskId] = useState<string>();
  const [panelSection, setPanelSection] = useState<"threads" | "view">("view");
  const threadsButton = useRef<HTMLButtonElement>(null);
  const route = chatRouteParts(pathname);
  const chatRoute = !!route;
  const segment = route?.segment;
  const conversationId = segment && !["new", "history"].includes(segment) ? segment : undefined;
  const drafting = segment === "new" || (!chatRoute && !!newChat);
  const currentId = chatRoute ? (conversationId ?? thread?.id) : (activeChatId ?? thread?.id);
  const openThreadId = chatRoute ? route.threadId : besideThreadId;
  // Side by side only in wide full screen; elsewhere one level at a time.
  const stacked = compact || pageAware;
  const active = useSession(currentId);
  const reference = chatRoute ? searchParams.get("view") : null;
  const referenceAgent =
    reference && /^agent_[0-9a-f]{32}$/.test(reference) ? reference : undefined;
  const viewSession = !pageAware && visible && !drafting ? (openThreadId ?? currentId) : undefined;
  const { view, save: saveView } = useSessionAgentView(
    viewSession,
    openThreadId ? undefined : referenceAgent,
  );
  const parentId = active.data?.parent_session_id ?? undefined;
  const parent = useSession(parentId && parentId !== thread?.id ? parentId : undefined);
  const personalChat =
    active.data &&
    isChatThread(active.data) &&
    active.data.agent_id === platformAgentId &&
    !!platformAgentId &&
    !parentId;
  const coordinatorId =
    parentId === thread?.id
      ? parentId
      : parent.data &&
          isChatThread(parent.data) &&
          parent.data.agent_id === platformAgentId &&
          !!platformAgentId &&
          !parent.data.parent_session_id
        ? parent.data.id
        : undefined;
  // Threads belong to the chat that started them; a thread shows its siblings.
  const workOwnerId = personalChat ? currentId : coordinatorId;
  // A thread opened by its old address (/chats/{thread}, /threads/{thread})
  // moves to its one address inside the chat that started it.
  const misplacedThread =
    chatRoute && !!conversationId && !route.threadId && !!coordinatorId
      ? conversationId
      : undefined;
  useEffect(() => {
    if (misplacedThread && coordinatorId)
      router.replace(`/chats/${coordinatorId}/threads/${misplacedThread}`);
  }, [misplacedThread, coordinatorId, router]);
  const taskId = chatRoute ? searchParams.get("task") : (besideTaskId ?? null);
  const chatPath = !currentId || currentId === thread?.id ? "/chats" : `/chats/${currentId}`;
  const chatLabel =
    currentId === thread?.id || !active.data
      ? ui("Main chat")
      : threadTitle({ title: active.data.title ?? null, preview: active.data.preview ?? null });
  // An unsent draft has no threads yet.
  const panelOpen =
    visible && !drafting && (open || !!taskId || (!!referenceAgent && !!view) || !!openThreadId);
  useEffect(() => {
    if (personalChat && !active.data?.archived_at && currentId) onActiveChatChange?.(currentId);
  }, [personalChat, active.data?.archived_at, currentId, onActiveChatChange]);
  const stackedRef = useRef(stacked);
  useEffect(() => {
    stackedRef.current = stacked;
  }, [stacked]);
  useEffect(() => {
    // Another chat starts at its own top level: its transcript when stacked.
    setExpanded(false);
    setBesideTaskId(undefined);
    if (stackedRef.current) setOpen(false);
  }, [currentId, segment]);
  const work = useSessionTasks(workOwnerId);
  const task = work.data?.find((candidate) => candidate.id === taskId);
  const rows = threadRows(work.data ?? []);
  const openCount = rows.filter((row) => row.group !== "Resolved").length;
  const matchingRows = rows.filter(
    (row) =>
      row.title.toLowerCase().includes(search.toLowerCase()) ||
      row.preview.toLowerCase().includes(search.toLowerCase()),
  );

  // Threads opens by itself when this chat starts a new thread, so delegated
  // work is visible without hunting for it. Stacked, it would cover the chat.
  const threadCount = coordinatorThreads(work.data ?? []).length;
  const seenThreads = useRef<{ owner?: string; count: number }>({ count: 0 });
  useEffect(() => {
    if (!work.data) return;
    const previous = seenThreads.current;
    seenThreads.current = { owner: workOwnerId, count: threadCount };
    if (previous.owner === workOwnerId && threadCount > previous.count && !stacked && visible) {
      setOpen(true);
    }
  }, [work.data, workOwnerId, threadCount, stacked, visible]);

  useEffect(() => {
    // Below this width the persistent sidebar leaves too little room for two panes.
    const media = window.matchMedia("(max-width: 1279px)");
    const update = () => setCompact(media.matches);
    update();
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, []);

  /** Opens a thread (or none) in this chat: in the address in full screen. */
  const showThread = (id: string | undefined) => {
    if (chatRoute) router.push(id ? `/chats/${currentId}/threads/${id}` : chatPath);
    else onOpenThreadChange?.(id);
  };
  /** Up to the chat itself: Threads, the open thread and work detail close. */
  const close = () => {
    setOpen(false);
    setExpanded(false);
    setBesideTaskId(undefined);
    if (chatRoute && (openThreadId || taskId || referenceAgent)) router.push(chatPath);
    else if (openThreadId) onOpenThreadChange?.(undefined);
    requestAnimationFrame(() => threadsButton.current?.focus());
  };
  /** Up from a thread or work detail to the Threads list. */
  const back = () => {
    setOpen(true);
    setExpanded(false);
    setBesideTaskId(undefined);
    if (chatRoute && (openThreadId || taskId)) router.push(chatPath);
    else if (openThreadId) onOpenThreadChange?.(undefined);
  };
  const openThread = (id: string) => {
    setPanelSection("threads");
    setBesideTaskId(undefined);
    showThread(id);
  };
  const openWork = (id: string) => {
    setPanelSection("threads");
    if (!chatRoute) {
      // Beside a page the detail opens in Chat's place, like a thread.
      onOpenThreadChange?.(undefined);
      setBesideTaskId(id);
      return;
    }
    router.push(`${chatPath}?task=${encodeURIComponent(id)}`);
  };

  if (drafting) {
    const draftActions = (
      <>
        {picker}
        {extraActions}
      </>
    );
    return segment === "new" ? (
      <ChatDraft extraActions={draftActions} />
    ) : (
      <ChatDraft
        key={newChat}
        pageAware={pageAware}
        extraActions={draftActions}
        onCreated={onNewChatCreated}
      />
    );
  }
  if (error && !currentId) return <ChatErrorAlert message={error.message} />;
  if (!currentId || misplacedThread || (parentId && parentId !== thread?.id && parent.isLoading))
    return <Skeleton className="m-6 h-64" />;

  const upButton = (label: string, onClick: () => void, name?: string) => (
    <Button variant="ghost" size="sm" className="max-w-48" onClick={onClick} aria-label={name}>
      <ChevronLeft className="size-3.5 shrink-0" />
      <span className="truncate">{label}</span>
    </Button>
  );
  const sizeButton = !stacked && (
    <Button
      variant="ghost"
      size="icon"
      aria-label={expanded ? ui("Restore split view") : ui("Expand thread panel")}
      onClick={() => setExpanded(!expanded)}
    >
      {expanded ? <Minimize2 /> : <Maximize2 />}
    </Button>
  );
  const closeButton = !stacked && (
    <Button variant="ghost" size="icon" aria-label={ui("Close threads")} onClick={close}>
      <X />
    </Button>
  );

  const threadPane = openThreadId ? (
    <ChatThreadView
      key={openThreadId}
      threadId={openThreadId}
      coordinatorId={workOwnerId}
      threadMode
      leading={upButton(ui("Threads"), back, ui("Back to threads"))}
      extraActions={
        stacked ? (
          extraActions
        ) : (
          <>
            {sizeButton}
            {closeButton}
          </>
        )
      }
    />
  ) : null;

  const panel = threadPane ?? (
    <div className="flex h-full min-h-0 w-full flex-1 flex-col bg-background">
      <div className="flex min-h-14 items-center gap-2 border-b border-border/70 px-3 py-2">
        {taskId
          ? upButton(ui("Threads"), back, ui("Back to threads"))
          : stacked && upButton(chatLabel, close)}
        <h2 className="mr-auto text-sm font-semibold">{ui("Threads")}</h2>
        {sizeButton}
        {closeButton}
        {stacked && extraActions}
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto">
        {taskId ? (
          work.isLoading ? (
            <Skeleton className="m-4 h-40" />
          ) : work.error ? (
            <ChatErrorAlert message={work.error.message} />
          ) : task ? (
            <ChatThreadWorkDetail key={task.id} task={task} />
          ) : (
            <p className="p-4 text-sm text-muted-foreground">
              {ui("This work is no longer available in your Chat.")}
            </p>
          )
        ) : (
          <div className="space-y-4 p-3">
            {rows.length > (view ? 4 : 6) && (
              <Input
                aria-label={ui("Search threads")}
                placeholder={ui("Search threads…")}
                value={search}
                onChange={(e) => setSearch(e.target.value)}
              />
            )}
            {work.error && <ChatErrorAlert message={work.error.message} />}
            {work.isLoading && <Skeleton className="h-20" />}
            {!work.isLoading && matchingRows.length === 0 && (
              <p className="py-8 text-center text-sm text-muted-foreground">
                {search
                  ? ui("No matching threads.")
                  : ui("No threads yet. Ask this chat for longer work and it starts one.")}
              </p>
            )}
            {THREAD_GROUPS.map((group) => {
              const entries = matchingRows.filter((row) => row.group === group);
              if (!entries.length) return null;
              return (
                <details key={group} open={group !== "Resolved"}>
                  <summary className="cursor-pointer px-2 py-1.5 text-xs font-medium text-muted-foreground">
                    {ui(group)} · {entries.length}
                  </summary>
                  <div className="divide-y divide-border/50">
                    {entries.map((row) => (
                      <button
                        type="button"
                        key={row.id}
                        onClick={() => (row.threadId ? openThread(row.threadId) : openWork(row.id))}
                        className="flex w-full min-w-0 items-center gap-3 px-3 py-3 text-left hover:bg-muted/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <div className="min-w-0 flex-1">
                          <div className="truncate text-sm font-medium">{row.title}</div>
                          <div className="truncate text-xs text-muted-foreground">
                            <WorkHeadline
                              sessionId={row.liveSessionId}
                              live={!!row.liveSessionId}
                              fallback={row.preview || "Ready to continue"}
                            />
                          </div>
                        </div>
                        <span className="shrink-0 text-[11px] text-muted-foreground">
                          {formatRelativeTime(row.updated, displayLocale)}
                        </span>
                      </button>
                    ))}
                  </div>
                </details>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
  const tabs = !!view && (rows.length > 4 || !!openThreadId || !!taskId);
  const authorView = view && (
    <div className={cn("min-h-0 overflow-y-auto border-b", tabs ? "flex-1" : "max-h-[50%]")}>
      <PublishedView
        key={(openThreadId ?? referenceAgent ?? viewSession) + ":" + view.revision}
        view={view}
        saveLayout={saveView}
        translate={ui}
        locale={displayLocale}
      />
    </div>
  );
  const context = view ? (
    <div className="flex h-full min-h-0 flex-1 flex-col overflow-hidden">
      {tabs && (
        <nav aria-label={ui("Panel sections")} className="flex gap-1 border-b px-2 py-1">
          <Button
            size="sm"
            variant="ghost"
            aria-pressed={panelSection === "view"}
            onClick={() => setPanelSection("view")}
          >
            {view.title}
          </Button>
          <Button
            size="sm"
            variant="ghost"
            aria-pressed={panelSection === "threads"}
            onClick={() => setPanelSection("threads")}
          >
            {ui("Threads")}
          </Button>
          <Button
            className="ml-auto"
            size="icon-sm"
            variant="ghost"
            aria-label={ui("Close panel")}
            onClick={close}
          >
            <X />
          </Button>
        </nav>
      )}
      {(!tabs || panelSection === "view") && authorView}
      <div className="min-h-0 flex-1" hidden={tabs && panelSection !== "threads"}>
        {panel}
      </div>
    </div>
  ) : (
    panel
  );
  return (
    <ChatWorkspaceContext.Provider
      value={{
        sessionId: workOwnerId ?? currentId,
        openTask: (target) =>
          isAssignment(target) ? openThread(target.links!.child_session_id!) : openWork(target.id),
      }}
    >
      <div className="flex h-full min-h-0 min-w-0 overflow-hidden">
        {/* Isolate and clip the transcript so positioned rows cannot paint over the panel.
            Stacked, the chat stays mounted under Threads so its draft and scroll survive. */}
        <div
          className={cn(
            "isolate flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden",
            panelOpen && (stacked || expanded) && "hidden",
          )}
        >
          <ChatThreadView
            threadId={currentId}
            coordinatorId={coordinatorId}
            threadMode={!!coordinatorId}
            pageAware={pageAware && !!personalChat && !active.data?.archived_at}
            onPageMessage={onPageMessage}
            notice={notice}
            leading={picker}
            extraActions={
              <>
                <Button
                  ref={threadsButton}
                  variant="outline"
                  size="sm"
                  aria-expanded={panelOpen}
                  aria-label={view ? ui("Conversation panel") : undefined}
                  title={view ? ui("Conversation panel") : undefined}
                  onClick={() => (panelOpen ? close() : setOpen(true))}
                >
                  {view ? <PanelRight /> : ui("Threads")}
                  {!view && openCount > 0 && (
                    <span className="tabular-nums text-muted-foreground">· {openCount}</span>
                  )}
                </Button>
                {extraActions}
              </>
            }
          />
        </div>
        {panelOpen && (
          <section
            aria-label={view ? ui("Conversation panel") : ui("Threads")}
            className={cn(
              "relative z-10 flex min-h-0 min-w-0 flex-col overflow-hidden bg-background",
              stacked || expanded
                ? "flex-1"
                : cn("border-l border-border", openThreadId ? "w-1/2 min-w-[420px]" : "w-[420px]"),
            )}
          >
            {context}
          </section>
        )}
      </div>
    </ChatWorkspaceContext.Provider>
  );
}
