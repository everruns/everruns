/**
 * The thread surface: header, transcript, composer.
 *
 * A thread is an ordinary session, so `SessionProvider` + `ChatPanel` carry the
 * transcript unchanged. Keying the provider on the thread id is what keeps
 * transcript state from leaking between threads — switching threads remounts the
 * whole subtree rather than re-pointing a live one at new events.
 *
 * Session detail is a read-only recording (EVE-854); this is where its "Fork
 * into chat" escape hatch lands.
 */
"use client";

import { useLocale as useDisplayLocale, useUiTranslations } from "@/providers/locale-provider";

import { AgentIcon } from "@/components/icons/facet-icons";
import type { ReactNode } from "react";
import Link from "next/link";

import {
  SessionProvider,
  useSessionContext,
} from "@/app/(main)/sessions/[sessionId]/session-context";
import { ChatPanel } from "@/components/chat/chat-panel";
import { ChatThreadHeader } from "@/components/chat/chat-thread-header";
import { ResourceNotFound } from "@/components/resource-not-found";
import { Skeleton } from "@/components/ui/skeleton";
import { usePageTitle } from "@/hooks";
import { useChatThreads } from "@/hooks/use-chat-threads";
import {
  isChatThread,
  threadTitle,
  PLATFORM_CHAT_STARTER_TAG,
  PLATFORM_CHAT_AGENT_NAME,
} from "@/lib/chat-threads";
import { getDisplayName } from "@/lib/entity-lifecycle";
import { resolvePlatformChatIntro } from "@/lib/platform-chat-intro";

function ThreadContent({
  threadId,
  leading,
  extraActions,
  threadMode,
  coordinatorId,
  pageAware,
  onPageMessage,
  notice,
}: {
  threadId: string;
  leading?: ReactNode;
  extraActions?: ReactNode;
  threadMode?: boolean;
  coordinatorId?: string;
  pageAware?: boolean;
  onPageMessage?: () => void;
  notice?: ReactNode;
}) {
  const { displayLocale } = useDisplayLocale();
  const ui = useUiTranslations();
  const { session, agent, agentId, sessionLoading } = useSessionContext();
  // `GET /v1/platform/sessions/{id}` carries no message preview — only the list does — so
  // an untitled thread takes its display title from the same list the sidebar
  // reads. Both surfaces then name the thread identically. Archived threads are
  // included: opening one by URL must still name it properly.
  const permanent = session?.tags.includes(PLATFORM_CHAT_STARTER_TAG) ?? false;
  const { threads } = useChatThreads({ includeArchived: true, enabled: !!session && !permanent });
  const listEntry = threads.find((candidate) => candidate.id === threadId);
  const title = permanent
    ? "Chat"
    : threadTitle({
        title: session?.title ?? null,
        preview: session?.preview ?? listEntry?.preview ?? null,
      });

  const counterpart = getDisplayName(agent, displayLocale);

  // A coordinator thread runs the Chat's own agent, but it is not the Chat:
  // its intro and description would describe the wrong conversation.
  const coordinatorThread = !!coordinatorId && session?.parent_session_id === coordinatorId;
  const platformIntro = agent && !coordinatorThread ? resolvePlatformChatIntro(agent) : null;

  usePageTitle(session ? title : null, ui("Chat"));

  if (sessionLoading) {
    return (
      <div className="container mx-auto p-6">
        <Skeleton className="mb-4 h-8 w-1/3" />
        <Skeleton className="h-64 w-full" />
      </div>
    );
  }

  if (!session) {
    return (
      <ResourceNotFound
        title={ui("Thread not found")}
        description={ui(
          "This thread may have been deleted, moved to another organization, or the URL may be wrong.",
        )}
        backHref="/chats"
        backLabel="Back to Chat"
        resourceId={threadId}
      />
    );
  }

  // A thread the Chat started may run any Agent the person can run, so it is
  // recognized by its parent rather than by its Agent.
  if (
    !coordinatorThread &&
    (!isChatThread(session) || !agent || agent.name !== PLATFORM_CHAT_AGENT_NAME)
  ) {
    return (
      <ResourceNotFound
        title={ui("Thread not found")}
        description={ui(
          "This session is available as a recording. Use Playground to test its Agent.",
        )}
        backHref={`/sessions/${threadId}/trace`}
        backLabel="Open recording"
        resourceId={threadId}
      />
    );
  }

  return (
    <div className="flex h-full min-h-0 min-w-0 w-full flex-1 flex-col bg-background bg-brand-dots">
      <ChatThreadHeader
        session={session}
        leading={leading}
        extraActions={extraActions}
        threadMode={threadMode}
        title={title}
        contextLabel={coordinatorThread ? "Started by Chat" : undefined}
        counterpart={counterpart}
        platformIntro={platformIntro?.intro ?? null}
        platformDescription={platformIntro?.description ?? null}
        counterpartHref={
          agentId ? (
            <Link
              href={`/agents/${agentId}`}
              className="inline-flex items-center gap-1 hover:text-foreground"
            >
              <AgentIcon className="icon-sharp size-3" />
              {counterpart}
            </Link>
          ) : undefined
        }
      />
      {notice}
      <ChatPanel
        pageAware={pageAware}
        onPageMessage={onPageMessage}
        resolvedThread={threadMode && !!session.archived_at}
        replyToLabel={counterpart}
        replyInThread={coordinatorThread}
        showRunCards
        showParticipants={false}
        platformIcon="everruns"
        platformIntro={platformIntro?.intro ?? null}
        platformStarters={platformIntro?.starters ?? []}
      />
    </div>
  );
}

export function ChatThreadView({
  threadId,
  leading,
  extraActions,
  threadMode = false,
  coordinatorId,
  pageAware,
  onPageMessage,
  notice,
}: {
  threadId: string;
  /** Header start: the chat picker on a chat, the way back on a thread. */
  leading?: ReactNode;
  extraActions?: ReactNode;
  threadMode?: boolean;
  /** Validated personal Chat parent of a delegated child conversation. */
  coordinatorId?: string;
  pageAware?: boolean;
  onPageMessage?: () => void;
  notice?: ReactNode;
}) {
  return (
    <SessionProvider key={threadId} sessionId={threadId} readOnlyWhenArchived={threadMode}>
      <ThreadContent
        threadId={threadId}
        leading={leading}
        extraActions={extraActions}
        threadMode={threadMode}
        coordinatorId={coordinatorId}
        pageAware={pageAware}
        onPageMessage={onPageMessage}
        notice={notice}
      />
    </SessionProvider>
  );
}
