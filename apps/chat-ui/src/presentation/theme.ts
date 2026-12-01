export const themes = ["current", "everruns", "chatgpt"] as const;
export const modes = ["system", "light", "dark"] as const;
export type Theme = (typeof themes)[number];
export type Mode = (typeof modes)[number];
export const parseTheme = (value?: string): Theme =>
  themes.includes(value as Theme) ? (value as Theme) : "current";
export const parseMode = (value?: string): Mode =>
  modes.includes(value as Mode) ? (value as Mode) : "system";

// Only validated publisher settings enter this script. Visitor cookies never override them.
export function themeScript(theme: Theme, mode: Mode) {
  return `(()=>{document.documentElement.dataset.theme=${JSON.stringify(parseTheme(theme))};const m=${JSON.stringify(parseMode(mode))};document.documentElement.classList.toggle('dark',m==='dark'||(m==='system'&&matchMedia('(prefers-color-scheme: dark)').matches));})()`;
}
