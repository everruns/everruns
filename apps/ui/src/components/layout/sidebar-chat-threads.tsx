/**
 * Live thread list under the sidebar's Chat entry.
 *
 * Two constraints shape it. The list is capped (`SIDEBAR_THREAD_LIMIT`) because
 * live threads in the nav mean the nav is never the same twice, so it has to be
 * bounded. And the order is frozen while the pointer or keyboard focus is inside
 * the list, so an arriving turn cannot re-sort a row out from under a click;
 * the pending order is adopted as soon as the user leaves.
 *
 * This is also where the user's permanent Platform Chat conversation is ensured: the
 * list is rendered on every app route in both the OSS app and its wrappers, so
 * a user who never passes through onboarding (an invited member, say) still
 * finds the thread waiting. The onboarding surfaces, which render without the
 * sidebar, ensure it themselves.
 */
"use client";

import { useUiTranslations } from "@/providers/locale-provider";
import { useEffect, useRef, useState } from "react";
import Link from "next/link";
import { Pin } from "lucide-react";
import { useChatThreads } from "@/hooks/use-chat-threads";
import { usePlatformChatThread } from "@/hooks/use-platform-chat-thread";
import { SIDEBAR_THREAD_LIMIT, threadTitle } from "@/lib/chat-threads";
import type { Session } from "@/lib/api/types";
import { sideChatNavigation } from "@/lib/navigation";
import { cn } from "@/lib/utils";
import { useChatMode } from "@/components/chat-mode/chat-mode-context";

const [newSideChat, chatHistory] = sideChatNavigation;

const rowClass =
  "flex items-center gap-2 py-1 px-2 text-xs leading-5 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring";

/** Hold `value` steady while `frozen` is true, adopting the latest on thaw. */
function useFrozen<T>(value: T, frozen: boolean): T {
  const [held, setHeld] = useState(value);
  const latest = useRef(value);
  latest.current = value;

  useEffect(() => {
    if (frozen) return;
    setHeld(latest.current);
  }, [frozen, value]);

  return frozen ? held : value;
}

export function SidebarChatThreads({ pathname }: { pathname: string }) {
  const ui = useUiTranslations();
  const { threads, isLoading } = useChatThreads();
  const [interacting, setInteracting] = useState(false);
  const stableThreads = useFrozen<Session[]>(threads, interacting);
  const { thread: mainChat } = usePlatformChatThread({ ensure: true });
  const chatMode = useChatMode();
  const onChatRoute = pathname === "/chats" || pathname.startsWith("/chats/");
  // Side chats: every Platform Chat conversation except Main chat.
  const sideChats = stableThreads.filter((thread) => thread.id !== mainChat?.id);
  const visible = sideChats.slice(0, SIDEBAR_THREAD_LIMIT);

  if (isLoading && visible.length === 0) return null;

  return (
    <div
      role="group"
      aria-label={ui("Side chats")}
      className="ml-9 mr-2.5 mb-1"
      onMouseEnter={() => setInteracting(true)}
      onMouseLeave={() => setInteracting(false)}
      onFocusCapture={() => setInteracting(true)}
      onBlurCapture={() => setInteracting(false)}
    >
      <div className="border-l border-border">
        <div className="flex items-center justify-between pl-2 pr-1 text-muted-foreground">
          <p className="text-xs font-medium">{ui("Side chats")}</p>
          {
            <Link
              href={newSideChat.href}
              prefetch={false}
              onClick={
                chatMode?.openNewChat
                  ? (event) => {
                      if (event.metaKey || event.ctrlKey || event.shiftKey || event.button !== 0)
                        return;
                      // The draft opens where Chat is: beside the page or full screen.
                      event.preventDefault();
                      chatMode?.openNewChat?.();
                    }
                  : undefined
              }
              aria-label={ui(newSideChat.name)}
              title={ui(newSideChat.name)}
              className="flex size-7 shrink-0 items-center justify-center hover:bg-muted hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
            >
              <newSideChat.icon className="size-3.5" aria-hidden="true" />
            </Link>
          }
        </div>
        {visible.map((thread) => {
          const href = `/chats/${thread.id}`;
          const isActive = pathname === href || pathname.startsWith(`${href}/`);
          return (
            <Link
              key={thread.id}
              href={href}
              prefetch={false}
              aria-current={isActive ? "page" : undefined}
              onClick={
                chatMode?.openBeside && !onChatRoute
                  ? (event) => {
                      if (event.metaKey || event.ctrlKey || event.shiftKey || event.button !== 0)
                        return;
                      // From an app page a side chat opens beside it, like Main chat.
                      event.preventDefault();
                      chatMode?.openBeside?.(thread.id);
                    }
                  : undefined
              }
              className={cn(
                rowClass,
                isActive
                  ? "bg-muted font-medium text-foreground"
                  : "text-muted-foreground hover:bg-muted hover:text-foreground",
              )}
            >
              <span className="truncate">{threadTitle(thread)}</span>
              {thread.is_pinned === true && (
                <Pin className="ml-auto size-3 shrink-0 text-primary" aria-label={ui("Pinned")} />
              )}
            </Link>
          );
        })}
      </div>

      {sideChats.length > SIDEBAR_THREAD_LIMIT && (
        <Link
          href={chatHistory.href}
          prefetch={false}
          className={cn(
            rowClass,
            "mt-1 font-medium text-foreground underline-offset-4 hover:bg-muted hover:underline focus-visible:underline",
          )}
        >
          {ui(chatHistory.name)}
          <chatHistory.icon className="size-3.5 shrink-0" aria-hidden="true" />
        </Link>
      )}
    </div>
  );
}
