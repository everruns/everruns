"use client";

import { useUiTranslations, useLocale } from "@/providers/locale-provider";
import { useState } from "react";
import { useRouter } from "next/navigation";
import { useChatMode } from "@/components/chat-mode/chat-mode-context";
import { GitFork, Loader2 } from "lucide-react";
import { buttonVariants } from "@/components/ui/button";
import Link from "next/link";
import { useForkSession } from "@/hooks/use-sessions";
import { CHAT_THREAD_TAG, PLATFORM_CHAT_STARTER_TAG } from "@/lib/chat-threads";
import { cn } from "@/lib/utils";

export function SessionForkButton({
  sessionId,
  sessionTitle,
  sessionTags,
  className,
  agentId,
  platformChat = false,
  onForked,
}: {
  sessionId: string;
  sessionTitle: string | null;
  sessionTags: string[];
  className?: string;
  agentId?: string;
  platformChat?: boolean;
  onForked?: (sessionId: string) => void;
}) {
  const ui = useUiTranslations();
  const router = useRouter();
  const chatMode = useChatMode();
  const { t } = useLocale();
  const forkSession = useForkSession();
  const [forkError, setForkError] = useState<string | null>(null);

  const handleFork = () => {
    setForkError(null);
    forkSession.mutate(
      {
        sessionId,
        request: {
          title: sessionTitle ? `${sessionTitle} (chat)` : undefined,
          // Chat routes accept only marked sessions, so every recording fork
          // must carry the thread tag even when the recording already has tags.
          tags: Array.from(
            new Set([
              ...sessionTags.filter((t) => t !== PLATFORM_CHAT_STARTER_TAG),
              CHAT_THREAD_TAG,
            ]),
          ),
        },
      },
      {
        onSuccess: (session) =>
          onForked
            ? onForked(session.id)
            : chatMode?.openChat
              ? chatMode.openChat(session.id)
              : router.push(`/chats/${session.id}`),
        onError: (error) =>
          setForkError(error instanceof Error ? error.message : t("fork_session_error")),
      },
    );
  };

  if (!platformChat) {
    return (
      <Link
        className={buttonVariants({ variant: "outline", size: "sm", className })}
        href={`/playground/new${agentId ? `?agent=${encodeURIComponent(agentId)}` : ""}`}
      >
        {ui("Test in Playground")}
      </Link>
    );
  }

  return (
    <>
      <button
        type="button"
        onClick={handleFork}
        disabled={forkSession.isPending}
        className={cn(buttonVariants({ variant: "default", size: "sm" }), "gap-1", className)}
      >
        {forkSession.isPending ? (
          <Loader2 className="icon-sharp h-4 w-4 animate-spin" />
        ) : (
          <GitFork className="icon-sharp h-4 w-4" />
        )}
        {t("fork_into_chat")}
      </button>

      {forkError && (
        <span role="alert" className="text-xs text-destructive">
          {forkError}
        </span>
      )}
    </>
  );
}
