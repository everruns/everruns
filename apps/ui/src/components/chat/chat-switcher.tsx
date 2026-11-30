"use client";

// "Main chat ▾" at the start of the chat header, in every placement
// (knowledge/ui/chat-mode.md). It lists chats only: a chat's threads have one
// list, Threads · N in the same header. Selecting a chat keeps Chat where it
// is: beside a page the page stays, full screen stays full screen. New side
// chat is a callback, so beside a page the empty draft opens in the same pane.

import Link from "next/link";
import { ChevronDown, Plus } from "lucide-react";
import { useChatThreads } from "@/hooks/use-chat-threads";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuPositioner,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { buttonVariants } from "@/components/ui/button";
import { threadTitle } from "@/lib/chat-threads";
import { cn } from "@/lib/utils";
import { useUiTranslations } from "@/providers/locale-provider";

/** Side chats listed in the switcher; the rest are under View all chats. */
const SWITCHER_SIDE_CHATS = 6;

export function ChatSwitcher({
  mainChatId,
  activeChatId,
  drafting = false,
  onSelectChat,
  onNewChat,
}: {
  mainChatId: string;
  activeChatId: string;
  /** The pane shows an unsent new side chat rather than `activeChatId`. */
  drafting?: boolean;
  onSelectChat: (id: string) => void;
  onNewChat: () => void;
}) {
  const ui = useUiTranslations();
  const { threads: chats } = useChatThreads({ limit: SWITCHER_SIDE_CHATS + 1 });
  const sideChats = chats.filter((chat) => chat.id !== mainChatId).slice(0, SWITCHER_SIDE_CHATS);
  const active = chats.find((chat) => chat.id === activeChatId);
  const label = drafting
    ? ui("New side chat")
    : activeChatId === mainChatId || !active
      ? ui("Main chat")
      : threadTitle(active);

  return (
    <DropdownMenu modal={false}>
      <DropdownMenuTrigger
        aria-label={ui("Switch chat")}
        className={cn(buttonVariants({ variant: "ghost", size: "sm" }), "max-w-48")}
      >
        <span className="truncate">{label}</span>
        <ChevronDown aria-hidden="true" className="size-3.5 shrink-0" />
      </DropdownMenuTrigger>
      <DropdownMenuPositioner side="bottom" align="end" sideOffset={4}>
        <DropdownMenuContent aria-label={ui("Switch chat")} className="w-80">
          <DropdownMenuItem
            aria-current={!drafting && activeChatId === mainChatId ? "true" : undefined}
            onClick={() => onSelectChat(mainChatId)}
          >
            <span className="font-medium">{ui("Main chat")}</span>
          </DropdownMenuItem>
          <DropdownMenuGroup>
            <DropdownMenuSeparator />
            <DropdownMenuLabel>{ui("Side chats")}</DropdownMenuLabel>
            {sideChats.map((chat) => (
              <DropdownMenuItem
                key={chat.id}
                aria-current={!drafting && chat.id === activeChatId ? "true" : undefined}
                onClick={() => onSelectChat(chat.id)}
              >
                <span className="truncate">{threadTitle(chat)}</span>
              </DropdownMenuItem>
            ))}
            <DropdownMenuItem onClick={onNewChat}>
              <Plus aria-hidden="true" className="size-3.5" />
              {ui("New side chat")}
            </DropdownMenuItem>
            <DropdownMenuItem
              render={<Link href="/chats/history" prefetch={false} />}
              className="text-muted-foreground"
            >
              {ui("View all chats")}
            </DropdownMenuItem>
          </DropdownMenuGroup>
        </DropdownMenuContent>
      </DropdownMenuPositioner>
    </DropdownMenu>
  );
}
