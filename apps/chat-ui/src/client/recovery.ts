// THREAT[TM-WEB-023]: the host supplies a non-credential, login-scoped namespace.
// Restored requests need explicit Retry; never replay approvals, Stop or file edits.
export interface PendingMessage {
  key: string;
  body: unknown;
  createdAt: number;
  fromWidget?: boolean;
}
export interface Recovery {
  draft: string;
  pending?: PendingMessage;
}
const PREFIX = "everruns:work-chat:v1:";
export function recoveryKey(scope: string, session: string) {
  return PREFIX + JSON.stringify([scope, session]);
}
export function readRecovery(key: string, persistent = false): Recovery {
  const storage = persistent ? localStorage : sessionStorage;
  const raw = storage.getItem(key);
  const draft = storage.getItem(key + ":draft");
  if ((raw && new Blob([raw]).size > 6 * 1024 * 1024) || (draft && draft.length > 1_048_576))
    throw new Error("Recovery storage is too large");
  const value = raw ? JSON.parse(raw) : { draft: "" };
  if (
    !value ||
    typeof value.draft !== "string" ||
    (value.pending &&
      (typeof value.pending.key !== "string" ||
        !Number.isFinite(value.pending.createdAt) ||
        !value.pending.body ||
        typeof value.pending.body !== "object"))
  )
    throw new Error("Invalid recovery storage");
  return draft === null ? value : { ...value, draft };
}
/** Draft keystrokes never rewrite the potentially multi-megabyte attachment body. */
export function saveDraft(key: string, draft: string, persistent = false) {
  if (draft.length > 1_048_576) throw new Error("Recovery storage is too large");
  (persistent ? localStorage : sessionStorage).setItem(key + ":draft", draft);
}
export function saveRecovery(key: string, value: Recovery, persistent = false) {
  const storage = persistent ? localStorage : sessionStorage;
  if (!value.draft && !value.pending) {
    storage.removeItem(key);
    storage.removeItem(key + ":draft");
    return;
  }
  const raw = JSON.stringify(value);
  if (new Blob([raw]).size > 6 * 1024 * 1024) throw new Error("Recovery storage is too large");
  storage.setItem(key, raw);
  storage.removeItem(key + ":draft");
}
export function clearRecovery() {
  for (const name of ["sessionStorage", "localStorage"] as const) {
    try {
      const storage = globalThis[name];
      for (const key of Object.keys(storage)) if (key.startsWith(PREFIX)) storage.removeItem(key);
    } catch {
      /* logout still proceeds */
    }
  }
}
export function retryable(pending: PendingMessage) {
  const age = Date.now() - pending.createdAt;
  return age >= 0 && age < 23 * 60 * 60 * 1000;
}
