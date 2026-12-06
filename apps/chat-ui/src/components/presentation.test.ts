import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync, readdirSync } from "node:fs";
import { requestLocale, translate } from "../presentation/locale";
import { messages } from "../presentation/messages";
import { parseMode, parseTheme } from "../presentation/theme";

test("browser preferences select a supported language and preserve its region", () => {
  assert.equal(requestLocale("ja, uk-UA;q=0.8, en;q=0.5"), "uk-UA");
  assert.equal(requestLocale("de;q=0.5, fr-CA;q=0.9"), "fr-CA");
  assert.equal(requestLocale("zh-TW, es-MX;q=0.8"), "es-MX");
  assert.equal(requestLocale("uk;q=0, de;q=broken, en-GB;q=0.8"), "en-GB");
  assert.equal(requestLocale(null), "en");
  assert.equal(requestLocale("ja, ko"), "en");
});

test("localized copy preserves interpolation and falls back safely", () => {
  assert.equal(
    translate("uk-UA", "Welcome to {name}", { name: "Studio" }),
    "Ласкаво просимо до Studio",
  );
  assert.equal(translate("en-GB", "Customizations"), "Customisations");
  assert.equal(translate("de-AT", "Unknown backend detail"), "Unknown backend detail");
  assert.equal(translate("uk", "__proto__"), "__proto__");
  assert.equal(
    translate("uk", "Welcome to {name}", { name: "{count}" }),
    "Ласкаво просимо до {count}",
  );
});

test("every full catalog covers interface copy and keeps the same placeholders", () => {
  const full = ["uk", "fr", "de", "es", "zh-CN"];
  const placeholders = (text: string) => [...text.matchAll(/\{\w+\}/g)].map(([key]) => key).sort();
  for (const locale of full) {
    assert.deepEqual(Object.keys(messages[locale]).sort(), Object.keys(messages.uk).sort());
    for (const [source, translated] of Object.entries(messages[locale])) {
      assert.ok(translated.trim(), `${locale}: ${source}`);
      assert.deepEqual(placeholders(translated), placeholders(source), `${locale}: ${source}`);
    }
  }
  const directory = new URL("./", import.meta.url);
  for (const file of readdirSync(directory).filter((file) => file.endsWith(".tsx"))) {
    const text = readFileSync(new URL(file, directory), "utf8");
    for (const [, source] of text.matchAll(/\bt\("([^"\n]+)"/g)) {
      if (["Everruns", "ChatGPT", "Work Chat"].includes(source)) continue;
      assert.ok(Object.hasOwn(messages.uk, source), `${file}: missing ${source}`);
    }
  }
});

test("unknown appearance preferences keep the existing design and follow the system", () => {
  assert.equal(parseTheme("everruns"), "everruns");
  assert.equal(parseTheme("chatgpt"), "chatgpt");
  assert.equal(parseTheme("<script>"), "current");
  assert.equal(parseMode("dark"), "dark");
  assert.equal(parseMode("invalid"), "system");
});
