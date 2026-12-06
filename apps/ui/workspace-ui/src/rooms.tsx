"use client";
import type { ReactNode } from "react";
import { ComposerSurface, ComposerInput, ComposerToolbar } from "./surfaces";
export { RoomFeed, RoomMessage } from "./surfaces";

/** Original console room entry. A room uses Ctrl/Cmd+Enter; plain Enter writes a line. */
export interface RoomComposerProps {
  value: string;
  onValueChange: (value: string) => void;
  onSubmit: () => void | Promise<void>;
  label: string;
  submitLabel: string;
  placeholder?: string;
  busy?: boolean;
  disabled?: boolean;
  maxLength?: number;
  reply?: ReactNode;
  controls?: ReactNode;
  hint?: ReactNode;
  error?: ReactNode;
  className?: string;
}
export function RoomComposer({
  value,
  onValueChange,
  onSubmit,
  label,
  submitLabel,
  placeholder,
  busy = false,
  disabled = false,
  maxLength,
  reply,
  controls,
  hint,
  error,
  className = "",
}: RoomComposerProps) {
  const canSubmit = !disabled && !busy && !!value.trim();
  const submit = () => {
    if (canSubmit) return onSubmit();
  };
  return (
    <form
      className={`er-room-composer ${className}`}
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      <ComposerSurface>
        {reply}
        <ComposerInput
          aria-label={label}
          value={value}
          onChange={(event) => onValueChange(event.target.value)}
          placeholder={placeholder}
          maxLength={maxLength}
          disabled={disabled}
          rows={3}
          onKeyDown={(event) => {
            if (
              !event.nativeEvent.isComposing &&
              event.key === "Enter" &&
              (event.ctrlKey || event.metaKey)
            ) {
              event.preventDefault();
              void submit();
            }
          }}
        />
        <ComposerToolbar>
          {controls}
          {hint && <span className="er-room-composer-hint">{hint}</span>}
          {error && (
            <span role="alert" className="er-work-error">
              {error}
            </span>
          )}
          <button type="submit" className="er-room-submit" disabled={!canSubmit} aria-busy={busy}>
            {submitLabel}
          </button>
        </ComposerToolbar>
      </ComposerSurface>
    </form>
  );
}
