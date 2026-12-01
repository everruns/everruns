/**
 * Decisions:
 * - The work log starts collapsed and stays collapsed while the turn runs. The
 *   header carries the live signal instead: a shimmering "Working for 12s", the
 *   latest step as a one-line status, and a count of failed tool calls. Tool
 *   rows only show when the user opens the section, and their choice sticks
 *   across the active → completed transition (no auto-open, no auto-collapse).
 * - Failures stay discoverable while collapsed through the header's counts. A
 *   failed tool call went back to the model and the turn carried on, so it is
 *   an "issue": amber warning triangle, never destructive red. Red is kept for
 *   runtime-marked errors, i.e. work that stopped (EVE-1236).
 * - `pinned` (the work report's plan while running, its result once done) and
 *   `attention` render outside the collapsible body, so the plan and cards that need the
 *   user (approvals, ask_user, connection setup) are never hidden by the fold.
 * - The body mounts only while open (and through the collapse transition). A
 *   turn can carry thousands of tool calls; rendering them folded made every
 *   streamed event re-render the whole hidden log. Pass `children` as a
 *   function so the folded log does not even build the elements.
 * - With `phase`, the same element is the turn status row from Enter on
 *   (knowledge/ui/chat-experience.md): Sending, Still connecting, Queued, then
 *   the work log. Only label, status, lead glyph and sheen change, so it never
 *   remounts. The chevron is dim and inert until the fold has steps.
 */
"use client";

import { useEffect, useId, useState, type ReactNode } from "react";
import { ChevronRight, AlertCircle, AlertTriangle } from "lucide-react";
import { cn } from "./utils";
import { formatWorkedDuration } from "./duration";
export type TurnRowPhase =
  | "sending"
  | "connecting"
  | "queued"
  | "starting"
  | "thinking"
  | "working"
  | "done"
  | "stopped";
export interface WorkLogLabels {
  sending: string;
  connecting: string;
  queued: string;
  queuedStatus: string;
  starting: string;
  waiting: string;
  thinking: string;
  working: string;
  workedFor: (duration: string) => string;
  workingFor: (duration: string) => string;
  stoppedAfter: (duration: string) => string;
  issues: (count: number) => string;
  errors: (count: number) => string;
}
const isLiveTurnPhase = (phase: TurnRowPhase) => phase !== "done" && phase !== "stopped";
const STILL_STARTING_MS = 15_000;
const failureTextClass = (severity: "error" | "issue") =>
  severity === "error" ? "er-work-error text-destructive" : "er-work-issue text-warning";
function FailureIcon({ severity }: { severity: "error" | "issue" }) {
  const Icon = severity === "error" ? AlertCircle : AlertTriangle;
  return <Icon aria-hidden="true" data-severity={severity} />;
}

export interface TurnWorkLogProps {
  labels: WorkLogLabels;
  /** Turn status row phase; when set it drives the label instead of `label`/`isActive`. */
  phase?: TurnRowPhase;
  /** Final duration for done and stopped phases. */
  durationMs?: number;
  /** Whether the fold has steps; without them the chevron is dim and inert. */
  hasSteps?: boolean;
  /** Label for completed work, e.g. "Worked for 33s". Ignored while active. */
  label?: string;
  isActive?: boolean;
  /** Turn start (epoch ms); drives the live "Working for …" counter. */
  startedAtMs?: number;
  /** Latest step, shown next to the label while the turn runs. */
  status?: string;
  /** Recoverable failures (failed tool calls the turn carried on from). */
  issueCount?: number;
  /** Failures the runtime marked fatal. */
  errorCount?: number;
  /** Work report content shown under the header: the plan, or the result. */
  pinned?: ReactNode;
  /** Content that must stay visible regardless of the fold. */
  attention?: ReactNode;
  children: ReactNode | (() => ReactNode);
}

function useElapsedMs(startedAtMs: number | undefined, isActive: boolean): number | null {
  // Keep SSR and the first hydration render identical; start the clock after mount.
  const [now, setNow] = useState<number | null>(null);

  useEffect(() => {
    if (!isActive || startedAtMs == null) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [isActive, startedAtMs]);

  if (!isActive || startedAtMs == null || now == null) return null;
  return Math.max(0, now - startedAtMs);
}

export function TurnWorkLog({
  labels,
  phase,
  durationMs,
  hasSteps = true,
  label = "",
  isActive: isActiveProp = false,
  startedAtMs,
  status,
  issueCount = 0,
  errorCount = 0,
  pinned,
  attention,
  children,
}: TurnWorkLogProps) {
  const [expanded, setExpanded] = useState(false);
  // True from the first open until the collapse transition finishes.
  const [bodyMounted, setBodyMounted] = useState(false);
  const bodyId = useId();
  const isActive = phase ? isLiveTurnPhase(phase) : isActiveProp;
  const timed = phase ? phase === "starting" || phase === "thinking" || phase === "working" : true;
  const elapsedMs = useElapsedMs(startedAtMs, isActive && timed);
  const canOpen = hasSteps;
  const open = expanded && canOpen;

  // CSS transitions may be disabled or interrupted. Do not retain a large hidden
  // body indefinitely when transitionend cannot fire (including reduced motion).
  useEffect(() => {
    if (open || !bodyMounted) return;
    const delay = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ? 0 : 220;
    const timer = window.setTimeout(() => setBodyMounted(false), delay);
    return () => window.clearTimeout(timer);
  }, [open, bodyMounted]);

  let headerLabel: string;
  let statusText = isActive ? status : undefined;
  if (phase === "sending") {
    headerLabel = labels.sending;
  } else if (phase === "connecting") {
    headerLabel = labels.connecting;
  } else if (phase === "queued") {
    headerLabel = labels.queued;
    statusText = labels.queuedStatus;
  } else if (phase === "done") {
    headerLabel = labels.workedFor(formatWorkedDuration(durationMs ?? 0));
  } else if (phase === "stopped") {
    headerLabel = labels.stoppedAfter(formatWorkedDuration(durationMs ?? 0));
  } else if (phase) {
    const seconds = Math.floor((elapsedMs ?? 0) / 1000);
    headerLabel = labels.workingFor(
      seconds < 60 ? `${seconds}s` : formatWorkedDuration(seconds * 1000),
    );
    if (phase === "starting") {
      statusText = (elapsedMs ?? 0) >= STILL_STARTING_MS ? labels.waiting : labels.starting;
    } else if (phase === "thinking") statusText = status || labels.thinking;
  } else {
    headerLabel = isActive
      ? elapsedMs != null && elapsedMs >= 1000
        ? labels.workingFor(formatWorkedDuration(Math.floor(elapsedMs / 1000) * 1000))
        : labels.working
      : label;
  }
  const showStatus = isActive && !!statusText;

  return (
    <div className="er-work-log animate-chat-row-in space-y-2" data-turn-phase={phase}>
      <button
        type="button"
        aria-expanded={canOpen ? open : undefined}
        aria-controls={canOpen ? bodyId : undefined}
        aria-disabled={!canOpen || undefined}
        onClick={() => {
          if (!canOpen) return;
          if (!expanded) setBodyMounted(true);
          setExpanded(!expanded);
        }}
        className={cn(
          "er-work-header group flex w-full min-w-0 items-center gap-2 pt-2 text-left text-sm text-muted-foreground transition-colors",
          canOpen ? "hover:text-foreground" : "cursor-default",
        )}
      >
        <span className="er-work-chevron flex min-h-5 min-w-5 items-center justify-center">
          {phase === "queued" ? (
            <span
              className="animate-turn-dot-pulse h-1.5 w-1.5 rounded-full bg-muted-foreground"
              data-testid="turn-queued-dot"
            />
          ) : (
            <ChevronRight
              className={cn(
                "h-4 w-4 transition-[transform,opacity] duration-200 ease-out motion-reduce:transition-none",
                open && "rotate-90",
                !canOpen && "opacity-40",
              )}
            />
          )}
        </span>
        <span
          className={cn(
            "er-work-label whitespace-nowrap font-medium tabular-nums",
            isActive && phase !== "queued" && "work-log-shimmer",
          )}
          aria-live="off"
        >
          {headerLabel}
        </span>
        {errorCount > 0 && (
          <span
            className={cn(
              "inline-flex shrink-0 items-center gap-1 whitespace-nowrap text-xs font-medium",
              failureTextClass("error"),
            )}
            data-testid="work-log-error-count"
          >
            <FailureIcon severity="error" />
            {labels.errors(errorCount)}
          </span>
        )}
        {issueCount > 0 && (
          <span
            className={cn(
              "inline-flex shrink-0 items-center gap-1 whitespace-nowrap text-xs font-medium",
              failureTextClass("issue"),
            )}
            data-testid="work-log-issue-count"
          >
            <FailureIcon severity="issue" />
            {labels.issues(issueCount)}
          </span>
        )}
        {showStatus && (
          <span
            key={statusText}
            className="animate-work-log-status-in min-w-0 shrink truncate text-muted-foreground/80"
            data-testid="work-log-status"
          >
            {statusText}
          </span>
        )}
        <span className="er-work-rule relative h-px min-w-4 flex-1 overflow-hidden bg-border transition-colors group-hover:bg-border/80">
          {isActive && phase && phase !== "queued" && (
            <span className="turn-rule-sheen" data-testid="turn-rule-sheen" />
          )}
        </span>
      </button>

      {pinned != null && <div className="er-work-pinned ml-7">{pinned}</div>}
      {attention != null && <div className="er-work-attention ml-7 space-y-3">{attention}</div>}

      <div
        id={bodyId}
        aria-hidden={!open}
        inert={!open}
        onTransitionEnd={(event) => {
          if (event.target === event.currentTarget && !open) setBodyMounted(false);
        }}
        className={cn(
          "er-work-body grid transition-all duration-200 ease-out",
          open ? "er-open grid-rows-[1fr] opacity-100" : "grid-rows-[0fr] opacity-0",
        )}
      >
        <div className="er-work-clip min-h-0 overflow-hidden">
          {(open || bodyMounted) && canOpen && (
            <div className="er-work-entries ml-7 space-y-3 pb-1">
              {typeof children === "function" ? children() : children}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

/** Newest entries shown when a work log opens; older ones load in pages. */
export const WORK_LOG_PAGE_SIZE = 200;

export interface WorkLogEntriesProps {
  earlierLabel: (count: number) => string;
  entries: ReactNode[];
}

/**
 * Renders the newest `WORK_LOG_PAGE_SIZE` entries of an opened work log, with
 * a control that reveals earlier ones a page at a time. Keeps a turn with
 * thousands of tool calls cheap to open and to update while it streams.
 */
export function WorkLogEntries({ entries, earlierLabel }: WorkLogEntriesProps) {
  const [visibleCount, setVisibleCount] = useState(WORK_LOG_PAGE_SIZE);
  const hiddenCount = Math.max(0, entries.length - visibleCount);

  return (
    <div className="er-work-entries-list space-y-3">
      {hiddenCount > 0 && (
        <button
          type="button"
          onClick={() => setVisibleCount((current) => current + WORK_LOG_PAGE_SIZE * 5)}
          className="text-xs text-muted-foreground underline-offset-4 transition-colors hover:text-foreground hover:underline"
        >
          {earlierLabel(hiddenCount)}
        </button>
      )}
      {hiddenCount > 0 ? entries.slice(hiddenCount) : entries}
    </div>
  );
}
