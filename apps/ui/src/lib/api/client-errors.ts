import { api } from "./client";

// Console crash reports (crates/server/src/api/client_errors.rs). An error page
// alone leaves nothing to diagnose once the tab is closed, so error boundaries
// send what they caught to the server log. Best effort: a failed report is
// dropped, and one page load sends at most a few.

const MAX_REPORTS_PER_PAGE = 5;
const sent = new Set<string>();

export interface ClientErrorContext {
  /** Which error boundary caught it, such as `chat` or `app`. */
  boundary: string;
  /** React's component stack, when the boundary has it. */
  componentStack?: string | null;
}

export function reportClientError(
  error: unknown,
  { boundary, componentStack }: ClientErrorContext,
) {
  if (typeof window === "undefined") return;
  const err = error instanceof Error ? error : new Error(String(error));
  const key = `${boundary}:${err.message}`;
  if (sent.has(key) || sent.size >= MAX_REPORTS_PER_PAGE) return;
  sent.add(key);
  const digest = (err as Error & { digest?: string }).digest;
  api
    .post("/v1/platform/user/client-errors", {
      boundary,
      message: `${err.name}: ${err.message}`,
      stack: err.stack ?? null,
      component_stack: componentStack ?? null,
      digest: digest ?? null,
      // Path only: a query string can carry tokens.
      path: window.location.pathname,
    })
    .catch(() => {});
}

/** Test hook: forget which reports this page already sent. */
export function resetClientErrorReports() {
  sent.clear();
}
