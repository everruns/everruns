import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
const root = join(dirname(fileURLToPath(import.meta.url)), "..");
test("workspace components cannot acquire platform or publication authority", () => {
  for (const name of readdirSync(join(root, "src"), { recursive: true })) {
    if (!/\.tsx?$/.test(name)) continue;
    const code = readFileSync(join(root, "src", name), "utf8");
    for (const match of code.matchAll(/(?:from\s*|import\s*\(|import\s*)["']([^"']+)["']/g)) {
      const specifier = match[1];
      assert.ok(
        specifier.startsWith("./") ||
          ["react", "react-dom", "pele", "lucide-react"].includes(specifier) ||
          specifier.startsWith("@pierre/"),
        `${name}: non-presentation dependency ${specifier}`,
      );
    }
    assert.doesNotMatch(code, /(?:from\s*|import\s*\()["'](?:@\/|next|.*\/src\/|.*\/api\/)/, name);
    assert.doesNotMatch(
      code,
      /\b(?:fetch|XMLHttpRequest|WebSocket|EventSource)\s*\(|document\.cookie|process\.env|\/v1\/platform/,
      name,
    );
  }
});
test("both hosts consume the shared Chat, Room and Memory components", () => {
  const ui = join(root, "..", "src", "components");
  const chat = join(root, "..", "..", "chat-ui", "src", "components");
  for (const [file, symbols] of [
    [join(ui, "chat/chat-message-list.tsx"), ["MessageBody", "ChatMessage"]],
    [join(ui, "chat/chat-composer.tsx"), ["WorkspaceChatComposer"]],
    [join(ui, "rooms/room-message-feed.tsx"), ["RoomFeed", "SharedRoomMessage"]],
    [join(ui, "rooms/room-composer.tsx"), ["SharedRoomComposer"]],
    [join(ui, "memory/memory-files.tsx"), ["FileWorkspace"]],
    [join(chat, "chat.tsx"), ["ChatMessage", "ChatComposer", "AttachmentList", "CopyButton"]],
    [join(ui, "chat/turn-work-log.tsx"), ["SharedTurnWorkLog", "SharedWorkLogEntries"]],
    [join(chat, "work-log.tsx"), ["TurnWorkLog", "WorkLogEntries"]],
    [
      join(chat, "application.tsx"),
      ["RoomFeed", "SharedRoomMessage", "FileWorkspace", "RoomComposer"],
    ],
  ]) {
    const code = readFileSync(file, "utf8");
    assert.match(code, /from "@everruns\/workspace-ui"/, file);
    for (const symbol of symbols) assert.match(code, new RegExp(`<${symbol}\\b`), file);
  }
});
