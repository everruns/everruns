import { test, beforeEach } from "node:test";
import assert from "node:assert/strict";
import {
  activateOffline,
  clearOffline,
  offlineGeneration,
  readOffline,
  saveOfflineChat,
  offlineDraft,
  saveOfflineDraft,
  forgetOfflineChat,
  admitOfflineChat,
  rejectOffline,
} from "../client/offline";
import { readRecovery, recoveryKey, saveRecovery } from "../client/recovery";

function memoryStorage() {
  const storage: Record<string, unknown> = {};
  Object.defineProperties(storage, {
    getItem: { value: (key: string) => storage[key] ?? null },
    setItem: {
      value: (key: string, value: string) => {
        storage[key] = value;
      },
    },
    removeItem: {
      value: (key: string) => {
        delete storage[key];
      },
    },
  });
  return storage as unknown as Storage;
}
beforeEach(() => {
  Object.defineProperty(globalThis, "localStorage", { value: memoryStorage(), configurable: true });
  Object.defineProperty(globalThis, "sessionStorage", {
    value: memoryStorage(),
    configurable: true,
  });
  clearOffline();
});
const chat = {
  id: "session_one",
  path: "/chats/planner",
  title: "Research plan",
  name: "Planner",
  messages: [
    { id: "message_1", role: "user", text: "A saved question" },
    { id: "message_2", role: "assistant", text: "A saved answer" },
  ],
};
test("offline history and drafts survive tab storage loss without retaining runtime event fields", () => {
  activateOffline("alice", offlineGeneration());
  saveOfflineChat("alice", {
    ...chat,
    messages: [
      ...chat.messages,
      {
        id: "system",
        role: "user",
        text: "Private operational notice",
        origin: { kind: "system", count: 1 },
      },
    ],
  });
  const saved = readOffline()!.chats[0];
  assert.equal(saved.messages.length, 2);
  saveOfflineDraft("alice", saved, "A later draft");
  Object.defineProperty(globalThis, "sessionStorage", {
    value: memoryStorage(),
    configurable: true,
  });
  assert.equal(offlineDraft("alice", saved), "A later draft");
  assert.equal(readRecovery(recoveryKey("alice", chat.id)).draft, "");
  assert.equal(offlineDraft("bob", saved), "");
});
test("a login change removes previous history and pending sends and rejects late old-login writes", () => {
  const epoch = offlineGeneration();
  activateOffline("alice", epoch);
  saveOfflineChat("alice", chat);
  saveRecovery(
    recoveryKey("alice", chat.id),
    {
      draft: "pending",
      pending: {
        key: "original-send",
        body: { message: "pending" },
        createdAt: Date.now(),
      },
    },
    true,
  );
  activateOffline("bob", epoch);
  assert.equal(readOffline()!.scope, "bob");
  assert.deepEqual(readOffline()!.chats, []);
  assert.deepEqual(readRecovery(recoveryKey("alice", chat.id), true), { draft: "" });
  assert.equal(activateOffline("alice", epoch), false);
  saveOfflineChat("alice", chat);
  assert.deepEqual(readOffline()!.chats, []);
  clearOffline();
  assert.equal(activateOffline("bob", epoch), false);
  assert.equal(readOffline(), null);
});
test("offline history is bounded and expires rather than retaining private data forever", () => {
  activateOffline("alice", offlineGeneration());
  for (let i = 0; i < 30; i++) saveOfflineChat("alice", { ...chat, id: `session_${i}` });
  assert.equal(readOffline()!.chats.length, 25);
  assert.equal(readOffline()!.chats[0].id, "session_29");
  const key = Object.keys(localStorage).find((key) => key.endsWith(":index"))!;
  const data = JSON.parse(localStorage.getItem(key)!);
  data.savedAt -= 8 * 24 * 60 * 60 * 1000;
  localStorage.setItem(key, JSON.stringify(data));
  assert.equal(readOffline(), null);
  assert.equal(localStorage.getItem(key), null);
});
test("quota failure preserves the last saved history and never pretends a large snapshot was saved", () => {
  activateOffline("alice", offlineGeneration());
  saveOfflineChat("alice", chat);
  assert.throws(
    () =>
      saveOfflineChat("alice", {
        ...chat,
        messages: [{ id: "huge", role: "user", text: "x".repeat(4 * 1024 * 1024) }],
      }),
    /too large/,
  );
  assert.equal(readOffline()!.chats[0].messages[0].text, "A saved question");
});

test("late access denials from a previous login cannot clear or remove the current login's work", () => {
  const previousEpoch = offlineGeneration();
  activateOffline("alice", previousEpoch);
  activateOffline("bob", previousEpoch);
  saveOfflineChat("bob", chat);
  saveOfflineDraft("bob", readOffline()!.chats[0], "Bob's draft");
  rejectOffline(previousEpoch);
  forgetOfflineChat(chat.id, previousEpoch);
  assert.equal(readOffline()!.scope, "bob");
  assert.equal(offlineDraft("bob", readOffline()!.chats[0]), "Bob's draft");
  rejectOffline(offlineGeneration());
  assert.equal(readOffline(), null);
});

test("deleted conversations cannot be recreated by a late snapshot or a same-login refresh", () => {
  activateOffline("alice", offlineGeneration());
  saveOfflineChat("alice", chat);
  forgetOfflineChat(chat.id);
  saveOfflineChat("alice", chat);
  activateOffline("alice", offlineGeneration());
  saveOfflineChat("alice", chat);
  assert.deepEqual(readOffline()!.chats, []);
  const removedAt = readOffline()!.removed![chat.id];
  admitOfflineChat(chat.id, removedAt - 1, offlineGeneration());
  saveOfflineChat("alice", chat);
  assert.deepEqual(
    readOffline()!.chats,
    [],
    "an older successful response cannot undo a newer rejection",
  );
  admitOfflineChat(chat.id, removedAt + 1, offlineGeneration());
  saveOfflineChat("alice", chat);
  assert.equal(
    readOffline()!.chats[0].id,
    chat.id,
    "a fresh successful admission can restore offline reading",
  );
});
