"use client";
import dynamic from "next/dynamic";
import { useId } from "react";
import { MarkdownRenderer } from "@everruns/workspace-ui/markdown";
import { artifactPath } from "./artifact-path";
import "@everruns/generative-ui/styles.css";

const Widgets = dynamic(
  () => import("@everruns/generative-ui").then((module) => module.MessageWidgets),
  { ssr: false },
);

export function MessageContent({
  text,
  streaming = false,
  onMessage,
  onFile,
}: {
  text: string;
  streaming?: boolean;
  onMessage?: (text: string) => void | Promise<unknown>;
  onFile?: (path: string) => void;
}) {
  const messageId = useId();
  const markdown = (content: string, key: string) => (
    <MarkdownRenderer
      key={key}
      isAnimating={streaming}
      onLink={(href) => {
        const path = onFile ? artifactPath(href) : null;
        if (!path) return false;
        onFile?.(path);
        return true;
      }}
    >
      {content}
    </MarkdownRenderer>
  );
  return /^(?:`{3,}|~{3,})(?:openui|a2ui)(?:\s|$)/m.test(text) ? (
    <Widgets
      text={text}
      messageId={messageId}
      streaming={streaming}
      onMessage={onMessage}
      renderMarkdown={markdown}
    />
  ) : (
    markdown(text, "text")
  );
}
