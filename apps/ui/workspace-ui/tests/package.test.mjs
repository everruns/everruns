import { test } from "node:test";
import assert from "node:assert/strict";
import { readFile, readdir, access } from "node:fs/promises";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { ChatComposer, ChatMessage, TurnWorkLog } from "../.package/dist/chat.js";

const root = new URL("../.package/", import.meta.url);
test("distribution exports JavaScript and declarations without host aliases or TypeScript runtime imports", async () => {
  const manifest = JSON.parse(await readFile(new URL("package.json", root)));
  assert.equal(manifest.private, true);
  assert.equal(manifest.license, "MIT");
  assert.deepEqual(manifest.files, ["dist", "README.md", "LICENSE"]);
  for (const target of Object.values(manifest.exports)) {
    for (const file of typeof target === "string" ? [target] : Object.values(target))
      await access(new URL(file, root));
  }
  for (const file of await readdir(new URL("dist/", root))) {
    if (!/\.(js|ts)$/.test(file)) continue;
    const source = await readFile(new URL(`dist/${file}`, root), "utf8");
    assert.doesNotMatch(source, /["'](?:@\/|next\/|[^"']+\.tsx?)["']/);
  }
  assert.match(
    await readFile(new URL("dist/chat-composer.js", root), "utf8"),
    /["']use client["']/,
  );
});

test("compiled chat renders in plain React without Next, an app provider or Tailwind", () => {
  const composer = renderToStaticMarkup(
    createElement(ChatComposer, {
      value: "Draft",
      onValueChange() {},
      onSubmit() {},
      canSubmit: true,
      labels: {
        message: "Message",
        send: "Send",
        stop: "Stop",
        attach: "Attach",
        uploading: "Uploading",
        commands: "Commands",
        noCommands: "No commands",
        participants: "Participants",
        noParticipants: "No participants",
        noMatchingParticipants: "No matches",
        removeMention: (name) => `Remove ${name}`,
        startVoice: "Start voice",
        endVoice: "End voice",
      },
    }),
  );
  assert.match(composer, /aria-label="Message"/);
  assert.match(composer, /er-chat-composer/);
  const message = renderToStaticMarkup(
    createElement(
      ChatMessage,
      { role: "assistant", latest: true, actions: createElement("button", null, "Copy") },
      "An answer",
    ),
  );
  assert.match(message, /An answer/);
  assert.match(message, /er-message-actions er-latest/);
  let builtBody = false;
  renderToStaticMarkup(
    createElement(TurnWorkLog, { label: "Worked", labels: {} }, () => {
      builtBody = true;
      return "private steps";
    }),
  );
  assert.equal(builtBody, false);
});

test("active work log has deterministic first markup across server and hydration clocks", (t) => {
  const clock = t.mock.method(Date, "now", () => 10_000);
  const render = () =>
    renderToStaticMarkup(
      createElement(TurnWorkLog, {
        isActive: true,
        startedAtMs: 0,
        labels: { working: "Working", workingFor: (duration) => `Working for ${duration}` },
        children: "Tool rows",
      }),
    );
  const server = render();
  clock.mock.mockImplementation(() => 15_000);
  assert.equal(render(), server);
});
