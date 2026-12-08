"use client";
import { useEffect } from "react";

/** Safari's visual viewport follows the keyboard even when 100dvh does not. */
export function MobileViewport() {
  useEffect(() => {
    const viewport = window.visualViewport;
    const mobile = matchMedia("(max-width: 760px)");
    const update = () => {
      if (mobile.matches && (!viewport || viewport.scale === 1)) {
        document.documentElement.style.setProperty(
          "--app-height",
          `${Math.min(viewport?.height ?? innerHeight, innerHeight)}px`,
        );
      } else document.documentElement.style.removeProperty("--app-height");
    };
    update();
    viewport?.addEventListener("resize", update);
    window.addEventListener("resize", update);
    return () => {
      viewport?.removeEventListener("resize", update);
      window.removeEventListener("resize", update);
      document.documentElement.style.removeProperty("--app-height");
    };
  }, []);
  return null;
}
