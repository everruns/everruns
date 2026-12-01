"use client";
import type { ReactNode } from "react";
import { MessageBody } from "./surfaces";
import { cn } from "./utils";

/** The original Everruns reply layout: prose, reactions and a quiet action row.
 * Event decoding and capability checks stay with the host. Streaming content,
 * citations, files and generative UI compose inside the same message body.
 */
export interface ChatMessageProps {
  role: "user" | "assistant";
  children: ReactNode;
  speaker?: ReactNode;
  work?: ReactNode;
  attachments?: ReactNode;
  reactions?: ReactNode;
  actions?: ReactNode;
  latest?: boolean;
  className?: string;
}
export function ChatMessage({
  role,
  children,
  speaker,
  work,
  attachments,
  reactions,
  actions,
  latest = false,
  className,
}: ChatMessageProps) {
  return (
    <div className={cn("er-chat-message", `er-chat-message-${role}`, className)}>
      {work}
      <MessageBody role={role}>
        {speaker}
        {children}
        {attachments && <div className="er-message-attachments">{attachments}</div>}
      </MessageBody>
      {reactions}
      {actions && (
        <div
          className={cn("er-message-actions", latest && "er-latest")}
          data-testid={role === "assistant" ? "agent-reply-actions" : undefined}
        >
          {actions}
        </div>
      )}
    </div>
  );
}
