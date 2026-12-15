import { apiPath } from "./api-path";
import {
  admitOfflineChat,
  forgetOfflineChat,
  offlineGeneration,
  rejectOffline,
} from "../client/offline";
import type { Question } from "./question-form";
import type { SignInNeeded } from "./sign-in-card";

// A recovered send may still name a model. Work Chat uses the Agent's model.
export function withoutModelChoice(body: unknown): unknown {
  if (!body || typeof body !== "object") return body;
  const record = body as { controls?: Record<string, unknown> };
  if (!record.controls || !("model_id" in record.controls)) return body;
  const { model_id: _model, ...controls } = record.controls;
  return { ...record, controls };
}

export type Config = {
  name: string;
  description?: string;
  logo?: string;
  interface_mode: "single_with_threads" | "multi_chat";
  features: { threads: boolean; files: boolean };
  view_placement?: "none" | "panel" | "page";
};
export type Session = {
  id: string;
  title?: string;
  parent_session_id?: string;
  status: string;
  archived?: boolean;
  pinned?: boolean;
  pending_approvals?: Array<{
    tool_call_id: string;
    answerable: boolean;
    tool_name?: string;
    arguments?: unknown;
  }>;
  pending_questions?: Array<{ tool_call_id: string; questions: Question[] }>;
  /** Sign-ins the latest turn stopped on (`subject: user` is this person's own). */
  sign_in_needed?: SignInNeeded[];
};
export type Event = {
  id?: string;
  sequence?: number;
  type: string;
  data: Record<string, unknown>;
};
export type FileInfo = {
  name: string;
  path: string;
  is_directory: boolean;
  is_readonly?: boolean;
};
export type FileContent = FileInfo & {
  content?: string;
  encoding?: string;
  revision?: string;
};
export type Work = {
  id: string;
  title?: string;
  kind: string;
  state: string;
  summary?: string;
  links?: { child_session_id?: string };
};
export async function api<T>(
  path: string,
  method = "GET",
  body?: unknown,
  idempotencyKey?: string,
): Promise<T> {
  const sessionRead = method === "GET" && /^sessions\/[^/]+$/.test(path);
  const requestedAt = Date.now();
  const epoch = offlineGeneration();
  const response = await fetch(apiPath(`${path}`), {
    method,
    headers:
      body === undefined
        ? {}
        : {
            "Content-Type": "application/json",
            "Idempotency-Key": idempotencyKey ?? crypto.randomUUID(),
          },
    body: body === undefined ? undefined : JSON.stringify(body),
    cache: "no-store",
  });
  if ([401, 403].includes(response.status)) rejectOffline(epoch);
  if (sessionRead && response.ok) {
    try {
      admitOfflineChat(path.split("/")[1], requestedAt, epoch);
    } catch {
      /* Live admission still succeeds without local storage. */
    }
  }
  if (response.status === 404 && /^sessions\/[^/]+$/.test(path)) {
    try {
      forgetOfflineChat(path.split("/")[1], epoch);
    } catch {
      /* Online errors still surface. */
    }
  }
  if (response.status === 401) throw new Error("Sign in to continue");
  if (!response.ok) {
    const data = await response.json().catch(() => null);
    const detail =
      typeof data?.detail === "string"
        ? data.detail
        : typeof data?.error === "string"
          ? data.error
          : "The request could not be completed";
    throw new Error(detail);
  }
  return response.json();
}
