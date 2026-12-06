"use client";
// Locale adapter only. Disclosure, timing, lazy mounting and paging live in the library.
import {
  TurnWorkLog as SharedTurnWorkLog,
  WorkLogEntries as SharedWorkLogEntries,
  type TurnWorkLogProps,
} from "@everruns/workspace-ui";
import { formatWorkLogErrorCount, formatWorkLogIssueCount } from "@/lib/i18n";
import { useLocale } from "@/providers/locale-provider";
import type { ReactNode } from "react";
export { WORK_LOG_PAGE_SIZE } from "@everruns/workspace-ui";
export function TurnWorkLog(props: Omit<TurnWorkLogProps, "labels">) {
  const { locale, t } = useLocale();
  return (
    <SharedTurnWorkLog
      {...props}
      labels={{
        sending: t("turn_sending"),
        connecting: t("turn_still_connecting"),
        queued: t("turn_queued"),
        queuedStatus: t("turn_queued_status"),
        starting: t("turn_starting"),
        waiting: t("turn_waiting_for_worker"),
        thinking: t("turn_thinking"),
        working: t("working"),
        workedFor: (duration) => t("worked_for", { duration }),
        workingFor: (duration) => t("working_for", { duration }),
        stoppedAfter: (duration) => t("turn_stopped_after", { duration }),
        issues: (count) => formatWorkLogIssueCount(locale, count),
        errors: (count) => formatWorkLogErrorCount(locale, count),
      }}
    />
  );
}
export function WorkLogEntries({ entries }: { entries: ReactNode[] }) {
  const { t } = useLocale();
  return (
    <SharedWorkLogEntries
      entries={entries}
      earlierLabel={(count) => t("show_earlier_steps", { count })}
    />
  );
}
