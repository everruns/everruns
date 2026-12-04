// Personal acknowledgments, not detector recovery. Health episodes give a
// warning its occurrence; checked-at timestamps must never revive it on a poll.
import type { HealthIssue } from "@/lib/api/types";

export interface WarningItem {
  key: string;
  title: string;
  severity: "error" | "warning" | "info";
  values?: Record<string, string | number>;
  warningKey?: string;
}

export function healthIssueSeverity(issue: HealthIssue): "error" | "warning" {
  return issue.code.startsWith("org.") ||
    issue.code === "mcp.sign_in_required" ||
    issue.code === "agent.unattended_spend_spike" ||
    (issue.missing_scopes?.length ?? 0) > 0
    ? "warning"
    : "error";
}

export function healthWarningKey(issue: HealthIssue): string {
  const condition = (key: string) =>
    typeof issue.evidence?.[key] === "string" ? issue.evidence[key].slice(0, 80) : null;
  return JSON.stringify([
    `health:${issue.id}`,
    issue.episode_id ?? issue.first_detected_at,
    issue.code,
    [...(issue.missing_scopes ?? [])].sort(),
    condition("state"),
    condition("reason"),
  ]);
}

export function warningDismissalKey(item: WarningItem): string {
  return item.warningKey ?? JSON.stringify([item.key, item.title, item.values ?? null]);
}

export function warningIsDismissed(item: WarningItem, keys: ReadonlySet<string>): boolean {
  // A stored acknowledgment can never hide an error or a later escalation.
  return item.severity === "warning" && keys.has(warningDismissalKey(item));
}

export function parseWarningDismissals(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  return [
    ...new Set(
      value.filter(
        (key): key is string => typeof key === "string" && key.length > 0 && key.length <= 512,
      ),
    ),
  ].slice(-32);
}

export function addWarningDismissal(keys: string[], key: string): string[] {
  if (!key || key.length > 512) throw new Error("Could not dismiss this warning.");
  const next = [...keys.filter((entry) => entry !== key), key];
  // The shared preference API bounds values to 4 KiB. Keep recent
  // acknowledgments bounded without storing alert bodies or credentials.
  while (next.length > 32 || new TextEncoder().encode(JSON.stringify(next)).length > 4000) {
    next.shift();
  }
  return next;
}
