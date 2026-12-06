import type { ReactNode } from "react";
import { headers } from "next/headers";
import { requestLocale } from "../presentation/locale";
import { PresentationProvider } from "../presentation/provider";
import { parseMode, parseTheme, themeScript } from "../presentation/theme";
import { bootstrap, channelForHost } from "../server/config";
import "./style.css";
import "./publication-layout.css";
export const metadata = { title: "Work Chat", description: "Work with your agent" };
export default async function Layout({ children }: { children: ReactNode }) {
  const requestHeaders = await headers();
  const locale = requestLocale(requestHeaders.get("accept-language"));
  let appearance;
  try {
    const host = new URL(`https://${requestHeaders.get("host")}`).hostname;
    appearance = (await bootstrap(await channelForHost(host))).appearance;
  } catch {
    // Unavailable publications still render the normal not-found/error shell.
  }
  const theme = parseTheme(appearance?.theme);
  const mode = parseMode(appearance?.color_mode);
  return (
    <html
      lang={locale}
      data-theme={theme}
      className={mode === "dark" ? "dark" : ""}
      suppressHydrationWarning
    >
      <head>
        <script dangerouslySetInnerHTML={{ __html: themeScript(theme, mode) }} />
      </head>
      <body>
        <PresentationProvider initialLocale={locale} initialTheme={theme} initialMode={mode}>
          {children}
        </PresentationProvider>
      </body>
    </html>
  );
}
