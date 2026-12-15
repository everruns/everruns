"use client";
import { useEffect, useRef } from "react";

export function useDrawer(open: boolean, close: () => void) {
  const panel = useRef<HTMLElement>(null);
  const latestClose = useRef(close);
  latestClose.current = close;
  useEffect(() => {
    if (!open) return;
    const previous = document.activeElement as HTMLElement | null;
    const focusable = () =>
      Array.from(
        panel.current?.querySelectorAll<HTMLElement>(
          "a[href], button:not(:disabled), input:not(:disabled), select:not(:disabled)",
        ) ?? [],
      ).filter((item) => item.getClientRects().length);
    focusable()[0]?.focus();
    const key = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        latestClose.current();
        return;
      }
      if (event.key !== "Tab") return;
      const items = focusable();
      if (event.shiftKey && document.activeElement === items[0]) {
        event.preventDefault();
        items.at(-1)?.focus();
      } else if (!event.shiftKey && document.activeElement === items.at(-1)) {
        event.preventDefault();
        items[0]?.focus();
      }
    };
    const media = matchMedia("(min-width: 761px)");
    const resize = () => {
      if (media.matches) latestClose.current();
    };
    window.addEventListener("keydown", key);
    media.addEventListener("change", resize);
    return () => {
      window.removeEventListener("keydown", key);
      media.removeEventListener("change", resize);
      previous?.focus();
    };
  }, [open]);
  return panel;
}
