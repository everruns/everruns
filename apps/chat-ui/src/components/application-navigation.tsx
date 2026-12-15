"use client";
import { LayoutDashboard, MessageSquare, Users, Database, Menu } from "lucide-react";
import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { usePresentation } from "../presentation/provider";
import { InstallApplication } from "./install-application";
import { clearOffline } from "../client/offline";
import { useOnline } from "../client/connection";

export type Resource = {
  slug: string;
  name: string;
  kind: "chat" | "room" | "memory";
  writable: boolean;
};
export const resourceHref = (r: Resource) =>
  `/${r.kind === "chat" ? "chats" : r.kind === "room" ? "rooms" : "memory"}/${r.slug}`;
const NavigationContext = createContext<{
  target: HTMLDivElement | null;
  footerTarget: HTMLDivElement | null;
  open: () => void;
  close: () => void;
} | null>(null);
export const useApplicationNavigation = () => useContext(NavigationContext);
const icons = {
  overview: <LayoutDashboard size={18} />,
  chat: <MessageSquare size={18} />,
  room: <Users size={18} />,
  memory: <Database size={18} />,
};

export function ApplicationNavigation({
  name,
  resources,
  pathname,
  signedIn,
  children,
}: {
  name: string;
  resources: Resource[];
  pathname: string;
  signedIn: boolean;
  children: ReactNode;
}) {
  const { t } = usePresentation();
  const online = useOnline();
  const [target, setTarget] = useState<HTMLDivElement | null>(null);
  const [footerTarget, setFooterTarget] = useState<HTMLDivElement | null>(null);
  const [opened, setOpened] = useState(false);
  const sidebar = useRef<HTMLElement>(null);
  const toggle = useRef<HTMLButtonElement>(null);
  const chats = resources.filter((r) => r.kind === "chat");
  const single = chats.length === 1;
  const selectedChat = chats.find((r) => resourceHref(r) === pathname);
  const close = () => {
    setOpened(false);
    toggle.current?.focus();
  };
  useEffect(() => {
    const desktop = matchMedia("(min-width: 761px)");
    const resize = () => {
      if (desktop.matches) setOpened(false);
    };
    desktop.addEventListener("change", resize);
    return () => desktop.removeEventListener("change", resize);
  }, []);
  useEffect(() => {
    if (!opened) return;
    sidebar.current?.querySelector<HTMLElement>("a, button")?.focus();
    const escape = (event: KeyboardEvent) => {
      if (event.key === "Escape") close();
      if (event.key === "Tab") {
        const items = Array.from(
          sidebar.current?.querySelectorAll<HTMLElement>(
            "a[href], button:not(:disabled), input:not(:disabled), select:not(:disabled)",
          ) ?? [],
        ).filter((item) => item.getClientRects().length);
        const first = items[0],
          last = items.at(-1);
        if (event.shiftKey && document.activeElement === first) {
          event.preventDefault();
          last?.focus();
        } else if (!event.shiftKey && document.activeElement === last) {
          event.preventDefault();
          first?.focus();
        }
      }
    };
    window.addEventListener("keydown", escape);
    return () => window.removeEventListener("keydown", escape);
  }, [opened]);
  return (
    <NavigationContext.Provider
      value={{ target, footerTarget, open: () => setOpened(true), close }}
    >
      <div className="application-shell">
        <div className="application-mobile-bar">
          <button
            ref={toggle}
            aria-label={t("Application menu")}
            aria-expanded={opened}
            aria-controls="application-sidebar"
            onClick={() => setOpened(!opened)}
          >
            <Menu size={20} />
          </button>
          <strong>{name}</strong>
        </div>
        {opened && (
          <button
            className="navigation-backdrop"
            aria-label={t("Close navigation")}
            onClick={close}
          />
        )}
        <aside
          ref={sidebar}
          id="application-sidebar"
          className={`application-sidebar${opened ? " open" : ""}`}
          role={opened ? "dialog" : undefined}
          aria-modal={opened ? true : undefined}
          aria-label={opened ? t("Application navigation") : undefined}
        >
          <a className="application-wordmark" href="/">
            <span className="application-mark">{name.slice(0, 1)}</span>
            <span>{name}</span>
          </a>
          <button className="application-close-navigation" onClick={close}>
            {t("Close navigation")}
          </button>
          <nav aria-label={t("Application navigation")}>
            <a
              className="resource-link"
              href="/"
              aria-current={pathname === "/" ? "page" : undefined}
            >
              <span aria-hidden>{icons.overview}</span>
              {t("Overview")}
            </a>
            {(["chat", "room", "memory"] as const).map((kind) => {
              const entries = resources.filter((r) => r.kind === kind);
              if (!entries.length && kind !== "room") return null;
              if (!signedIn) return null;
              return (
                <section className="application-nav-group" key={kind}>
                  <h2>{t(kind === "chat" ? "Chats" : kind === "room" ? "Rooms" : "Memory")}</h2>
                  {kind === "room" && (
                    <a
                      className="resource-link"
                      href="/rooms"
                      aria-current={pathname === "/rooms" ? "page" : undefined}
                    >
                      {t("All rooms")}
                    </a>
                  )}
                  {entries.map((r) => (
                    <div key={r.slug}>
                      {!(kind === "chat" && single && selectedChat) && (
                        <a
                          className="resource-link"
                          href={resourceHref(r)}
                          aria-current={resourceHref(r) === pathname ? "page" : undefined}
                        >
                          <span aria-hidden>{icons[kind]}</span>
                          <span>{r.name}</span>
                        </a>
                      )}
                      {kind === "chat" && selectedChat?.slug === r.slug && (
                        <div
                          className={`application-chat-history${single ? " single" : ""}`}
                          ref={setTarget}
                        />
                      )}
                    </div>
                  ))}
                </section>
              );
            })}
          </nav>
          <div className="application-sidebar-footer">
            <InstallApplication />
            {signedIn && (
              <>
                <div className="application-chat-actions" ref={setFooterTarget} />
                <button onClick={() => clearOffline()}>{t("Clear offline data")}</button>
                <button
                  className="application-signout"
                  disabled={!online}
                  onClick={async () => {
                    clearOffline();
                    await fetch("/auth/logout", { method: "POST" });
                    location.reload();
                  }}
                >
                  {t("Sign out")}
                </button>
              </>
            )}
          </div>
        </aside>
        <div className="application-content" inert={opened}>
          {children}
        </div>
      </div>
    </NavigationContext.Provider>
  );
}
