import { detectInterfaceLocale, getSupportedLocale } from "../../../ui/src/lib/locale-registry";
import { messages } from "./messages";
export { detectInterfaceLocale, getSupportedLocale };

export function requestLocale(header: string | null): string {
  const languages = (header ?? "")
    .split(",")
    .map((part) => {
      const [language, quality] = part.trim().split(";");
      return { language, q: quality ? Number(quality.trim().replace(/^q=/, "")) : 1 };
    })
    .filter(({ q }) => Number.isFinite(q) && q > 0 && q <= 1)
    .sort((a, b) => b.q - a.q)
    .map(({ language }) => language);
  return detectInterfaceLocale({ languages, language: "" });
}

export function translate(
  locale: string,
  source: string,
  values?: Record<string, string | number>,
) {
  const catalog = messages[getSupportedLocale(locale)];
  const text = catalog && Object.hasOwn(catalog, source) ? catalog[source] : source;
  return text.replace(/\{(\w+)\}/g, (match, key: string) => String(values?.[key] ?? match));
}
