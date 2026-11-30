"use client";
import { usePresentation } from "../presentation/provider";

import { Appearance } from "./appearance";
import { apiPath } from "./api-path";

import dynamic from "next/dynamic";
import { useEffect, useState } from "react";
import type { AgentViewLayout, PublishedAgentView } from "@everruns/generative-ui";
import "@everruns/generative-ui/styles.css";

export const PublishedView = dynamic(
  () => import("@everruns/generative-ui").then((module) => module.PublishedView),
  { ssr: false },
);

export function useWorkChatView(enabled: boolean, session?: string | null) {
  const { t } = usePresentation();
  const url = session
    ? apiPath("chat/view?session=" + encodeURIComponent(session))
    : apiPath("chat/view");
  const [result, setResult] = useState<{
    url: string;
    status: number;
    view: PublishedAgentView | null;
  }>();
  useEffect(() => {
    if (!enabled) return;
    const controller = new AbortController();
    async function refresh() {
      try {
        const response = await fetch(url, { cache: "no-store", signal: controller.signal });
        const view = response.ok ? await response.json() : null;
        if (!controller.signal.aborted) setResult({ url, status: response.status, view });
      } catch {
        if (!controller.signal.aborted) setResult({ url, status: 503, view: null });
      }
    }
    void refresh();
    const timer = setInterval(() => void refresh(), 10_000);
    return () => {
      controller.abort();
      clearInterval(timer);
    };
  }, [enabled, url]);
  const current = enabled && result?.url === url ? result : undefined;
  return {
    status: current?.status,
    view: current?.view,
    async save(revision: number, layout: AgentViewLayout | null) {
      const response = await fetch(url, {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ revision, layout }),
        cache: "no-store",
      });
      if (!response.ok) {
        const problem = await response.json().catch(() => null);
        throw new Error(
          typeof problem?.detail === "string" ? problem.detail : t("Could not save your layout."),
        );
      }
      const view = (await response.json()) as PublishedAgentView;
      setResult({ url, status: response.status, view });
    },
  };
}

export function PublishedLanding({
  name,
  showAppearance = true,
}: {
  name: string;
  showAppearance?: boolean;
}) {
  const { t, locale } = usePresentation();
  const { view, status, save } = useWorkChatView(true);
  return (
    <main className="published-landing">
      <header>
        <strong>{name}</strong>
        {showAppearance && <Appearance />}
        <a href="/?surface=chat">{t("Chat")}</a>
      </header>
      {view ? (
        <PublishedView
          key={view.revision}
          view={view}
          saveLayout={save}
          translate={t}
          locale={locale}
        />
      ) : (
        <div className="published-empty">
          {status === 401 ? (
            <a href="/auth/start">{t("Sign in to view")}</a>
          ) : status === undefined ? (
            <p role="status">{t("Loading view…")}</p>
          ) : (
            <p>{t("This view is unavailable.")}</p>
          )}
        </div>
      )}
    </main>
  );
}
