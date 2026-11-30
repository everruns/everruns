"use client";
// A presentation-only frame for publication-scoped MCP Apps. No auth, org,
// management transport or consumer credential is installed in this page.
import dynamic from "next/dynamic";
import "@everruns/generative-ui/styles.css";
import { useEffect, useState } from "react";
import type { PublishedAgentView } from "@everruns/generative-ui";
const Surface = dynamic(
  () => import("@everruns/generative-ui").then((module) => module.AgentViewSurface),
  { ssr: false },
);
export default function PublishedMcpView() {
  const [view, setView] = useState<PublishedAgentView>();
  useEffect(() => {
    const nonce = window.location.hash.slice(1);
    if (!/^[a-f0-9]{64}$/.test(nonce) || window.parent === window) return;
    const channel = new MessageChannel();
    function receive(event: MessageEvent) {
      if (event.data?.type !== "everruns:published-view") return;
      const next = event.data.view;
      if (
        !next ||
        typeof next.title !== "string" ||
        typeof next.data !== "object" ||
        !next.data ||
        !next.layout
      )
        return;
      if (
        !(next.layout.format === "html" && typeof next.layout.source === "string") &&
        !(next.layout.format === "a2ui" && Array.isArray(next.layout.operations))
      )
        return;
      setView(next);
    }
    channel.port1.onmessage = receive;
    channel.port1.start();
    window.parent.postMessage({ type: "everruns:published-view-ready", nonce }, "*", [
      channel.port2,
    ]);
    const observer = new ResizeObserver(() =>
      channel.port1.postMessage({
        type: "everruns:published-view-size",
        height: document.body.scrollHeight,
      }),
    );
    observer.observe(document.body);
    return () => {
      channel.port1.close();
      observer.disconnect();
    };
  }, []);
  return (
    <main className="p-3">
      {view && (
        <Surface title={view.title} layout={view.personal_layout ?? view.layout} data={view.data} />
      )}
    </main>
  );
}
