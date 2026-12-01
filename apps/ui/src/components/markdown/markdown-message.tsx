"use client";
import { useMemo } from "react";
import { MarkdownRenderer } from "@everruns/workspace-ui/markdown";
import type { CitationSource } from "@/components/chat/message-citations";
import { alertBlockquoteHook, createLinkHook } from "./markdown-hooks";
import { MarkdownSlots } from "./markdown-slots";

export interface MarkdownMessageProps {
  children: string;
  /** Whether content is actively streaming */
  isAnimating?: boolean;
  /** Enable syntax highlighting for code blocks */
  enableCodeHighlighting?: boolean;
  /** Additional CSS class */
  className?: string;
  /** Variant for different display contexts */
  variant?: "default" | "compact" | "inline";
  /**
   * When set, `#cite-<n>` links in the text render as inline citation chips
   * looked up in this map (keyed by 1-based source number).
   */
  citations?: Map<number, CitationSource>;
  /** Never render raw HTML from the text, not even allowlisted tags. */
  skipHtml?: boolean;
}

export function MarkdownMessage({
  children,
  isAnimating = false,
  enableCodeHighlighting = true,
  className = "",
  variant = "default",
  citations,
  skipHtml = false,
}: MarkdownMessageProps) {
  const citationKey = citations ? [...citations.keys()].join(",") : "";
  const components = useMemo(
    () => ({
      a: createLinkHook(citationKey ? new Set(citationKey.split(",").map(Number)) : undefined),
      blockquote: alertBlockquoteHook,
    }),
    [citationKey],
  );
  return (
    <MarkdownRenderer
      isAnimating={isAnimating}
      enableCodeHighlighting={enableCodeHighlighting}
      skipHtml={skipHtml}
      components={components}
      className={`text-sm ${variant === "default" ? "bg-muted p-4" : "bg-transparent p-0"} ${className}`}
      decorations={(container) => <MarkdownSlots container={container} citations={citations} />}
    >
      {children}
    </MarkdownRenderer>
  );
}

/**
 * Inline variant for descriptions - supports basic formatting
 * but without the container styling. Alias for variant="inline".
 */
export function InlineMarkdownMessage({
  children,
  className,
  isAnimating = false,
  skipHtml,
}: {
  children: string;
  className?: string;
  isAnimating?: boolean;
  skipHtml?: boolean;
}) {
  return (
    <MarkdownMessage
      variant="inline"
      className={className}
      isAnimating={isAnimating}
      enableCodeHighlighting={false}
      skipHtml={skipHtml}
    >
      {children}
    </MarkdownMessage>
  );
}
