"use client";
import { Download } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { usePresentation } from "../presentation/provider";

type InstallPrompt = Event & {
  prompt: () => Promise<void>;
  userChoice: Promise<{ outcome: "accepted" | "dismissed" }>;
};

export function InstallApplication() {
  const { t } = usePresentation();
  const [installed, setInstalled] = useState(true);
  const [busy, setBusy] = useState(false);
  const [canInstall, setCanInstall] = useState(false);
  const prompt = useRef<InstallPrompt | null>(null);
  useEffect(() => {
    const standalone = matchMedia("(display-mode: standalone)");
    const update = () =>
      setInstalled(
        standalone.matches ||
          (navigator as Navigator & { standalone?: boolean }).standalone === true,
      );
    update();
    const available = (event: Event) => {
      event.preventDefault();
      prompt.current = event as InstallPrompt;
      setCanInstall(true);
    };
    const complete = () => {
      prompt.current = null;
      setInstalled(true);
      setCanInstall(false);
    };
    window.addEventListener("beforeinstallprompt", available);
    window.addEventListener("appinstalled", complete);
    standalone.addEventListener("change", update);
    if ("serviceWorker" in navigator) {
      void navigator.serviceWorker
        .register("/application-sw.js", {
          scope: "/",
          updateViaCache: "none",
        })
        .then(async () => {
          const registration = await navigator.serviceWorker.ready;
          registration.active?.postMessage({ type: "PREPARE_OFFLINE" });
        })
        .catch(() => {
          /* The browser's installation menu remains available. */
        });
    }
    return () => {
      window.removeEventListener("beforeinstallprompt", available);
      window.removeEventListener("appinstalled", complete);
      standalone.removeEventListener("change", update);
    };
  }, []);

  if (installed || !canInstall) return null;
  return (
    <button
      className="application-install"
      disabled={busy}
      onClick={async () => {
        const pending = prompt.current;
        if (!pending) return;
        // A deferred browser prompt can only be used once, including dismissal.
        prompt.current = null;
        setCanInstall(false);
        setBusy(true);
        try {
          await pending.prompt();
          if ((await pending.userChoice).outcome === "accepted") setInstalled(true);
        } catch {
          // Wait for the browser to offer another prompt before showing the action.
        } finally {
          setBusy(false);
        }
      }}
    >
      <Download size={16} aria-hidden />
      {t("Install application")}
    </button>
  );
}
