"use client";
import { usePresentation } from "../presentation/provider";
import { useEffect, useMemo, useRef, useState } from "react";
import { usePathname } from "next/navigation";
import { Chat } from "./chat";
import { activateOffline, offlineGeneration, rejectOffline } from "../client/offline";
import { ApplicationNavigation, type Resource } from "./application-navigation";
import {
  FileWorkspace,
  RoomMessage as SharedRoomMessage,
  RoomFeed,
  RoomComposer,
  type WorkspaceFileSource,
} from "@everruns/workspace-ui";
import { MarkdownRenderer } from "@everruns/workspace-ui/markdown";

type Manifest = { name: string; description: string; resources: Resource[] };
type RuntimeRoom = { slug: string; name: string; visibility: string };
async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const epoch = offlineGeneration();
  const response = await fetch(`/api/application/${path}`, { cache: "no-store", ...init });
  if ([401, 403, 404].includes(response.status)) rejectOffline(epoch);
  if (response.status === 401 || response.status === 403) throw new Error("Sign in to continue");
  if (!response.ok)
    throw new Error(
      response.status === 409
        ? "This file already exists. Reload before editing."
        : "The request could not be completed",
    );
  return response.status === 204 ? (undefined as T) : response.json();
}
const group = { chat: "Chats", room: "Rooms", memory: "Memory" };
const href = (r: Resource) =>
  `/${r.kind === "chat" ? "chats" : r.kind === "room" ? "rooms" : "memory"}/${r.slug}`;
export function Application({ config }: { config: { name: string; description: string } }) {
  const { t } = usePresentation();
  const pathname = usePathname();
  const [manifest, setManifest] = useState<Manifest>();
  const [error, setError] = useState("");
  useEffect(() => {
    const epoch = offlineGeneration();
    let stopped = false;
    request<Manifest>("manifest")
      .then((value) => {
        if (stopped) return;
        setManifest(value);
        void fetch("/api/chat/recovery", { cache: "no-store" })
          .then(async (response) => {
            if (stopped) return;
            if ([401, 403].includes(response.status)) {
              rejectOffline(epoch);
              return;
            }
            if (!response.ok) return;
            const body = await response.json();
            if (typeof body.scope === "string") activateOffline(body.scope, epoch);
          })
          .catch(() => {
            /* The chat reports unavailable local storage. */
          });
      })
      .catch((e) => setError(e.message));
    return () => {
      stopped = true;
    };
  }, []);
  const roomSlug = /^\/rooms\/([a-z][a-z0-9-]{1,46}[a-z0-9])$/.exec(pathname)?.[1];
  const selected =
    manifest?.resources.find((r) => href(r) === pathname) ??
    (manifest && roomSlug
      ? { slug: roomSlug, name: roomSlug, kind: "room" as const, writable: false }
      : undefined);
  return (
    <ApplicationNavigation
      name={config.name}
      resources={manifest?.resources ?? []}
      pathname={pathname}
      signedIn={!!manifest}
    >
      {error ? (
        <section className="application-welcome">
          <span className="application-eyebrow">
            {t("Welcome to {name}", { name: config.name })}
          </span>
          <h1>{t("A place to work together.")}</h1>
          <p>{config.description}</p>
          <p role="alert">{t(error)}</p>
          <a className="primary" href={`/auth/start?returnTo=${encodeURIComponent(pathname)}`}>
            {t("Continue to sign in →")}
          </a>
        </section>
      ) : !manifest ? (
        <p className="application-loading" role="status">
          {t("Opening application…")}
        </p>
      ) : pathname === "/rooms" ? (
        <ApplicationRooms />
      ) : selected?.kind === "chat" ? (
        <ApplicationChat key={selected.slug} resource={selected} />
      ) : selected?.kind === "room" ? (
        <ApplicationRoom key={selected.slug} resource={selected} />
      ) : selected?.kind === "memory" ? (
        <ApplicationMemory key={selected.slug} resource={selected} />
      ) : pathname !== "/" ? (
        <section className="application-welcome">
          <h1>{t("This resource is unavailable")}</h1>
          <a href="/">{t("Back to overview")}</a>
        </section>
      ) : (
        <section className="application-welcome">
          <span className="application-eyebrow">{t("Your workspace")}</span>
          <h1>{manifest.name}</h1>
          <p>
            {manifest.description || t("Choose a chat, join a room, or explore shared memory.")}
          </p>
          <p>
            <a href="/rooms">{t("Browse collaboration rooms →")}</a>
          </p>
          {Object.entries(group).map(([kind, label]) => {
            const resources = manifest.resources.filter((r) => r.kind === kind);
            return resources.length > 0 ? (
              <section key={kind} className="application-section">
                <h2>{t(label)}</h2>
                <div className="application-grid">
                  {resources.map((r) => (
                    <a className="application-card" key={r.slug} href={href(r)}>
                      <span className="application-card-icon" aria-hidden>
                        {kind === "chat" ? "↗" : kind === "room" ? "#" : "≡"}
                      </span>
                      <strong>{r.name}</strong>
                      <span>
                        {kind === "chat"
                          ? t("Start a chat")
                          : kind === "room"
                            ? t("Work with people and agents")
                            : r.writable
                              ? t("Read and edit shared files")
                              : t("Explore shared knowledge")}
                      </span>
                    </a>
                  ))}
                </div>
              </section>
            ) : null;
          })}
        </section>
      )}
    </ApplicationNavigation>
  );
}

function ApplicationRooms() {
  const { t } = usePresentation();
  const [rooms, setRooms] = useState<RuntimeRoom[]>([]);
  const [next, setNext] = useState<string | null>(null);
  const [profile, setProfile] = useState<{ can_create: boolean; templates: { name: string }[] }>();
  const [name, setName] = useState(""),
    [slug, setSlug] = useState("");
  const [error, setError] = useState(""),
    [busy, setBusy] = useState(false);
  const retry = useRef<{ body: string; key: string } | undefined>(undefined);
  async function load(after?: string) {
    const page = await request<{ data: RuntimeRoom[]; next: string | null }>(
      `rooms${after ? `?after=${encodeURIComponent(after)}` : ""}`,
    );
    setRooms((previous) => (after ? [...previous, ...page.data] : page.data));
    setNext(page.next);
  }
  useEffect(() => {
    let active = true;
    void load().catch((e) => active && setError(e.message));
    void request<{ can_create: boolean; templates: { name: string }[] }>("collaboration", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ operation: "whoami" }),
    })
      .then((p) => active && setProfile(p))
      .catch((e) => active && setError(e.message));
    return () => {
      active = false;
    };
  }, []);
  async function create(event: React.FormEvent) {
    event.preventDefault();
    if (busy) return;
    setBusy(true);
    setError("");
    const body = JSON.stringify({
      name,
      slug,
      template: profile?.templates[0]?.name ?? "conversation",
    });
    if (retry.current?.body !== body) retry.current = { body, key: crypto.randomUUID() };
    try {
      const room = await request<RuntimeRoom>("rooms", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ ...JSON.parse(body), idempotency_key: retry.current.key }),
      });
      location.assign(`/rooms/${room.slug}`);
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="application-welcome">
      <span className="application-eyebrow">{t("Work together")}</span>
      <h1>{t("Rooms")}</h1>
      <p>{t("Conversations and shared work you have access to.")}</p>
      {error && <p role="alert">{t(error)}</p>}
      {profile?.can_create && (
        <form onSubmit={create} className="application-section application-room-create">
          <h2>{t("New room")}</h2>
          <label>
            {t("Name")}{" "}
            <input
              required
              maxLength={120}
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
          </label>
          <label>
            {t("Room address")}{" "}
            <input
              required
              pattern="[a-z][a-z0-9-]{1,46}[a-z0-9]"
              value={slug}
              onChange={(e) => setSlug(e.target.value)}
            />
          </label>
          <p>{t("New rooms are restricted to invited participants.")}</p>
          <button disabled={busy || !profile.templates.length}>{t("Create room")}</button>
        </form>
      )}
      <div className="application-grid">
        {rooms.map((room) => (
          <a className="application-card" key={room.slug} href={`/rooms/${room.slug}`}>
            <strong>{room.name}</strong>
            <span>
              {t(
                room.visibility === "restricted" ? "Invited participants" : "Application audience",
              )}
            </span>
          </a>
        ))}
      </div>
      {next && (
        <button onClick={() => void load(next).catch((e) => setError(e.message))}>
          {t("Load more rooms")}
        </button>
      )}
      {!rooms.length && !error && <p>{t("No rooms are available yet.")}</p>}
    </section>
  );
}
function ApplicationChat({ resource }: { resource: Resource }) {
  const { t } = usePresentation();
  const [config, setConfig] = useState<Parameters<typeof Chat>[0]["config"]>();
  const [error, setError] = useState("");
  useEffect(() => {
    fetch(`/api/chats/${resource.slug}/chat/config`, { cache: "no-store" })
      .then(async (response) => {
        if (!response.ok) throw new Error("This chat is unavailable");
        return response.json();
      })
      .then(setConfig)
      .catch((e) => setError(e.message));
  }, [resource.slug]);
  return error ? (
    <p role="alert">{t(error)}</p>
  ) : config ? (
    <Chat embedded key={resource.slug} config={{ ...config, name: resource.name }} />
  ) : (
    <p role="status">{t("Opening chat…")}</p>
  );
}
function participantKind(kind?: string) {
  return kind === "outside_agent"
    ? "External agent"
    : kind === "agent"
      ? "Agent"
      : ["guest", "user"].includes(kind ?? "")
        ? "Person"
        : "";
}
type RoomMessage = {
  id: string;
  text: string;
  author?: { display_name: string; handle: string; kind?: string };
  created_at: string;
  reply_count: number;
  deleted: boolean;
};
function ApplicationRoom({ resource }: { resource: Resource }) {
  const { t, locale } = usePresentation();
  const [info, setInfo] = useState<{
    name?: string;
    topic?: string;
    members: { id: string; handle: string; display_name: string; kind?: string }[];
  }>();
  const [messages, setMessages] = useState<RoomMessage[]>([]),
    [more, setMore] = useState(false),
    [thread, setThread] = useState<RoomMessage>(),
    [text, setText] = useState(""),
    [busy, setBusy] = useState(false),
    [error, setError] = useState("");
  const loadedEarlier = useRef(false);
  const postRetry = useRef<{ body: string; key: string } | undefined>(undefined);
  const base = `rooms/${resource.slug}`;
  const route = thread ? `${base}/replies/${thread.id}` : `${base}/messages`;
  useEffect(() => {
    request<typeof info>(base)
      .then(setInfo)
      .catch((e) => setError(e.message));
  }, [base]);
  useEffect(() => {
    let active = true;
    loadedEarlier.current = false;
    setMessages([]);
    const refresh = () =>
      request<{ data: RoomMessage[]; has_more: boolean }>(route)
        .then((data) => {
          if (active) {
            setMessages((previous) => {
              if (!loadedEarlier.current || !data.data.length) return data.data;
              const first = data.data[0].created_at;
              return [...previous.filter((m) => m.created_at < first), ...data.data];
            });
            if (!loadedEarlier.current) setMore(data.has_more);
          }
        })
        .catch((e) => {
          if (active) setError(e.message);
        });
    void refresh();
    const timer = setInterval(refresh, 4000);
    return () => {
      active = false;
      clearInterval(timer);
    };
  }, [route]);
  async function send() {
    if (!text.trim() || busy) return;
    setBusy(true);
    setError("");
    const body = JSON.stringify({ text, reply_to: thread?.id });
    if (postRetry.current?.body !== body) postRetry.current = { body, key: crypto.randomUUID() };
    try {
      await request(`${base}/messages`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          text,
          reply_to: thread?.id,
          idempotency_key: postRetry.current.key,
        }),
      });
      setText("");
      postRetry.current = undefined;
      const data = await request<{ data: RoomMessage[]; has_more: boolean }>(route);
      setMessages((previous) =>
        loadedEarlier.current && data.data.length
          ? [...previous.filter((m) => m.created_at < data.data[0].created_at), ...data.data]
          : data.data,
      );
      if (!loadedEarlier.current) setMore(data.has_more);
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="application-room">
      <header>
        <span className="application-eyebrow">{t("Room")}</span>
        <h1>{info?.name ?? resource.name}</h1>
        <p>{info?.topic}</p>
        <div className="application-members">
          {info?.members.map((m) => (
            <span key={m.id} title={m.display_name}>
              @{m.handle}
              {participantKind(m.kind) ? ` · ${t(participantKind(m.kind))}` : ""}
            </span>
          ))}
        </div>
      </header>
      {thread && (
        <div className="application-thread">
          <button onClick={() => setThread(undefined)}>{t("← All messages")}</button>
          <p>{thread.text}</p>
        </div>
      )}
      {error && <p role="alert">{t(error)}</p>}
      <div className="application-messages" aria-live="polite">
        {more && (
          <button
            onClick={async () => {
              try {
                const data = await request<{ data: RoomMessage[]; has_more: boolean }>(
                  `${route}?before=${encodeURIComponent(messages[0].created_at)}`,
                );
                loadedEarlier.current = true;
                setMessages((current) => [
                  ...data.data.filter((m) => !current.some((existing) => existing.id === m.id)),
                  ...current,
                ]);
                setMore(data.has_more);
              } catch (e) {
                setError((e as Error).message);
              }
            }}
          >
            {t("Load earlier messages")}
          </button>
        )}
        {messages.length === 0 && (
          <p className="application-empty">
            {t("No messages yet. Post a message, or mention an agent using @handle.")}
          </p>
        )}
        <RoomFeed label={t("Messages")}>
          {messages.map((m) => (
            <SharedRoomMessage
              key={m.id}
              name={m.author?.display_name ?? t("Room")}
              kind={
                participantKind(m.author?.kind) ? (
                  <span className="application-author-kind">
                    {t(participantKind(m.author?.kind))}
                  </span>
                ) : undefined
              }
              dateTime={m.created_at}
              time={new Date(m.created_at).toLocaleString(locale)}
              actions={
                !thread &&
                !m.deleted && (
                  <button onClick={() => setThread(m)}>
                    {m.reply_count
                      ? t("Replies: {count}", {
                          count: new Intl.NumberFormat(locale).format(m.reply_count),
                        })
                      : t("Reply")}
                  </button>
                )
              }
            >
              {m.deleted ? (
                <p>{t("Message deleted")}</p>
              ) : (
                <MarkdownRenderer>{m.text}</MarkdownRenderer>
              )}
            </SharedRoomMessage>
          ))}
        </RoomFeed>
      </div>
      <RoomComposer
        className="application-composer"
        value={text}
        onValueChange={setText}
        onSubmit={send}
        label={thread ? t("Reply to thread") : t("Message the room")}
        submitLabel={busy ? t("Sending…") : t("Send message")}
        busy={busy}
        maxLength={40000}
        placeholder={t("Write a message. Mention @handle to invite an agent.")}
      />
    </section>
  );
}
function ApplicationMemory({ resource }: { resource: Resource }) {
  const { t } = usePresentation();
  const source = useMemo<WorkspaceFileSource>(() => {
    const base = `memory/${resource.slug}`;
    return {
      key: base,
      list: async (path) =>
        (
          await request<{ files: import("@everruns/workspace-ui").WorkspaceFile[] }>(
            `${base}?path=${encodeURIComponent(path)}`,
          )
        ).files,
      read: (path) => request(`${base}?path=${encodeURIComponent(path)}&file=true`),
      writes: resource.writable
        ? {
            save: (path, content, create) =>
              request(base, {
                method: "PUT",
                headers: { "Content-Type": "application/json" },
                body: JSON.stringify({ path, content, create }),
              }),
            remove: (path) =>
              request(`${base}?path=${encodeURIComponent(path)}`, { method: "DELETE" }),
          }
        : undefined,
    };
  }, [resource.slug, resource.writable]);
  return (
    <section className="application-memory">
      <header>
        <span className="application-eyebrow">
          {t("Shared memory ·")} {resource.writable ? t("Read and write") : t("Read only")}
        </span>
        <h1>{resource.name}</h1>
        <p>{t("Files shared with this application’s people and agents.")}</p>
      </header>
      <FileWorkspace
        source={source}
        t={t}
        confirmDelete={(path) => confirm(t("Delete {name}?", { name: path }))}
      />
    </section>
  );
}
