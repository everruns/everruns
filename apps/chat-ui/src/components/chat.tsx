"use client";
import { ChatMessage, ChatComposer, AttachmentList, CopyButton } from "@everruns/workspace-ui";
import { createPortal } from "react-dom";
import { useApplicationNavigation } from "./application-navigation";
import { usePresentation } from "../presentation/provider";

import { apiPath } from "./api-path";
import { useCallback, useEffect, useRef, useState } from "react";
import { MessageContent } from "./message-content";
import { FilePreview, downloadFile } from "./file-preview";
import { WorkLog, workForMessages } from "./work-log";
import { conversationMessages, orderedEvents, originLabel } from "./transcript";
import { ReactionBar } from "./reaction-bar";
import {
  applyReaction,
  loadReactions,
  reactionVersion,
  saveReaction,
  type ReactionsByMessage,
} from "./reactions";
import { SharedChat } from "./shared-chat";
import { QuestionForm, SecretQuestionForm, type Question } from "./question-form";
import { SignInCard, connectAccount, type SignInNeeded } from "./sign-in-card";
import { Account } from "./account";
import { Customizations } from "./customizations";
import { PublishedLanding, PublishedView, useWorkChatView } from "./published-view";
import { consumeSse, streamFailure } from "../client/sse";
import { presentViewer, type Viewer } from "../profile";
import { useOnline } from "../client/connection";
import { useDrawer } from "../client/drawer";
import {
  activateOffline,
  admitOfflineChat,
  clearOffline,
  forgetOfflineChat,
  offlineGeneration,
  readOffline,
  rejectOffline,
  saveOfflineChat,
} from "../client/offline";
import {
  recoveryKey,
  readRecovery,
  saveRecovery,
  saveDraft,
  clearRecovery,
  retryable,
  type PendingMessage,
} from "../client/recovery";

// A recovered send may still name a model. Work Chat uses the Agent's model.
function withoutModelChoice(body: unknown): unknown {
  if (!body || typeof body !== "object") return body;
  const record = body as { controls?: Record<string, unknown> };
  if (!record.controls || !("model_id" in record.controls)) return body;
  const { model_id: _model, ...controls } = record.controls;
  return { ...record, controls };
}

type Config = {
  name: string;
  description?: string;
  logo?: string;
  interface_mode: "single_with_threads" | "multi_chat";
  features: { threads: boolean; files: boolean };
  view_placement?: "none" | "panel" | "page";
};
type Session = {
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
type Event = {
  id?: string;
  sequence?: number;
  type: string;
  data: Record<string, unknown>;
};
type FileInfo = {
  name: string;
  path: string;
  is_directory: boolean;
  is_readonly?: boolean;
};
type FileContent = FileInfo & {
  content?: string;
  encoding?: string;
  revision?: string;
};
type Work = {
  id: string;
  title?: string;
  kind: string;
  state: string;
  summary?: string;
  links?: { child_session_id?: string };
};
async function api<T>(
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
export function Chat({ config, embedded = false }: { config: Config; embedded?: boolean }) {
  const { t } = usePresentation();
  const [entry, setEntry] = useState<{ share: string | null; chat: boolean }>();
  useEffect(() => {
    const params = new URLSearchParams(window.location.search);
    setEntry({
      share: params.get("share"),
      chat: params.get("surface") === "chat" || params.has("session"),
    });
  }, []);
  if (!entry) return <p role="status">{t("Loading chat…")}</p>;
  if (entry.share) return <SharedChat token={entry.share} name={config.name} />;
  if (config.view_placement === "page" && !entry.chat)
    return <PublishedLanding name={config.name} />;
  return <WorkChat config={config} embedded={embedded} />;
}
function WorkChat({ config, embedded }: { config: Config; embedded: boolean }) {
  const { t, locale } = usePresentation();
  const online = useOnline();
  const navigation = useApplicationNavigation();
  const [sessions, setSessions] = useState<Session[]>([]),
    [selected, setSelected] = useState<string | null>(null),
    [main, setMain] = useState<string | null>(null);
  const [conversationsReady, setConversationsReady] = useState(false);
  const [session, setSession] = useState<Session | null>(null),
    [events, setEvents] = useState<Event[]>([]),
    [draft, setDraft] = useState("");
  const [recoveryScope, setRecoveryScope] = useState<string | null | undefined>(undefined);
  const [pending, setPending] = useState<PendingMessage | undefined>();
  const [storageError, setStorageError] = useState(false);
  const recoveryRecords = useRef(new Map<string, { draft: string; pending?: PendingMessage }>());
  const promotedSelection = useRef<string | undefined>(undefined);
  const busyRef = useRef(false);
  const accessDenied = useRef(false);
  const retired = useRef(false);
  const newConversationKey = useRef<string | undefined>(undefined);
  const currentRef = useRef({ selected, scope: recoveryScope, draft });
  currentRef.current = { selected, scope: recoveryScope, draft };
  const newDraftId = embedded
    ? `new:${typeof location !== "undefined" ? location.pathname : ""}`
    : "new";
  const localKey = recoveryScope ? recoveryKey(recoveryScope, selected ?? newDraftId) : undefined;
  const selectionKey = localKey ?? `memory:${selected ?? "new"}`;
  const store = (key: string, value: { draft: string; pending?: PendingMessage }) => {
    if (retired.current) return;
    if (embedded && recoveryScope) {
      try {
        const saved = readOffline();
        if (
          saved?.scope !== recoveryScope ||
          (selected && saved.removed?.[selected] !== undefined)
        ) {
          setStorageError(true);
          return;
        }
      } catch {
        setStorageError(true);
      }
    }
    const previous = recoveryRecords.current.get(key);
    recoveryRecords.current.set(key, value);
    if (!key.startsWith("memory:")) {
      try {
        if (!storageError && previous?.pending === value.pending)
          saveDraft(key, value.draft, embedded);
        else saveRecovery(key, value, embedded);
        setStorageError(false);
      } catch {
        setStorageError(true);
      }
    }
  };
  useEffect(() => {
    const epoch = offlineGeneration();
    let stopped = false;
    api<{ scope?: string | null }>("chat/recovery")
      .then((value) => {
        if (stopped || (offlineGeneration() !== epoch && readOffline()?.scope !== value.scope))
          return;
        if (embedded && value.scope) {
          try {
            activateOffline(value.scope, epoch);
          } catch {
            setStorageError(true);
          }
        }
        setRecoveryScope(value.scope ?? null);
        setStorageError(!value.scope);
      })
      .catch(failRecovery);
    return () => {
      stopped = true;
    };
    function failRecovery(error: unknown) {
      setRecoveryScope(null);
      setStorageError(true);
      fail(error);
    }
  }, []);
  useEffect(() => {
    const promoted = promotedSelection.current === selectionKey;
    promotedSelection.current = undefined;
    if (promoted) return; // A first send keeps its live draft and files as the chat gains an id.
    let value = recoveryRecords.current.get(selectionKey) ?? {
      draft: "",
      pending: undefined,
    };
    if (localKey) {
      try {
        value = readRecovery(localKey, embedded);
        setStorageError(false);
      } catch {
        setStorageError(true);
      }
    }
    recoveryRecords.current.set(selectionKey, value);
    setDraft(value.draft);
    setPending(value.pending);
    setUpload([]);
  }, [selectionKey, localKey]);
  const changeDraft = (text: string) => {
    setDraft(text);
    store(selectionKey, {
      ...recoveryRecords.current.get(selectionKey),
      draft: text,
    });
  };
  const [busy, setBusy] = useState(false),
    [error, setError] = useState<string | null>(null),
    [signedIn, setSignedIn] = useState(true),
    [viewer, setViewer] = useState<Viewer | null>(null);
  const [work, setWork] = useState<Work[]>([]),
    [panel, setPanel] = useState<"work" | "files" | null>(null),
    [files, setFiles] = useState<FileInfo[]>([]),
    [path, setPath] = useState("/workspace"),
    [file, setFile] = useState<FileContent | null>(null),
    [edit, setEdit] = useState("");
  const [upload, setUpload] = useState<File[]>([]),
    [sidebar, setSidebar] = useState(false),
    [customizing, setCustomizing] = useState(false);
  const drawer = useDrawer(sidebar, () => setSidebar(false));
  const [search, setSearch] = useState(""),
    [archived, setArchived] = useState(false),
    [nextPage, setNextPage] = useState<string | null>(null);
  const [notice, setNotice] = useState(""),
    [effort, setEffort] = useState("");
  const [preview, setPreview] = useState(true);
  const [contextTab, setContextTab] = useState<"view" | "work">("view");
  const [workSearch, setWorkSearch] = useState("");
  const { view: agentView, save: saveView } = useWorkChatView(
    signedIn && (config.view_placement === "panel" || config.view_placement === "page"),
    selected,
  );
  const contextTabs = !!agentView && work.length > 4;
  const [reactions, setReactions] = useState<ReactionsByMessage>(new Map());
  const end = useRef<HTMLDivElement>(null),
    generation = useRef(0),
    lastSequence = useRef(0);
  const fail = useCallback((error: unknown) => {
    if (!navigator.onLine) return;
    const text = error instanceof Error ? error.message : "Chat temporarily unavailable";
    if (text === "Sign in to continue") {
      // The signed-out card is the sign-in prompt. An alert would stack a second one.
      accessDenied.current = true;
      setSignedIn(false);
      setError(null);
      return;
    }
    setError(text);
  }, []);
  useEffect(() => {
    if (!signedIn) {
      setViewer(null);
      return;
    }
    let stopped = false;
    api<unknown>("chat/profile")
      .then((value) => {
        if (!stopped) setViewer(presentViewer(value));
      })
      .catch(() => {
        if (!stopped) setViewer(null);
      });
    return () => {
      stopped = true;
    };
  }, [signedIn]);
  useEffect(() => {
    const timer = setInterval(async () => {
      try {
        const response = await fetch(apiPath("chat/config"), { cache: "no-store" });
        if (!response.ok) return;
        const next: Config = await response.json();
        if (
          next.interface_mode !== config.interface_mode ||
          next.name !== config.name ||
          next.description !== config.description ||
          next.logo !== config.logo ||
          next.view_placement !== config.view_placement ||
          next.features.files !== config.features.files ||
          next.features.threads !== config.features.threads
        )
          window.location.reload();
      } catch {
        /* Normal API status polling reports connection errors. */
      }
    }, 10000);
    return () => clearInterval(timer);
  }, [config]);
  useEffect(() => {
    const restore = () => {
      const value = new URLSearchParams(window.location.search).get("session");
      setSelected(
        value && value.length <= 128 && /^session_[A-Za-z0-9_-]+$/.test(value) ? value : null,
      );
    };
    restore();
    window.addEventListener("popstate", restore);
    return () => window.removeEventListener("popstate", restore);
  }, []);
  useEffect(() => {
    if (!selected) return;
    const url = new URL(window.location.href);
    if (url.searchParams.get("session") === selected) return;
    url.searchParams.set("session", selected);
    window.history.replaceState(null, "", url);
  }, [selected]);
  const refresh = useCallback(async () => {
    const list = await api<{ data: Session[]; next_page_token?: string }>(
      "sessions?limit=100&include_archived=true",
    );
    setNextPage(list.next_page_token ?? null);
    const roots = list.data.filter((session) => !session.parent_session_id);
    setSessions(roots);
    if (!accessDenied.current) setSignedIn(true);
    if (config.interface_mode === "single_with_threads") {
      const root = await api<Session>("chat/main", "POST", {});
      setMain(root.id);
      setSelected((current) => current ?? root.id);
    } else setSelected((current) => current ?? roots[0]?.id ?? null);
    setConversationsReady(true);
  }, [config.interface_mode]);
  useEffect(() => {
    refresh().catch(fail);
  }, [refresh, fail]);
  useEffect(() => {
    if (!selected) return;
    const epoch = ++generation.current;
    let stopped = false;
    let controller: AbortController | undefined;
    let retryDelay = 1500;
    let wakeRetry: (() => void) | undefined;
    let retryTimer: ReturnType<typeof setTimeout> | undefined;
    setEvents([]);
    setSession(null);
    setFile(null);
    setFiles([]);
    setWork([]);
    lastSequence.current = 0;
    const append = (incoming: Event[]) => {
      if (stopped || generation.current !== epoch) return;
      for (const event of incoming)
        lastSequence.current = Math.max(lastSequence.current, event.sequence ?? 0);
      setEvents((old) => {
        const byId = new Map(
          old.map((event) => [event.id ?? `${event.type}:${event.sequence}`, event]),
        );
        for (const event of incoming) {
          byId.set(event.id ?? `${event.type}:${event.sequence}`, event);
        }
        return [...byId.values()].slice(-5000);
      });
    };
    const report = (error: unknown) => {
      if (!stopped && generation.current === epoch) fail(error);
    };
    const status = async () => {
      if (accessDenied.current) return;
      const value = await api<Session>(`sessions/${selected}`);
      if (!stopped && !accessDenied.current) {
        setSession(value);
        setSessions((old) =>
          old.map((item) => (item.id === value.id ? { ...item, ...value } : item)),
        );
        setSignedIn(true);
      }
      const result = await api<{ data: Work[] }>(
        `sessions/${config.interface_mode === "single_with_threads" && main ? main : selected}/work`,
      );
      if (!stopped && !accessDenied.current) setWork(result.data);
    };
    const stream = async () => {
      while (!stopped) {
        try {
          controller = new AbortController();
          const loginEpoch = offlineGeneration();
          const response = await fetch(
            apiPath(`sessions/${selected}/sse?after_sequence=${lastSequence.current}`),
            { signal: controller.signal },
          );
          if (stopped || generation.current !== epoch) {
            await response.body?.cancel();
            return;
          }
          if (!response.ok) {
            if ([401, 403, 404].includes(response.status)) {
              if (response.status === 404) {
                try {
                  forgetOfflineChat(selected, loginEpoch);
                } catch {
                  /* Report the access error below. */
                }
              } else rejectOffline(loginEpoch);
              report(
                new Error(
                  response.status === 401
                    ? "Sign in to continue"
                    : "This chat is no longer available",
                ),
              );
              return;
            }
            throw new Error("Reconnecting to your chat…");
          }
          retryDelay = 1500;
          setError(null);
          await consumeSse(response.body!, (_type, data) => {
            try {
              const event = JSON.parse(data);
              if (event.type && event.data) append([event]);
            } catch {
              /* heartbeat/control frame */
            }
          });
        } catch (error) {
          report(streamFailure(error));
        }
        if (!stopped)
          await new Promise<void>((resolve) => {
            const done = () => {
              clearTimeout(retryTimer);
              wakeRetry = undefined;
              resolve();
            };
            wakeRetry = done;
            retryTimer = setTimeout(done, retryDelay * (0.8 + Math.random() * 0.4));
            retryDelay = Math.min(retryDelay * 2, 30000);
          });
      }
    };
    const wake = () => {
      if (navigator.onLine) {
        wakeRetry?.();
        void status().catch(report);
      }
    };
    window.addEventListener("online", wake);
    window.addEventListener("focus", wake);
    status().catch(report);
    void stream();
    const interval = setInterval(() => status().catch(report), 4000);
    return () => {
      stopped = true;
      controller?.abort();
      wakeRetry?.();
      clearTimeout(retryTimer);
      window.removeEventListener("online", wake);
      window.removeEventListener("focus", wake);
      clearInterval(interval);
    };
  }, [selected, main, config.interface_mode, config.features.threads, fail]);
  useEffect(() => {
    end.current?.scrollIntoView({ behavior: "smooth" });
  }, [events.length]);
  const create = async () => {
    if (!navigator.onLine) return;
    try {
      setError(null);
      const chat = await api<Session>("sessions", "POST", {});
      choose(chat.id);
      setSessions((old) => [chat, ...old]);
      setSidebar(false);
    } catch (error) {
      fail(error);
    }
  };
  const send = async (text = draft, { fromWidget = false, retry = false } = {}) => {
    const submittedFiles = fromWidget ? [] : upload;
    if (
      retired.current ||
      !navigator.onLine ||
      busyRef.current ||
      !conversationsReady ||
      session?.archived ||
      recoveryScope === undefined ||
      (pending && !retry) ||
      (!pending && !text.trim() && !submittedFiles.length)
    )
      return;
    const submittedDraft = draft,
      scope = recoveryScope;
    busyRef.current = true;
    setBusy(true);
    setError(null);
    let id = selected;
    const currentIntent = () => !retired.current && currentRef.current.scope === scope;
    try {
      if (!id) {
        const chat = await api<Session>(
          "sessions",
          "POST",
          {},
          (newConversationKey.current ??= crypto.randomUUID()),
        );
        if (!currentIntent()) return;
        newConversationKey.current = undefined;
        id = chat.id;
        const destination = scope ? recoveryKey(scope, id) : `memory:${id}`;
        store(destination, { draft: submittedDraft });
        if (currentRef.current.selected === null) {
          promotedSelection.current = destination;
          setSelected(id);
        }
        setSessions((old) => [chat, ...old]);
      }
      if (!currentIntent()) return;
      const key = scope ? recoveryKey(scope, id) : `memory:${id}`;
      let submission = pending;
      if (!submission) {
        const attachments = await Promise.all(
          submittedFiles.map(async (file) => ({
            name: file.name,
            media_type: file.type || "application/octet-stream",
            data: await new Promise<string>((resolve, reject) => {
              const reader = new FileReader();
              reader.onload = () => resolve(String(reader.result).split(",")[1]);
              reader.onerror = reject;
              reader.readAsDataURL(file);
            }),
          })),
        );
        if (!currentIntent()) return;
        submission = {
          key: crypto.randomUUID(),
          createdAt: Date.now(),
          fromWidget,
          body: {
            message: {
              role: "user",
              content: text.trim() ? [{ type: "text", text }] : [],
            },
            files: attachments,
            controls: {
              ...(effort ? { reasoning: { effort } } : {}),
            },
          },
        };
        store(key, {
          draft: recoveryRecords.current.get(key)?.draft ?? submittedDraft,
          pending: submission,
        });
        if (!selected && scope) store(recoveryKey(scope, newDraftId), { draft: "" });
        if (
          currentRef.current.scope === scope &&
          (currentRef.current.selected === id || currentRef.current.selected === null)
        )
          setPending(submission);
      }
      if (!retryable(submission))
        throw new Error(
          "This pending send is older than the retry window. Review the chat before sending again.",
        );
      if (!currentIntent()) return;
      await api(
        `sessions/${id}/messages`,
        "POST",
        withoutModelChoice(submission.body),
        submission.key,
      );
      const live = currentRef.current.scope === scope && currentRef.current.selected === id;
      const originalText = (
        (
          submission.body as {
            message?: { content?: Array<{ type: string; text?: string }> };
          }
        ).message?.content ?? []
      )
        .filter((part) => part.type === "text")
        .map((part) => part.text ?? "")
        .join("\n");
      const savedDraft = recoveryRecords.current.get(key)?.draft ?? submittedDraft;
      const nextDraft = !submission.fromWidget && savedDraft === originalText ? "" : savedDraft;
      store(key, { draft: nextDraft });
      if (live) {
        setDraft(nextDraft);
        setPending(undefined);
        if (!submission.fromWidget) setUpload([]);
      }
    } catch (error) {
      if (
        currentRef.current.scope === scope &&
        (currentRef.current.selected === id || currentRef.current.selected === null)
      )
        fail(error);
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  };
  const discard = () => {
    store(selectionKey, { draft });
    setPending(undefined);
  };
  const browse = async (next: string) => {
    if (!selected) return;
    const epoch = generation.current;
    try {
      const data = await api<{
        data?: FileInfo[];
        file?: FileContent;
        revision?: string;
      }>(`sessions/${selected}/files?path=${encodeURIComponent(next)}`);
      if (epoch !== generation.current) return;
      setError(null);
      if (data.file) {
        setFile({ ...data.file, revision: data.revision });
        setEdit(data.file.content ?? "");
        setPreview(/\.(html?|svg|csv|md|png|jpe?g|webp|gif)$/i.test(data.file.name));
      } else {
        setPath(next);
        setFiles(data.data ?? []);
        setFile(null);
      }
    } catch (error) {
      fail(error);
    }
  };
  const saveFile = async () => {
    if (!selected || !file) return;
    try {
      await api(`sessions/${selected}/files`, "POST", {
        path: file.path,
        expected_revision: file.revision,
        content: edit,
        encoding: file.encoding ?? "text",
      });
      await browse(file.path);
    } catch (error) {
      fail(error);
    }
  };
  const settings = async (change: Record<string, unknown>) => {
    if (!selected) return;
    try {
      const next = await api<Session>(`sessions/${selected}/settings`, "POST", change);
      setSession(next);
      await refresh();
    } catch (error) {
      fail(error);
    }
  };
  const addFiles = (incoming: FileList | File[]) => {
    if (busy || !navigator.onLine) return;
    const files = [...upload, ...Array.from(incoming)];
    if (files.length > 3 || files.reduce((size, file) => size + file.size, 0) > 4 * 1024 * 1024) {
      fail(new Error("Attach up to 3 files, totaling at most 4 MB"));
      return;
    }
    setUpload(files);
  };
  const ordered = orderedEvents(events);
  const messages = conversationMessages(ordered);
  useEffect(() => {
    if (
      !embedded ||
      !recoveryScope ||
      !selected ||
      session?.id !== selected ||
      accessDenied.current
    )
      return;
    const timer = setTimeout(() => {
      try {
        saveOfflineChat(recoveryScope, {
          id: selected,
          path: location.pathname,
          name: config.name,
          title: session.title || config.name,
          messages: conversationMessages(events),
        });
      } catch {
        setStorageError(true);
      }
    }, 250);
    return () => clearTimeout(timer);
  }, [embedded, recoveryScope, selected, session, events, config.name]);
  const reactionsSeen = reactionVersion(ordered);
  const turnWork = workForMessages(ordered);
  const turnState = ordered.findLast((event) =>
    ["turn.started", "turn.completed", "turn.failed", "turn.cancelled"].includes(event.type),
  );
  const running = turnState
    ? turnState.type === "turn.started"
    : ["active", "started"].includes(session?.status ?? "");
  // Read reactions when the conversation opens and whenever anyone reacts.
  useEffect(() => {
    if (!selected) return;
    let stale = false;
    loadReactions(selected)
      .then((value) => {
        if (!stale) setReactions(value);
      })
      .catch(() => {
        /* chips are an extra; the conversation still works without them */
      });
    return () => {
      stale = true;
    };
  }, [selected, reactionsSeen]);
  const react = (messageId: string, emoji: string, add: boolean) => {
    if (!selected) return;
    const sessionId = selected;
    setReactions((old) => applyReaction(old, messageId, emoji, add));
    saveReaction(sessionId, messageId, emoji, add).catch((error) => {
      setReactions((old) => applyReaction(old, messageId, emoji, !add));
      fail(error);
    });
  };
  const choose = (id: string) => {
    const url = new URL(window.location.href);
    url.searchParams.set("session", id);
    if (embedded && !navigator.onLine) {
      window.location.assign(url);
      return;
    }
    window.history.pushState(null, "", url);
    setSelected(id);
    setConversationsReady(true);
    setDraft("");
    setUpload([]);
    setNotice("");
    setSidebar(false);
    navigation?.close();
    setCustomizing(false);
    setWork([]);
  };
  const customizationAction = signedIn && online && (
    <button
      className={customizing ? "row customize selected" : "row customize"}
      onClick={() => {
        setCustomizing(true);
        setSidebar(false);
        navigation?.close();
      }}
    >
      {t("Customizations")}
    </button>
  );

  const sidebarContent = (
    <div className="chat-sidebar-content">
      {!embedded && (
        <div className="brand">
          <AgentLogo src={config.logo} variant="brand" />
          <span>{config.name}</span>
        </div>
      )}
      {config.interface_mode === "multi_chat" ? (
        <button className="primary" disabled={!online} onClick={create}>
          {t("＋ New chat")}
        </button>
      ) : (
        <button className="primary" onClick={() => main && choose(main)}>
          {t("Main chat")}
        </button>
      )}
      <div className="section-label">
        {config.interface_mode === "multi_chat" ? t("Chats") : t("Threads")}
      </div>
      <input
        aria-label={t("Search chats")}
        className="conversation-search"
        placeholder={t("Search chats…")}
        value={search}
        onChange={(event) => setSearch(event.target.value)}
      />
      {config.interface_mode === "multi_chat" && (
        <button className="archive-filter" onClick={() => setArchived(!archived)}>
          {archived ? t("Show active") : t("Show archived")}
        </button>
      )}
      <nav aria-label={t("Chats")}>
        {config.interface_mode === "multi_chat"
          ? sessions
              .filter(
                (chat) =>
                  Boolean(chat.archived) === archived &&
                  (chat.title ?? t("New chat")).toLowerCase().includes(search.toLowerCase()),
              )
              .sort((a, b) => Number(Boolean(b.pinned)) - Number(Boolean(a.pinned)))
              .map((chat) => (
                <button
                  key={chat.id}
                  className={selected === chat.id ? "row selected" : "row"}
                  onClick={() => choose(chat.id)}
                >
                  {chat.pinned ? "⌖ " : ""}
                  {chat.title || t("New chat")}
                </button>
              ))
          : work
              .filter(
                (task) =>
                  task.links?.child_session_id &&
                  (task.title ?? t("Work thread")).toLowerCase().includes(search.toLowerCase()),
              )
              .map((task) => (
                <button
                  key={task.id}
                  className="row"
                  onClick={() => choose(task.links!.child_session_id!)}
                >
                  {task.title || t("Work thread")}
                  <small>{t(task.state)}</small>
                </button>
              ))}
        {nextPage && config.interface_mode === "multi_chat" && (
          <button
            onClick={async () => {
              try {
                const page = await api<{
                  data: Session[];
                  next_page_token?: string;
                }>(
                  `sessions?include_archived=true&limit=100&page_token=${encodeURIComponent(nextPage)}`,
                );
                setSessions((old) => [
                  ...old,
                  ...page.data.filter(
                    (item) =>
                      !item.parent_session_id && !old.some((existing) => existing.id === item.id),
                  ),
                ]);
                setNextPage(page.next_page_token ?? null);
              } catch (error) {
                fail(error);
              }
            }}
          >
            {t("More chats")}
          </button>
        )}
      </nav>
      {!embedded && customizationAction}
      {!embedded && (
        <footer>
          {viewer ? <Account viewer={viewer} /> : <span>{t("Work Chat")}</span>}
          {signedIn ? (
            <button
              disabled={!online}
              onClick={async () => {
                retired.current = true;
                accessDenied.current = true;
                setRecoveryScope(null);
                setSignedIn(false);
                clearRecovery();
                clearOffline();
                recoveryRecords.current.clear();
                setDraft("");
                setPending(undefined);
                await fetch("/auth/logout", { method: "POST" });
                location.reload();
              }}
            >
              {t("Sign out")}
            </button>
          ) : (
            <a
              href={
                selected ? `/auth/start?session=${encodeURIComponent(selected)}` : "/auth/start"
              }
            >
              {t("Sign in")}
            </a>
          )}
        </footer>
      )}
    </div>
  );
  return (
    <div
      className={`app${embedded ? " embedded-chat" : " standalone-chat"}`}
      onDragOver={(event) => event.preventDefault()}
      onDrop={(event) => {
        event.preventDefault();
        addFiles(event.dataTransfer.files);
      }}
    >
      {embedded &&
        navigation?.footerTarget &&
        createPortal(customizationAction, navigation.footerTarget)}
      {embedded ? (
        navigation?.target && createPortal(sidebarContent, navigation.target)
      ) : (
        <>
          {sidebar && (
            <button
              className="navigation-backdrop standalone-backdrop"
              aria-label={t("Close navigation")}
              onClick={() => setSidebar(false)}
            />
          )}
          <aside
            ref={drawer}
            className={sidebar ? "sidebar open" : "sidebar"}
            role={sidebar ? "dialog" : undefined}
            aria-label={sidebar ? t("Chats") : undefined}
            aria-modal={sidebar ? true : undefined}
          >
            <button className="application-close-navigation" onClick={() => setSidebar(false)}>
              {t("Close navigation")}
            </button>
            {sidebarContent}
          </aside>
        </>
      )}
      {customizing && <Customizations onBack={() => setCustomizing(false)} />}
      <main hidden={customizing} inert={!embedded && sidebar}>
        <header>
          <button
            className="mobile-menu"
            aria-expanded={embedded ? undefined : sidebar}
            aria-label={t("Toggle chats")}
            onClick={() => (embedded ? navigation?.open() : setSidebar(!sidebar))}
          >
            ☰
          </button>
          <div>
            <strong>{session?.title || config.name}</strong>
            <small>{!online ? t("Offline copy") : running ? t("Working") : t("Ready")}</small>
          </div>
          <div className="header-actions">
            {selected && online && (
              <details className="conversation-menu">
                <summary aria-label={t("Chat actions")}>•••</summary>
                <div>
                  {(config.interface_mode === "multi_chat" || session?.parent_session_id) && (
                    <>
                      <button
                        onClick={() => {
                          const title = prompt(t("Chat title"), session?.title ?? "");
                          if (title !== null) void settings({ title });
                        }}
                      >
                        {t("Rename")}
                      </button>
                      <button onClick={() => settings({ pinned: !session?.pinned })}>
                        {session?.pinned ? t("Unpin") : t("Pin")}
                      </button>
                      <button onClick={() => settings({ archived: !session?.archived })}>
                        {session?.archived ? t("Reopen") : t("Archive")}
                      </button>
                    </>
                  )}
                  <button
                    onClick={async () => {
                      if (
                        !confirm(
                          t(
                            "Share this chat's messages and widgets, including future messages, with anyone who has the link? Workspace files stay private.",
                          ),
                        )
                      )
                        return;
                      try {
                        const result = await api<{ token: string }>(
                          `sessions/${selected}/share`,
                          "POST",
                          {},
                        );
                        const url = new URL(location.href);
                        url.search = "";
                        url.searchParams.set("share", result.token);
                        try {
                          await navigator.clipboard.writeText(url.toString());
                          setNotice("Read-only link copied. A new link replaces the previous one.");
                        } catch {
                          setNotice(t("Read-only link: {url}", { url: url.toString() }));
                        }
                      } catch (error) {
                        fail(error);
                      }
                    }}
                  >
                    {t("Share read-only link")}
                  </button>
                  <button
                    onClick={async () => {
                      try {
                        await api(`sessions/${selected}/share`, "DELETE");
                        setNotice("Public links revoked.");
                      } catch (error) {
                        fail(error);
                      }
                    }}
                  >
                    {t("Revoke public links")}
                  </button>
                </div>
              </details>
            )}

            {config.view_placement === "page" && agentView && (
              <a
                className="published-page-link"
                href={embedded ? location.pathname : "/"}
                aria-label={agentView.title}
              >
                {t("View page")}
              </a>
            )}
            <button
              aria-expanded={panel === "work"}
              aria-label={agentView ? t("Chat panel") : undefined}
              onClick={() => setPanel(panel === "work" ? null : "work")}
            >
              {agentView ? (
                <svg
                  aria-hidden="true"
                  width="16"
                  height="16"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="1.7"
                >
                  <rect x="3" y="3" width="18" height="18" rx="2" />
                  <path d="M14 3v18" />
                </svg>
              ) : (
                <>
                  {config.features.threads ? t("Threads") : t("Work")}{" "}
                  <span>{work.length || ""}</span>
                </>
              )}
            </button>
            {config.features.files && (
              <button
                disabled={!online}
                onClick={() => {
                  setPanel(panel === "files" ? null : "files");
                  browse(path);
                }}
              >
                {t("Workspace")}
              </button>
            )}
          </div>
        </header>
        <section className="conversation" aria-label={t("Chat")}>
          {!messages.length && (
            <div className="welcome">
              <AgentLogo src={config.logo} variant="welcome" />
              <h1>{config.name}</h1>
              <p>
                {config.description ||
                  t("Bring a question, a task, or something you want to build.")}
              </p>
            </div>
          )}
          {messages.map((message, index) => {
            const next = messages[index + 1];
            const ownWork =
              message.role === "user" && (!next || next.role === "user")
                ? (turnWork.byUser.get(message.id) ?? [])
                : [];
            if (message.origin) {
              return (
                <div key={message.id}>
                  <p className="automatic">
                    <span className="sr-only">{t("Automatic message:")}</span>
                    {originLabel(message.origin, t)}
                  </p>
                  {ownWork.length > 0 && (
                    <WorkLog
                      sessionId={selected ?? undefined}
                      onDraft={changeDraft}
                      events={ownWork}
                      running={running && index === messages.length - 1}
                    />
                  )}
                </div>
              );
            }
            return (
              <div key={message.id}>
                <ChatMessage
                  role={message.role === "user" ? "user" : "assistant"}
                  latest={message.id === messages.at(-1)?.id}
                  speaker={
                    <span className="sr-only">
                      {message.role === "user" ? t("You") : t("Assistant")}
                    </span>
                  }
                  work={
                    message.role !== "user" ? (
                      <WorkLog
                        sessionId={selected ?? undefined}
                        onDraft={changeDraft}
                        events={turnWork.logs.get(message.id) ?? []}
                      />
                    ) : undefined
                  }
                  actions={
                    message.role !== "user" ? (
                      <CopyButton
                        value={message.text}
                        label={t("Copy message")}
                        copiedLabel={t("Message copied.")}
                        errorLabel={t("Copy failed")}
                        onCopied={() => setNotice("Message copied.")}
                        onError={fail}
                      />
                    ) : undefined
                  }
                >
                  <MessageContent
                    text={message.text}
                    streaming={running && message.id === messages.at(-1)?.id}
                    onMessage={
                      online && !session?.archived && !running && !busy
                        ? (text) => send(text, { fromWidget: true })
                        : undefined
                    }
                    onFile={
                      config.features.files
                        ? (path) => {
                            setPanel("files");
                            void browse(path);
                          }
                        : undefined
                    }
                  />
                </ChatMessage>
                {online && message.id.startsWith("message_") && (
                  <ReactionBar
                    reactions={reactions.get(message.id) ?? []}
                    onToggle={(emoji, add) => react(message.id, emoji, add)}
                    alwaysShowButton={message.role !== "user" && message.id === messages.at(-1)?.id}
                  />
                )}
                {ownWork.length > 0 && (
                  <WorkLog
                    sessionId={selected ?? undefined}
                    onDraft={changeDraft}
                    events={ownWork}
                    running={running && index === messages.length - 1}
                  />
                )}
              </div>
            );
          })}
          {!!work.length && (
            <div className="work-chips">
              {work.slice(0, 8).map((task) => (
                <button
                  key={task.id}
                  onClick={() =>
                    task.links?.child_session_id
                      ? choose(task.links.child_session_id)
                      : setPanel("work")
                  }
                >
                  {task.title || t("Background work")}{" "}
                  <small>{t(task.state.replaceAll("_", " "))}</small>
                </button>
              ))}
            </div>
          )}
          {session?.pending_approvals?.map((approval) => (
            <section className="request" key={approval.tool_call_id}>
              <strong>
                {approval.answerable
                  ? t("Approve {name}?", { name: approval.tool_name ?? "" })
                  : t("Waiting for operator approval")}
              </strong>
              {approval.answerable && (
                <>
                  <pre>{JSON.stringify(approval.arguments, null, 2)}</pre>
                  <button
                    disabled={!online}
                    onClick={() =>
                      api(`sessions/${selected}/tool-approvals`, "POST", {
                        decisions: [
                          {
                            tool_call_id: approval.tool_call_id,
                            decision: "allow",
                          },
                        ],
                      }).catch(fail)
                    }
                  >
                    {t("Allow once")}
                  </button>
                  <button
                    disabled={!online}
                    onClick={() =>
                      api(`sessions/${selected}/tool-approvals`, "POST", {
                        decisions: [
                          {
                            tool_call_id: approval.tool_call_id,
                            decision: "reject",
                          },
                        ],
                      }).catch(fail)
                    }
                  >
                    {t("Reject")}
                  </button>
                </>
              )}
            </section>
          ))}
          <fieldset className="connection-actions" disabled={!online}>
            {session?.pending_questions?.map((request) =>
              request.questions.length === 1 && request.questions[0].kind === "secret" ? (
                <SecretQuestionForm
                  key={request.tool_call_id}
                  question={request.questions[0]}
                  onSave={(value) =>
                    api(`sessions/${selected}/secret-answer`, "POST", {
                      tool_call_id: request.tool_call_id,
                      question_id: request.questions[0].id,
                      value,
                    })
                      .then(() => {})
                      .catch(fail)
                  }
                  onDecline={() =>
                    api(`sessions/${selected}/question-answers`, "POST", {
                      tool_call_id: request.tool_call_id,
                      status: "declined",
                      answers: [],
                    })
                      .then(() => {})
                      .catch(fail)
                  }
                />
              ) : (
                <QuestionForm
                  key={request.tool_call_id}
                  questions={request.questions}
                  onSubmit={(answers) =>
                    api(`sessions/${selected}/question-answers`, "POST", {
                      tool_call_id: request.tool_call_id,
                      status: "answered",
                      answers,
                    })
                      .then(() => {})
                      .catch(fail)
                  }
                />
              ),
            )}
            {session?.sign_in_needed?.map((need) => (
              <SignInCard
                key={`sign-in:${need.server}`}
                need={need}
                onConnect={() => connectAccount(need.provider).catch(fail)}
                onRetry={(text) => send(text, { fromWidget: true })}
              />
            ))}
          </fieldset>
          <div ref={end} />
        </section>
        <div className="composer-area">
          {!online && (
            <p className="offline-status" role="status">
              {t("Offline · You can read saved chats and write drafts")}
            </p>
          )}
          {notice && (
            <p role="status" className="notice">
              {t(notice)}
            </p>
          )}
          {session?.archived && (
            <p className="notice">
              {t("Archived chat.")}{" "}
              <button onClick={() => settings({ archived: false })}>{t("Reopen")}</button>
            </p>
          )}
          {storageError && (
            <p role="alert">
              {t(
                "Recovery storage is unavailable. Keep this tab open and copy unsent text before leaving.",
              )}
            </p>
          )}
          {pending && (
            <div className="request" role="status">
              {t(
                "Message delivery is unconfirmed. Retry checks the original send. Discard only removes the local copy.",
              )}
              <button
                type="button"
                disabled={busy || !online}
                onClick={() => void send(draft, { retry: true })}
              >
                {t("Retry message")}
              </button>
              <button type="button" disabled={busy} onClick={discard}>
                {t("Discard local copy")}
              </button>
            </div>
          )}
          {error && online && (
            <div role="alert" className="error">
              {t(error)}
            </div>
          )}
          {!signedIn ? (
            <div className="signin">
              <p>{t("Sign in to start working with {name}.", { name: config.name })}</p>
              <a
                className="primary"
                href={
                  selected ? `/auth/start?session=${encodeURIComponent(selected)}` : "/auth/start"
                }
              >
                {t("Continue to sign in →")}
              </a>
            </div>
          ) : (
            <ChatComposer
              value={draft}
              onValueChange={changeDraft}
              onSubmit={() => send()}
              disabled={!conversationsReady || !!session?.archived || recoveryScope === undefined}
              canSubmit={
                online &&
                !busy &&
                !pending &&
                !session?.archived &&
                recoveryScope !== undefined &&
                (!!draft.trim() || !!upload.length)
              }
              busy={busy}
              active={
                online &&
                (running ||
                  !!session?.pending_questions?.length ||
                  !!session?.pending_approvals?.length)
              }
              onStop={() => {
                void api(`sessions/${selected}/cancel`, "POST", {}).catch(fail);
              }}
              placeholder={t("Ask anything, or describe the work…")}
              onAddFiles={online ? addFiles : undefined}
              hasAttachments={upload.length > 0}
              onPaste={(event) => {
                if (event.clipboardData.files.length) {
                  event.preventDefault();
                  addFiles(event.clipboardData.files);
                }
              }}
              attachments={
                <AttachmentList
                  attachments={upload.map((file, index) => ({
                    id: String(index),
                    name: file.name,
                    size: file.size,
                    status: "pending",
                  }))}
                  onRemove={(id) =>
                    setUpload((old) => old.filter((_, index) => index !== Number(id)))
                  }
                  labels={{
                    remove: (name) => t("Remove {name}", { name }),
                    error: t("Upload failed"),
                    uploading: t("Sending…"),
                  }}
                />
              }
              controls={
                <>
                  <select
                    aria-label={t("Reasoning effort")}
                    value={effort}
                    onChange={(event) => setEffort(event.target.value)}
                  >
                    <option value="">{t("Default effort")}</option>
                    <option value="low">{t("Low")}</option>
                    <option value="medium">{t("Medium")}</option>
                    <option value="high">{t("High")}</option>
                  </select>
                  <span>{t("Enter to send · Shift + Enter for a new line")}</span>
                </>
              }
              labels={{
                message: t("Message"),
                send: t("Send ↑"),
                stop: t("Stop"),
                attach: t("Attach files"),
                uploading: t("Sending…"),
                commands: t("Available commands"),
                noCommands: t("No matching commands"),
                participants: t("Address a participant"),
                noParticipants: t("No participants available"),
                noMatchingParticipants: t("No matching participants"),
                removeMention: (name) => t("Remove {name}", { name }),
                startVoice: t("Start voice session"),
                endVoice: t("End voice session"),
              }}
            />
          )}
        </div>
      </main>
      {panel && (
        <aside className="context">
          <div className="context-header">
            <strong>
              {panel === "files"
                ? t("Workspace")
                : config.features.threads
                  ? t("Work & threads")
                  : t("Work activity")}
            </strong>
            <button aria-label={t("Close panel")} onClick={() => setPanel(null)}>
              ×
            </button>
          </div>
          {panel === "work" ? (
            <>
              {contextTabs && (
                <nav className="view-context-tabs" aria-label={t("Panel sections")}>
                  <button
                    type="button"
                    aria-pressed={contextTab === "view"}
                    onClick={() => setContextTab("view")}
                  >
                    {agentView.title}
                  </button>
                  <button
                    type="button"
                    aria-pressed={contextTab === "work"}
                    onClick={() => setContextTab("work")}
                  >
                    {config.features.threads ? t("Threads") : t("Work")}
                  </button>
                </nav>
              )}
              {agentView && (!contextTabs || contextTab === "view") && (
                <PublishedView
                  key={(selected ?? "agent") + ":" + agentView.revision}
                  view={agentView}
                  saveLayout={saveView}
                  translate={t}
                  locale={locale}
                />
              )}
              {contextTabs && contextTab === "work" && (
                <input
                  className="context-search"
                  aria-label={t("Search work threads")}
                  placeholder={t("Search threads…")}
                  value={workSearch}
                  onChange={(event) => setWorkSearch(event.target.value)}
                />
              )}
              {(!contextTabs || contextTab === "work") &&
                work
                  .filter(
                    (task) =>
                      !contextTabs ||
                      !workSearch.trim() ||
                      (task.title ?? "").toLowerCase().includes(workSearch.trim().toLowerCase()),
                  )
                  .map((task) => (
                    <section className="task" key={task.id}>
                      <small>{t(task.state)}</small>
                      <h3>{task.title || t("Background work")}</h3>
                      <p>{task.summary}</p>
                      {task.links?.child_session_id && (
                        <button onClick={() => choose(task.links!.child_session_id!)}>
                          {t("Open thread →")}
                        </button>
                      )}
                    </section>
                  ))}
            </>
          ) : (
            <>
              <div className="file-nav">
                <button onClick={() => browse("/workspace")}>{t("Workspace")}</button>
                <button onClick={() => browse("/attachments")}>{t("Attachments")}</button>
              </div>
              <p className="file-path">{path}</p>
              {file ? (
                <div className="file-preview">
                  <button onClick={() => setFile(null)}>{t("← Files")}</button>
                  <h3>{file.name}</h3>
                  <button onClick={() => browse(file.path)}>{t("Reload file")}</button>
                  <button onClick={() => downloadFile(file)}>{t("Download")}</button>
                  {file.encoding !== "base64" && (
                    <button onClick={() => setPreview(!preview)}>
                      {preview ? t("Edit source") : t("Preview")}
                    </button>
                  )}
                  {preview ? (
                    <FilePreview file={file} />
                  ) : (
                    <>
                      <textarea
                        aria-label={t("File content")}
                        value={edit}
                        readOnly={file.is_readonly}
                        onChange={(event) => setEdit(event.target.value)}
                      />
                      {!file.is_readonly && <button onClick={saveFile}>{t("Save changes")}</button>}
                    </>
                  )}
                  {!file.is_readonly && (
                    <button
                      onClick={async () => {
                        if (!confirm(t("Delete {name}?", { name: file.name }))) return;
                        try {
                          await api(
                            `sessions/${selected}/files?path=${encodeURIComponent(file.path)}`,
                            "DELETE",
                          );
                          browse(path);
                        } catch (error) {
                          fail(error);
                        }
                      }}
                    >
                      {t("Delete file")}
                    </button>
                  )}
                </div>
              ) : (
                files.map((file) => (
                  <button className="row" key={file.path} onClick={() => browse(file.path)}>
                    {file.is_directory ? "▸" : "▤"} {file.name}
                  </button>
                ))
              )}
            </>
          )}
        </aside>
      )}
    </div>
  );
}
function AgentLogo({ src, variant }: { src?: string; variant: "brand" | "welcome" }) {
  const [failed, setFailed] = useState(false);
  if (!src || failed)
    return (
      <span className={variant === "brand" ? "brand-mark" : "mark"} aria-hidden="true">
        ◉
      </span>
    );
  return (
    <img
      className={variant === "brand" ? "brand-logo" : "mark-logo"}
      src={src}
      alt=""
      onError={() => setFailed(true)}
    />
  );
}
