"use client";
import { useEffect, useRef, useState } from "react";
import { MarkdownRenderer } from "@everruns/workspace-ui/markdown";
import { ChatMessage } from "@everruns/workspace-ui";
import {
  readOffline,
  clearOffline,
  offlineDraft,
  saveOfflineDraft,
  OFFLINE_CHANGED,
  OFFLINE_INDEX,
  type OfflineIndex,
  type SavedChat,
} from "../client/offline";
import { useOnline } from "../client/connection";
import { useDrawer } from "../client/drawer";
import { usePresentation } from "../presentation/provider";

export function OfflineReader() {
  const { t } = usePresentation();
  const online = useOnline();
  const [index, setIndex] = useState<OfflineIndex | null>(null);
  const [selected, setSelected] = useState<SavedChat>();
  const [draft, setDraft] = useState("");
  const [error, setError] = useState(false);
  const [menu, setMenu] = useState(false);
  const drawer = useDrawer(menu, () => setMenu(false));
  const currentRef = useRef({ index, selected });
  currentRef.current = { index, selected };
  const choose = (chat: SavedChat, current: OfflineIndex) => {
    setSelected(chat);
    setDraft("");
    setError(false);
    setMenu(false);
    const url = new URL(location.href);
    url.pathname = chat.path;
    url.search = "";
    url.searchParams.set("session", chat.id);
    window.history.replaceState(null, "", url);
    try {
      setDraft(offlineDraft(current.scope, chat));
    } catch {
      setError(true);
    }
  };
  useEffect(() => {
    const load = () => {
      try {
        const current = readOffline();
        setIndex(current);
        const id = new URLSearchParams(location.search).get("session");
        const chat = id
          ? current?.chats.find((chat) => chat.id === id && chat.path === location.pathname)
          : current?.chats[0];
        if (current && chat) choose(chat, current);
        else {
          setSelected(undefined);
          setDraft("");
        }
      } catch {
        setError(true);
      }
    };
    load();
    const changed = (event: StorageEvent) => {
      if (event.key !== null && event.key !== OFFLINE_INDEX) return;
      try {
        const next = readOffline();
        if (next?.scope !== currentRef.current.index?.scope) {
          load();
          return;
        }
        setIndex(next);
        const chat = currentRef.current.selected;
        if (
          chat &&
          !next?.chats.some((saved) => saved.id === chat.id && saved.path === chat.path)
        ) {
          setSelected(undefined);
          setDraft("");
        }
      } catch {
        setError(true);
      }
    };
    window.addEventListener("storage", changed);
    window.addEventListener(OFFLINE_CHANGED, load);
    return () => {
      window.removeEventListener("storage", changed);
      window.removeEventListener(OFFLINE_CHANGED, load);
    };
  }, []);
  return (
    <div className="offline-reader app">
      {menu && (
        <button
          className="navigation-backdrop offline-backdrop"
          aria-label={t("Close navigation")}
          onClick={() => setMenu(false)}
        />
      )}
      <aside
        ref={drawer}
        className={`sidebar${menu ? " open" : ""}`}
        role={menu ? "dialog" : undefined}
        aria-label={menu ? t("Saved chats") : undefined}
        aria-modal={menu ? true : undefined}
      >
        <strong>{t("Saved chats")}</strong>
        <button className="application-close-navigation" onClick={() => setMenu(false)}>
          {t("Close navigation")}
        </button>
        <nav aria-label={t("Saved chats")}>
          {index?.chats.map((chat) => (
            <button
              key={chat.path + chat.id}
              className={`row${selected?.id === chat.id ? " selected" : ""}`}
              onClick={() => choose(chat, index)}
            >
              {chat.title}
              <small>{chat.name}</small>
            </button>
          ))}
        </nav>
        <button
          onClick={() => {
            clearOffline();
          }}
        >
          {t("Clear offline data")}
        </button>
      </aside>
      <main inert={menu}>
        <header>
          <button
            className="mobile-menu"
            aria-label={t("Saved chats")}
            aria-expanded={menu}
            onClick={() => setMenu(!menu)}
          >
            ☰
          </button>
          <div>
            <strong>{selected?.title ?? t("Saved chats")}</strong>
            <small>{t("Offline copy")}</small>
          </div>
          {online && (
            <a
              className="primary"
              href={selected ? `${selected.path}?session=${encodeURIComponent(selected.id)}` : "/"}
            >
              {t("Back to live chat")}
            </a>
          )}
        </header>
        <p className="offline-status" role="status">
          {online
            ? t("Back online · Your draft is ready to send")
            : t("Offline · You can read saved chats and write drafts")}
        </p>
        <section className="conversation" aria-label={t("Chat")}>
          {!selected && <p>{t("No saved chats on this device yet.")}</p>}
          {selected?.messages.map((message) => (
            <ChatMessage key={message.id} role={message.role === "user" ? "user" : "assistant"}>
              <MarkdownRenderer enableCodeHighlighting={false}>
                {message.text.replace(/^(\s*(?:`{3,}|~{3,}))\s*mermaid\b/gim, "$1text")}
              </MarkdownRenderer>
            </ChatMessage>
          ))}
        </section>
        {selected && index && (
          <div className="composer-area">
            <label className="sr-only" htmlFor="offline-draft">
              {t("Message")}
            </label>
            <textarea
              id="offline-draft"
              className="offline-draft"
              value={draft}
              placeholder={t("Ask anything, or describe the work…")}
              onChange={(event) => {
                const text = event.target.value;
                setDraft(text);
                try {
                  saveOfflineDraft(index.scope, selected, text);
                  setError(false);
                } catch {
                  setError(true);
                }
              }}
            />
            <small role="status">
              {error
                ? t("Draft could not be saved. Keep this window open.")
                : t("Draft saved on this device")}
            </small>
          </div>
        )}
      </main>
    </div>
  );
}
