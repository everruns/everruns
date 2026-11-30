export const themes = ["current", "everruns", "chatgpt"] as const;
export const modes = ["system", "light", "dark"] as const;
export type Theme = (typeof themes)[number];
export type Mode = (typeof modes)[number];
export const THEME_COOKIE = "work_chat_theme";
export const MODE_COOKIE = "work_chat_mode";
export const parseTheme = (value?: string): Theme =>
  themes.includes(value as Theme) ? (value as Theme) : "current";
export const parseMode = (value?: string): Mode =>
  modes.includes(value as Mode) ? (value as Mode) : "system";

// Runs before paint on every publication route; cookies are host-only preferences.
export const themeScript = `(()=>{const read=n=>document.cookie.split('; ').find(c=>c.startsWith(n+'='))?.split('=')[1];const t=read('${THEME_COOKIE}');const m=read('${MODE_COOKIE}');document.documentElement.dataset.theme=${JSON.stringify(themes)}.includes(t)?t:'current';document.documentElement.classList.toggle('dark',m==='dark'||(m!=='light'&&matchMedia('(prefers-color-scheme: dark)').matches));})()`;
