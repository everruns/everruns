import type { ReactNode } from "react";
import { cookies, headers } from "next/headers";
import { requestLocale } from "../presentation/locale";
import { PresentationProvider } from "../presentation/provider";
import {
  MODE_COOKIE,
  THEME_COOKIE,
  parseMode,
  parseTheme,
  themeScript,
} from "../presentation/theme";
import "./style.css";
export const metadata = { title: "Work Chat", description: "Work with your agent" };
export default async function Layout({ children }: { children: ReactNode }) {
  const locale = requestLocale((await headers()).get("accept-language"));
  const preferences = await cookies();
  const theme = parseTheme(preferences.get(THEME_COOKIE)?.value);
  const mode = parseMode(preferences.get(MODE_COOKIE)?.value);
  return (
    <html
      lang={locale}
      data-theme={theme}
      className={mode === "dark" ? "dark" : ""}
      suppressHydrationWarning
    >
      <head>
        <script dangerouslySetInnerHTML={{ __html: themeScript }} />
      </head>
      <body>
        <PresentationProvider initialLocale={locale} initialTheme={theme} initialMode={mode}>
          {children}
        </PresentationProvider>
      </body>
    </html>
  );
}
