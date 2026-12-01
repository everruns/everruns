"use client";
import type { ComponentProps, ReactNode } from "react";

export function MessageBody({
  role,
  className = "",
  ...props
}: ComponentProps<"div"> & { role: "user" | "assistant" }) {
  return (
    <div
      {...props}
      data-message-role={role}
      className={`er-message er-message-${role} ${className}`}
    />
  );
}
export function ComposerSurface({ className = "", ...props }: ComponentProps<"div">) {
  return <div {...props} className={`er-composer ${className}`} />;
}
export function ComposerInput({ className = "", ...props }: ComponentProps<"textarea">) {
  return <textarea {...props} className={`er-composer-input ${className}`} />;
}
export function ComposerToolbar({ className = "", ...props }: ComponentProps<"div">) {
  return <div {...props} className={`er-composer-toolbar ${className}`} />;
}

/** The host supplies identity, translated labels and actions, never an organization client. */
export function RoomMessage({
  name,
  kind,
  time,
  dateTime,
  avatar,
  badges,
  children,
  actions,
  className = "",
}: {
  name: string;
  kind?: ReactNode;
  time: string;
  dateTime: string;
  avatar?: ReactNode;
  badges?: ReactNode;
  children: ReactNode;
  actions?: ReactNode;
  className?: string;
}) {
  return (
    <article className={`er-room-message ${className}`} aria-label={`${name} ${time}`}>
      {avatar ?? (
        <span className="er-member-tile" aria-hidden>
          {name.trim().slice(0, 1).toUpperCase() || "?"}
        </span>
      )}
      <div className="er-room-message-body">
        <div className="er-room-message-header">
          <strong>{name}</strong>
          {kind}
          <time dateTime={dateTime}>{time}</time>
          {badges}
        </div>
        <div className="er-room-message-content">{children}</div>
        {actions && <div className="er-room-message-actions">{actions}</div>}
      </div>
    </article>
  );
}
export function RoomFeed({
  children,
  label,
  empty,
}: {
  children: ReactNode;
  label: string;
  empty?: ReactNode;
}) {
  return (
    <div className="er-room-feed" role="log" aria-label={label} aria-live="polite">
      {empty ?? children}
    </div>
  );
}
