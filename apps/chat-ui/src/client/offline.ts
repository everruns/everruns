// THREAT[TM-WEB-023]: plaintext offline copies are bounded and retired by login;
// delayed responses cannot revive or erase a different login's saved work.
import { clearRecovery, recoveryKey, readRecovery, saveDraft } from "./recovery";
import type { Message } from "../components/transcript";

const PREFIX = "everruns:application-offline:v1:";
export const OFFLINE_INDEX = PREFIX + "index";
const INDEX = OFFLINE_INDEX;
const EPOCH = PREFIX + "epoch";
const RETENTION = 7 * 24 * 60 * 60 * 1000;
const MAX_BYTES = 3 * 1024 * 1024;
export const OFFLINE_CHANGED = "everruns-offline-changed";
export type SavedChat = {
  id: string;
  path: string;
  name: string;
  title: string;
  savedAt: number;
  messages: Pick<Message, "id" | "role" | "text">[];
};
export type OfflineIndex = {
  scope: string;
  savedAt: number;
  chats: SavedChat[];
  removed?: Record<string, number>;
};
let fallbackGeneration = crypto.randomUUID();
export function offlineGeneration(): string {
  try {
    let value = localStorage.getItem(EPOCH);
    if (!value) {
      value = crypto.randomUUID();
      localStorage.setItem(EPOCH, value);
    }
    return value;
  } catch {
    return fallbackGeneration;
  }
}

export function clearOffline() {
  fallbackGeneration = crypto.randomUUID();
  try {
    for (const key of Object.keys(localStorage))
      if (key.startsWith(PREFIX)) localStorage.removeItem(key);
    localStorage.setItem(EPOCH, fallbackGeneration);
  } catch {
    /* Storage restrictions must not prevent logout. */
  } finally {
    clearRecovery();
    if (typeof window !== "undefined") window.dispatchEvent(new Event(OFFLINE_CHANGED));
  }
}

/** A response issued for a retired login must not erase the current login's work. */
export function rejectOffline(epoch: string) {
  if (offlineGeneration() === epoch) clearOffline();
}

export function readOffline(): OfflineIndex | null {
  const raw = localStorage.getItem(INDEX);
  if (!raw) return null;
  if (new Blob([raw]).size > MAX_BYTES) throw new Error("Offline storage is too large");
  const value = JSON.parse(raw) as OfflineIndex;
  if (
    !value ||
    typeof value.scope !== "string" ||
    !Array.isArray(value.chats) ||
    !Number.isFinite(value.savedAt)
  )
    throw new Error("Invalid offline storage");
  if (Date.now() - value.savedAt > RETENTION || value.savedAt > Date.now()) {
    clearOffline();
    return null;
  }
  value.chats = value.chats.filter(
    (chat) =>
      /^session_[a-zA-Z0-9_-]+$/.test(chat.id) &&
      /^\/chats\/[a-z][a-z0-9-]{1,46}[a-z0-9]$/.test(chat.path) &&
      typeof chat.title === "string" &&
      typeof chat.name === "string" &&
      Number.isFinite(chat.savedAt) &&
      Date.now() - chat.savedAt <= RETENTION &&
      Array.isArray(chat.messages) &&
      chat.messages.every(
        (message) =>
          typeof message.id === "string" &&
          typeof message.text === "string" &&
          ["user", "assistant"].includes(message.role),
      ),
  );
  return value;
}

/** A successful authenticated recovery response is the only writer of the namespace. */
export function activateOffline(scope: string, expectedGeneration: string) {
  if (offlineGeneration() !== expectedGeneration) return readOffline()?.scope === scope;
  const previous = readOffline();
  if (previous && previous.scope !== scope) clearOffline();
  localStorage.setItem(
    INDEX,
    JSON.stringify({
      scope,
      chats: previous?.scope === scope ? previous.chats : [],
      removed: previous?.scope === scope ? previous.removed : undefined,
      savedAt: Date.now(),
    }),
  );
  return true;
}

export function saveOfflineChat(
  scope: string,
  chat: Omit<SavedChat, "savedAt" | "messages"> & { messages: Message[] },
) {
  const index = readOffline();
  // A late response from a signed-out or replaced login cannot recreate private data.
  if (!index || index.scope !== scope || index.removed?.[chat.id] !== undefined) return;
  const messages = chat.messages
    .filter((message) => !message.origin)
    .slice(-250)
    .map(({ id, role, text }) => ({ id, role: role === "user" ? "user" : "assistant", text }));
  const chats = [
    { ...chat, messages, savedAt: Date.now() },
    ...index.chats.filter((saved) => saved.id !== chat.id || saved.path !== chat.path),
  ].slice(0, 25);
  let raw = JSON.stringify({ ...index, chats });
  while (new Blob([raw]).size > MAX_BYTES && chats.length > 1) {
    chats.pop();
    raw = JSON.stringify({ ...index, chats });
  }
  if (new Blob([raw]).size > MAX_BYTES) throw new Error("Offline storage is too large");
  localStorage.setItem(INDEX, raw);
}

export function offlineDraft(scope: string, chat: SavedChat) {
  const index = readOffline();
  if (index?.scope !== scope || index.removed?.[chat.id] !== undefined) return "";
  return readRecovery(recoveryKey(scope, chat.id), true).draft;
}
export function saveOfflineDraft(scope: string, chat: SavedChat, text: string) {
  const index = readOffline();
  if (index?.scope !== scope || index.removed?.[chat.id] !== undefined)
    throw new Error("Offline login changed");
  saveDraft(recoveryKey(scope, chat.id), text, true);
}

export function forgetOfflineChat(id: string, epoch = offlineGeneration()) {
  if (offlineGeneration() !== epoch) return;
  const index = readOffline();
  if (!index) return;
  index.chats = index.chats.filter((chat) => chat.id !== id);
  // Keep removals across tabs and ordinary same-login refreshes. Only an online
  // admission begun after this rejection may permit this conversation again.
  index.removed = Object.fromEntries(
    Object.entries({ ...index.removed, [id]: Date.now() }).slice(-100),
  );
  localStorage.setItem(INDEX, JSON.stringify(index));
  const key = recoveryKey(index.scope, id);
  localStorage.removeItem(key);
  localStorage.removeItem(key + ":draft");
}

export function admitOfflineChat(id: string, requestedAt: number, epoch: string) {
  if (offlineGeneration() !== epoch) return;
  const index = readOffline();
  const removedAt = index?.removed?.[id];
  if (!index?.removed || removedAt === undefined || requestedAt <= removedAt) return;
  delete index.removed[id];
  localStorage.setItem(INDEX, JSON.stringify(index));
}
