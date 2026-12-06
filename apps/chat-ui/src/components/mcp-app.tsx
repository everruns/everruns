"use client";
import { useEffect, useRef, useState } from "react";
import { McpAppFrame, type McpAppDisplayMode } from "@everruns/generative-ui/mcp-app-frame";
import {
  readMcpAppCall,
  callToolResultFor,
  type McpAppView,
  type McpAppToolCallResponse,
} from "@everruns/generative-ui/mcp-apps";
import { apiPath } from "./api-path";
import type { ChatEvent } from "./work-log";
type Confirmation = { title: string; description?: string; resolve: (answer: boolean) => void };

export function McpApp({
  event,
  sessionId,
  onDraft,
}: {
  event: ChatEvent;
  sessionId: string;
  onDraft: (text: string) => void;
}) {
  const app = readMcpAppCall(event.data.details);
  const [view, setView] = useState<McpAppView>();
  const [error, setError] = useState<string>();
  const [attempt, setAttempt] = useState(0);
  const [mode, setMode] = useState<McpAppDisplayMode>("inline");
  const [height, setHeight] = useState(360);
  const [confirmation, setConfirmation] = useState<Confirmation>();
  const pending = useRef<Confirmation | undefined>(undefined);
  const active = useRef(true);
  const base = `sessions/${encodeURIComponent(sessionId)}/mcp-apps/${encodeURIComponent(event.id ?? "")}`;
  async function request<T>(path: string, body?: unknown): Promise<T> {
    const response = await fetch(apiPath(`${base}/${path}`), {
      method: body === undefined ? "GET" : "POST",
      headers: body === undefined ? undefined : { "Content-Type": "application/json" },
      body: body === undefined ? undefined : JSON.stringify(body),
      cache: "no-store",
    });
    if (!response.ok)
      throw new Error(
        response.status === 401 || response.status === 403
          ? "Sign in to use this app."
          : "The app is unavailable. Try again.",
      );
    return response.json();
  }
  useEffect(() => {
    active.current = true;
    setError(undefined);
    request<McpAppView>("view")
      .then((value) => {
        if (active.current) setView(value);
      })
      .catch((error) => {
        if (active.current) setError(error.message);
      });
    return () => {
      active.current = false;
      pending.current?.resolve(false);
    };
    // Each event/session has a separate keyed component. Retry reloads its view.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [attempt]);
  if (!app || view?.interactive_views === "off") return null;
  const decide = (answer: boolean) => {
    pending.current?.resolve(answer);
    pending.current = undefined;
    setConfirmation(undefined);
  };
  return (
    <section
      className={`mcp-app ${mode === "fullscreen" ? "mcp-app-fullscreen" : ""}`}
      aria-label={`App from ${app.server}`}
    >
      <header>
        <span>App · {app.server}</span>
        <button onClick={() => setMode(mode === "inline" ? "fullscreen" : "inline")}>
          {mode === "inline" ? "Expand app" : "Close expanded app"}
        </button>
      </header>
      {error ? (
        <p role="alert">
          {error} <button onClick={() => setAttempt((value) => value + 1)}>Retry app</button>
        </p>
      ) : !view ? (
        <p role="status">Loading app…</p>
      ) : (
        <McpAppFrame
          src={apiPath(`${base}/view?document=1`)}
          html={view.html}
          policy={view.policy}
          tool={{ name: app.tool }}
          toolCallId={String(event.data.tool_call_id ?? event.id)}
          toolInput={view.tool_input ?? {}}
          toolResult={
            (event.data.mcp_app_result as Record<string, unknown> | undefined) ??
            callToolResultFor(
              undefined,
              event.data.success === false ? "Tool failed" : undefined,
              app,
            )
          }
          displayMode={mode}
          theme="light"
          locale={typeof navigator === "undefined" ? "en" : navigator.language}
          title={`App from ${app.server}`}
          height={mode === "fullscreen" ? "calc(100dvh - 5rem)" : height}
          onHeight={setHeight}
          handlers={{
            ...(view.can_call_tools
              ? {
                  callTool: async (name, args) => {
                    if (pending.current) throw new Error("Finish the current confirmation first.");
                    let result = await request<McpAppToolCallResponse>("tools-call", {
                      name,
                      arguments: args,
                    });
                    if (result.status === "confirmation_required") {
                      if (pending.current)
                        throw new Error("Finish the current confirmation first.");
                      const details = result;
                      const agreed = await new Promise<boolean>((resolve) => {
                        const next = {
                          title: details.title,
                          description: details.description,
                          resolve,
                        };
                        pending.current = next;
                        setConfirmation(next);
                      });
                      if (!agreed || !active.current) throw new Error("Tool call cancelled.");
                      result = await request<McpAppToolCallResponse>("tools-call", {
                        name,
                        arguments: args,
                        confirmed: true,
                      });
                    }
                    if (result.status !== "done") throw new Error("Confirmation required.");
                    return result.result;
                  },
                  readResource: (uri) =>
                    request<Record<string, unknown>>("resources-read", { uri }),
                }
              : {}),
            openLink: (url) => window.open(url, "_blank", "noopener,noreferrer"),
            message: (text) => {
              if (active.current) onDraft(text);
            },
            requestDisplayMode: (next) => {
              setMode(next);
              return next;
            },
          }}
        />
      )}
      {confirmation && (
        <div
          role="dialog"
          aria-modal="true"
          aria-label="Confirm app action"
          className="mcp-app-confirmation"
        >
          <h3>Allow {confirmation.title}?</h3>
          <p>{confirmation.description || "This app wants to run a tool that can make changes."}</p>
          <button onClick={() => decide(false)}>Cancel</button>
          <button autoFocus onClick={() => decide(true)}>
            Allow
          </button>
        </div>
      )}
    </section>
  );
}
