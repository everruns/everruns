"use client";
import { createContext, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { detectInterfaceLocale, translate } from "./locale";
import { MODE_COOKIE, THEME_COOKIE, parseMode, parseTheme, type Mode, type Theme } from "./theme";

const Context = createContext({
  locale: "en",
  theme: "current" as Theme,
  mode: "system" as Mode,
  t: (source: string, values?: Record<string, string | number>) => translate("en", source, values),
  setTheme: (_value: Theme) => {},
  setMode: (_value: Mode) => {},
});
export const usePresentation = () => useContext(Context);
export function PresentationProvider({
  children,
  initialLocale,
  initialTheme,
  initialMode,
}: {
  children: ReactNode;
  initialLocale: string;
  initialTheme: Theme;
  initialMode: Mode;
}) {
  const [locale, setLocale] = useState(initialLocale);
  const [theme, setTheme] = useState(initialTheme);
  const [mode, setMode] = useState(initialMode);
  useEffect(() => {
    const update = () => setLocale(detectInterfaceLocale(navigator));
    update();
    window.addEventListener("languagechange", update);
    return () => window.removeEventListener("languagechange", update);
  }, []);
  useEffect(() => {
    document.documentElement.lang = locale;
  }, [locale]);
  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    const media = matchMedia("(prefers-color-scheme: dark)");
    const apply = () =>
      document.documentElement.classList.toggle(
        "dark",
        mode === "dark" || (mode === "system" && media.matches),
      );
    apply();
    media.addEventListener("change", apply);
    return () => media.removeEventListener("change", apply);
  }, [theme, mode]);
  const value = useMemo(
    () => ({
      locale,
      theme,
      mode,
      t: (source: string, values?: Record<string, string | number>) =>
        translate(locale, source, values),
      setTheme: (next: Theme) => {
        const safe = parseTheme(next);
        document.cookie = `${THEME_COOKIE}=${safe}; Path=/; Max-Age=31536000; SameSite=Lax`;
        setTheme(safe);
      },
      setMode: (next: Mode) => {
        const safe = parseMode(next);
        document.cookie = `${MODE_COOKIE}=${safe}; Path=/; Max-Age=31536000; SameSite=Lax`;
        setMode(safe);
      },
    }),
    [locale, theme, mode],
  );
  return <Context.Provider value={value}>{children}</Context.Provider>;
}
