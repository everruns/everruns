"use client";
import { usePresentation } from "../presentation/provider";
import { modes, themes, type Mode, type Theme } from "../presentation/theme";
const themeNames = { current: "Current", everruns: "Everruns", chatgpt: "ChatGPT" };
const modeNames = { system: "System", light: "Light", dark: "Dark" };
export function Appearance() {
  const { t, theme, mode, setTheme, setMode } = usePresentation();
  return (
    <details className="appearance">
      <summary>{t("Appearance")}</summary>
      <div className="appearance-options">
        <label>
          {t("Theme")}
          <select
            aria-label={t("Theme")}
            value={theme}
            onChange={(e) => setTheme(e.target.value as Theme)}
          >
            {themes.map((value) => (
              <option key={value} value={value}>
                {t(themeNames[value])}
              </option>
            ))}
          </select>
        </label>
        <label>
          {t("Color mode")}
          <select
            aria-label={t("Color mode")}
            value={mode}
            onChange={(e) => setMode(e.target.value as Mode)}
          >
            {modes.map((value) => (
              <option key={value} value={value}>
                {t(modeNames[value])}
              </option>
            ))}
          </select>
        </label>
      </div>
    </details>
  );
}
