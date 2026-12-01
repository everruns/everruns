"use client";

import { useEffect, useRef, useState, type ReactElement, type ReactNode } from "react";
import { Copy, Hash, Check } from "lucide-react";
import { cn } from "./utils";

/** Original console copy interaction, with localized feedback and a caught clipboard failure. */
export function CopyButton({
  value,
  label,
  copiedLabel,
  errorLabel,
  kind = "value",
  className,
  onCopied,
  onError,
  renderTooltip,
}: {
  value: string;
  label: string;
  copiedLabel: string;
  errorLabel: string;
  kind?: "value" | "id";
  className?: string;
  onCopied?: () => void;
  onError?: (error: unknown) => void;
  /** Hosts can retain their tooltip primitive around the shared button and feedback state. */
  renderTooltip?: (button: ReactElement, status: "idle" | "copied" | "error") => ReactNode;
}) {
  const [status, setStatus] = useState<"idle" | "copied" | "error">("idle");
  const resetTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(
    () => () => {
      if (resetTimer.current) clearTimeout(resetTimer.current);
    },
    [],
  );
  const button = (
    <button
      type="button"
      className={cn("er-copy-button", className)}
      aria-label={label}
      title={renderTooltip ? undefined : status === "copied" ? copiedLabel : label}
      onClick={async (event) => {
        event.preventDefault();
        event.stopPropagation();
        try {
          await navigator.clipboard.writeText(value);
          setStatus("copied");
          onCopied?.();
        } catch (error) {
          setStatus("error");
          onError?.(error);
        }
        if (resetTimer.current) clearTimeout(resetTimer.current);
        resetTimer.current = setTimeout(() => setStatus("idle"), 1500);
      }}
    >
      {status === "copied" ? (
        <Check aria-hidden="true" />
      ) : kind === "id" ? (
        <Hash aria-hidden="true" />
      ) : (
        <Copy aria-hidden="true" />
      )}
      <span className="er-sr-only" role="status" aria-live="polite">
        {status === "copied" ? copiedLabel : status === "error" ? errorLabel : ""}
      </span>
    </button>
  );
  return renderTooltip ? renderTooltip(button, status) : button;
}
