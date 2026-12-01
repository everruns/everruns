// Product-owned source messages are gettext-style IDs. Never pass user content.
import type { SupportedLocale } from "./locale-registry";
import { messages as de } from "./messages/de";
import { messages as britishMessages } from "./messages/en-GB";
import { messages as es } from "./messages/es";
import { messages as fr } from "./messages/fr";
import { messages as uk } from "./messages/uk";
import { messages as zh } from "./messages/zh-CN";

export const uiMessages: Readonly<Record<string, string>> = uk;

/** Product catalogs use null-prototype maps so hostile lookup keys fall back safely. */
function catalogsByLocale(
  catalogs: Record<Exclude<SupportedLocale, "en">, Readonly<Record<string, string>>>,
): Readonly<Record<string, Readonly<Record<string, string>>>> {
  return Object.assign(Object.create(null), catalogs);
}

export const uiMessagesByLocale: Readonly<Record<string, Readonly<Record<string, string>>>> =
  catalogsByLocale({
    uk: uiMessages,
    fr,
    de,
    es,
    "zh-CN": zh,
    "en-GB": Object.assign(Object.create(null), britishMessages),
  });
