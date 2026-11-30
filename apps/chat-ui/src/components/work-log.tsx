"use client";
import { usePresentation } from "../presentation/provider";
import { McpApp } from "./mcp-app";
import { orderedEvents } from "./transcript";
export type ChatEvent = {
  id?: string;
  sequence?: number;
  ts?: string;
  type: string;
  data: Record<string, unknown>;
};
const COMMUNICATION = new Set(["send_message", "channel_post_message", "no_reply"]);

function toolName(event: ChatEvent) {
  const call = event.data.tool_call as { name?: string } | undefined;
  return String(event.data.tool_name ?? call?.name ?? "");
}

function replyId(event: ChatEvent) {
  if (event.type === "conversation.message") {
    return typeof event.data.message_id === "string" ? event.data.message_id : undefined;
  }
  if (!event.type.startsWith("output.message.")) return;
  const message = event.data.message as { id?: string } | undefined;
  const id = message?.id ?? event.data.message_id ?? event.data.id;
  return typeof id === "string" ? id : undefined;
}

function userMessageId(event: ChatEvent) {
  const message = event.data.message as { id?: string } | undefined;
  const id = message?.id ?? event.id;
  return typeof id === "string" && id ? id : undefined;
}

export function workForMessages(events: ChatEvent[]) {
  const logs = new Map<string, ChatEvent[]>();
  const byUser = new Map<string, ChatEvent[]>();
  let current: ChatEvent[] = [];
  let userId: string | undefined;
  // A reply id belongs to the turn that produced it. A later delta must not
  // replace that turn's work with the next turn's tools.
  const closed = new Set<string>();
  for (const event of orderedEvents(events)) {
    if (event.type === "input.message") {
      for (const id of logs.keys()) closed.add(id);
      current = [];
      userId = userMessageId(event);
      if (userId) byUser.set(userId, []);
      continue;
    }
    if (
      (event.type === "tool.started" || event.type === "tool.completed") &&
      !COMMUNICATION.has(toolName(event))
    ) {
      current.push(event);
      if (userId) byUser.set(userId, [...current]);
    }
    const id = replyId(event);
    if (id && !closed.has(id)) logs.set(id, [...current]);
  }
  return { logs, byUser, pending: current };
}
export function WorkLog({
  events,
  running = false,
  sessionId,
  onDraft,
}: {
  events: ChatEvent[];
  running?: boolean;
  sessionId?: string;
  onDraft?: (text: string) => void;
}) {
  const { t, locale } = usePresentation();
  const steps = new Map<string, { label: string; done: boolean; failed: boolean }>();
  for (const event of events) {
    const call = event.data.tool_call as { id?: string; name?: string } | undefined;
    const id = String(call?.id ?? event.data.tool_call_id ?? event.id);
    const old = steps.get(id);
    steps.set(id, {
      label:
        old?.label ??
        String(
          event.data.narration ??
            event.data.display_name ??
            event.data.tool_name ??
            call?.name ??
            event.data.activity ??
            t("Tool activity"),
        ),
      done: event.type === "tool.completed",
      failed: event.data.success === false,
    });
  }
  if (!steps.size && !running) return null;
  return (
    <>
      <details className="activity">
        <summary>
          {running ? t("Working") : t("Worked")} ·{" "}
          {t("Steps: {count}", { count: new Intl.NumberFormat(locale).format(steps.size) })}
        </summary>
        {[...steps.entries()].map(([id, step]) => (
          <div key={id}>
            <span aria-label={step.failed ? t("Failed") : step.done ? t("Completed") : t("Running")}>
              {step.failed ? "!" : step.done ? "✓" : "◌"}
            </span>{" "}
            {step.label}
          </div>
        ))}
      </details>
      {sessionId &&
        onDraft &&
        events
          .filter((event) => event.type === "tool.completed" && event.id && event.data.details)
          .map((event) => (
            <McpApp
              key={`${sessionId}:${event.id}`}
              event={event}
              sessionId={sessionId}
              onDraft={onDraft}
            />
          ))}
    </>
  );
}
