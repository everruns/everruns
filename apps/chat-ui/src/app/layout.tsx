import type { ReactNode } from "react";
import { headers } from "next/headers";
import type { Metadata, Viewport } from "next";
import { requestLocale } from "../presentation/locale";
import { PresentationProvider } from "../presentation/provider";
import { parseMode, parseTheme, themeScript } from "../presentation/theme";
import { bootstrap, channelForHost } from "../server/config";
import { applicationColor, applicationPresentation } from "../server/application-pwa";
import { MobileViewport } from "../components/mobile-viewport";
import "./style.css";
import "./publication-layout.css";
export async function generateViewport(): Promise<Viewport> {
  try {
    const host = new URL(`https://${(await headers()).get("host")}`).hostname;
    if (await applicationPresentation(host))
      return {
        themeColor: applicationColor,
        viewportFit: "cover",
        interactiveWidget: "resizes-content",
      };
  } catch {
    // An unavailable publication does not advertise an install identity.
  }
  return { viewportFit: "cover", interactiveWidget: "resizes-content" };
}
export async function generateMetadata(): Promise<Metadata> {
  try {
    const host = new URL(`https://${(await headers()).get("host")}`).hostname;
    const config = await applicationPresentation(host);
    if (config)
      return {
        title: config.name,
        description: config.description,
        applicationName: config.name,
        manifest: "/manifest.webmanifest",
        icons: { icon: "/application-icon/192", apple: "/application-icon/180" },
        appleWebApp: { capable: true, title: config.name, statusBarStyle: "default" },
      };
  } catch {
    // Unavailable publications retain the normal error shell.
  }
  return { title: "Work Chat", description: "Work with your agent" };
}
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
          <MobileViewport />
          {children}
        </PresentationProvider>
      </body>
    </html>
  );
}
