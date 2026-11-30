"use client";
import { usePresentation } from "../presentation/provider";
import { useEffect, useRef, useState } from "react";
import { usePathname } from "next/navigation";
import { Appearance } from "./appearance";
import { Chat } from "./chat";

type Resource = { slug: string; name: string; kind: "chat" | "room" | "memory"; writable: boolean };
type Manifest = { name: string; description: string; resources: Resource[] };
type RuntimeRoom = { slug: string; name: string; visibility: string };
async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const response = await fetch(`/api/application/${path}`, { cache: "no-store", ...init });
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
    request<Manifest>("manifest")
      .then(setManifest)
      .catch((e) => setError(e.message));
  }, []);
  const roomSlug = /^\/rooms\/([a-z][a-z0-9-]{1,46}[a-z0-9])$/.exec(pathname)?.[1];
  const selected =
    manifest?.resources.find((r) => href(r) === pathname) ??
    (manifest && roomSlug
      ? { slug: roomSlug, name: roomSlug, kind: "room" as const, writable: false }
      : undefined);
  return (
    <div className="application-shell">
      <header className="application-header">
        <a className="application-wordmark" href="/">
          <span className="application-mark">{config.name.slice(0, 1)}</span>
          {config.name}
        </a>
        <Appearance />
        <nav aria-label={t("Application navigation")}>
          <a href="/" aria-current={pathname === "/" ? "page" : undefined}>
            {t("Overview")}
          </a>
          <a href="/rooms" aria-current={pathname === "/rooms" ? "page" : undefined}>
            {t("Rooms")}
          </a>
          {Object.entries(group).map(([kind, label]) => {
            const resources = manifest?.resources.filter((r) => r.kind === kind) ?? [];
            return resources.length > 0 ? (
              <label key={kind} className="application-nav-group">
                <span>{t(label)}</span>
                <select
                  aria-label={t(label)}
                  value={selected?.kind === kind ? href(selected) : ""}
                  onChange={(e) => {
                    if (e.target.value) location.assign(e.target.value);
                  }}
                >
                  <option value="">{t("Choose…")}</option>
                  {resources.map((r) => (
                    <option key={r.slug} value={href(r)}>
                      {r.name}
                    </option>
                  ))}
                </select>
              </label>
            ) : null;
          })}
        </nav>
        {manifest && (
          <button
            onClick={async () => {
              await fetch("/auth/logout", { method: "POST" });
              location.reload();
            }}
          >
            {t("Sign out")}
          </button>
        )}
      </header>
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
        <ApplicationChat resource={selected} />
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
    </div>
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
  async function send(e: React.FormEvent) {
    e.preventDefault();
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
        {messages.map((m) => (
          <article key={m.id} className="application-message">
            <header>
              <strong>{m.author?.display_name ?? t("Room")}</strong>
              {participantKind(m.author?.kind) && (
                <span className="application-author-kind">
                  {t(participantKind(m.author?.kind))}
                </span>
              )}
              <time dateTime={m.created_at}>{new Date(m.created_at).toLocaleString(locale)}</time>
            </header>
            <p>{m.deleted ? t("Message deleted") : m.text}</p>
            {!thread && !m.deleted && (
              <button onClick={() => setThread(m)}>
                {m.reply_count
                  ? t("Replies: {count}", {
                      count: new Intl.NumberFormat(locale).format(m.reply_count),
                    })
                  : t("Reply")}
              </button>
            )}
          </article>
        ))}
      </div>
      <form onSubmit={send} className="application-composer">
        <label htmlFor="room-message">
          {thread ? t("Reply to thread") : t("Message the room")}
        </label>
        <textarea
          id="room-message"
          value={text}
          onChange={(e) => setText(e.target.value)}
          maxLength={40000}
          rows={3}
          placeholder={t("Write a message. Mention @handle to invite an agent.")}
        />
        <button className="primary" disabled={busy || !text.trim()}>
          {busy ? t("Sending…") : t("Send message")}
        </button>
      </form>
    </section>
  );
}
type MemoryFile = { path: string; is_directory: boolean; size_bytes: number };
function ApplicationMemory({ resource }: { resource: Resource }) {
  const { t } = usePresentation();
  const [directory, setDirectory] = useState("/"),
    [files, setFiles] = useState<MemoryFile[]>([]),
    [selected, setSelected] = useState<string>(),
    [content, setContent] = useState(""),
    [newName, setNewName] = useState(""),
    [error, setError] = useState(""),
    [busy, setBusy] = useState(false),
    [saved, setSaved] = useState(false);
  const base = `memory/${resource.slug}`;
  const reload = () =>
    request<{ files: MemoryFile[] }>(`${base}?path=${encodeURIComponent(directory)}`).then((data) =>
      setFiles(data.files),
    );
  useEffect(() => {
    void reload().catch((e) => setError(e.message));
  }, [base, directory]);
  async function open(file: MemoryFile) {
    setError("");
    setSaved(false);
    if (file.is_directory) {
      setDirectory(file.path);
      setSelected(undefined);
      return;
    }
    try {
      const data = await request<{ content: string }>(
        `${base}?path=${encodeURIComponent(file.path)}&file=true`,
      );
      setSelected(file.path);
      setContent(data.content);
    } catch (e) {
      setError((e as Error).message);
    }
  }
  async function write(create: boolean) {
    setBusy(true);
    setError("");
    setSaved(false);
    try {
      const path = create ? `${directory.replace(/\/$/, "")}/${newName}` : selected;
      if (!path) return;
      await request(base, {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ path, content: create ? "" : content, create }),
      });
      setNewName("");
      setSelected(path);
      if (create) setContent("");
      setSaved(true);
      await reload();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="application-memory">
      <header>
        <span className="application-eyebrow">
          {t("Shared memory ·")} {resource.writable ? t("Read and write") : t("Read only")}
        </span>
        <h1>{resource.name}</h1>
        <p>{t("Files shared with this application’s people and agents.")}</p>
      </header>
      {error && <p role="alert">{t(error)}</p>}
      <div className="application-memory-browser">
        <aside>
          <div className="application-path">
            <button
              disabled={directory === "/"}
              onClick={() => {
                setDirectory(directory.slice(0, directory.lastIndexOf("/")) || "/");
                setSelected(undefined);
              }}
            >
              ↑
            </button>
            <code>{directory}</code>
          </div>
          {files.length === 0 && <p>{t("No files in this folder.")}</p>}
          {files.map((f) => (
            <button
              key={f.path}
              className={selected === f.path ? "selected" : ""}
              onClick={() => void open(f)}
            >
              {f.is_directory ? "▸ " : ""}
              {f.path.split("/").pop()}
            </button>
          ))}
          {resource.writable && (
            <form
              onSubmit={(e) => {
                e.preventDefault();
                void write(true);
              }}
            >
              <label htmlFor="new-file">{t("New file")}</label>
              <input
                id="new-file"
                value={newName}
                onChange={(e) => setNewName(e.target.value)}
                placeholder="notes.md"
                maxLength={200}
              />
              <button disabled={busy || !newName.trim()}>{t("Create file")}</button>
            </form>
          )}
        </aside>
        <div className="application-memory-editor">
          {selected ? (
            <>
              <h2>{selected}</h2>
              <textarea
                aria-label={t("File content")}
                readOnly={!resource.writable}
                value={content}
                onChange={(e) => {
                  setContent(e.target.value);
                  setSaved(false);
                }}
                spellCheck={false}
              />
              {resource.writable && (
                <div className="application-actions">
                  <button className="primary" disabled={busy} onClick={() => void write(false)}>
                    {t("Save changes")}
                  </button>
                  <button
                    disabled={busy}
                    onClick={async () => {
                      if (!confirm(t("Delete {name}?", { name: selected }))) return;
                      setBusy(true);
                      try {
                        await request(`${base}?path=${encodeURIComponent(selected)}`, {
                          method: "DELETE",
                        });
                        setSelected(undefined);
                        await reload();
                      } catch (e) {
                        setError((e as Error).message);
                      } finally {
                        setBusy(false);
                      }
                    }}
                  >
                    {t("Delete file")}
                  </button>
                  {saved && <span role="status">{t("Saved")}</span>}
                </div>
              )}
            </>
          ) : (
            <p className="application-empty">
              {resource.writable
                ? t("Select a file to read or edit.")
                : t("Select a file to read.")}
            </p>
          )}
        </div>
      </div>
    </section>
  );
}
