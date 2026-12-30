import { UK_COUNT_FORMS } from "./count-messages";
import { countLocalizations } from "./count-localizations";
import { getSupportedLocale } from "./locale-registry";
import { uiMessagesByLocale } from "./ui-messages";
/**
 * Formatting utilities for displaying numbers, dates, and durations.
 * Centralized to avoid duplication across components.
 */

/**
 * Format a number in compact form (e.g., 1000 → "1.0K", 1500000 → "1.5M")
 */
export function formatCompactNumber(value: number): string {
  if (value >= 1000000) return `${(value / 1000000).toFixed(1)}M`;
  if (value >= 1000) return `${(value / 1000).toFixed(1)}K`;
  return value.toString();
}

export function pluralize(count: number, singular: string, plural?: string, locale = "en"): string {
  if (locale.toLowerCase().split("-")[0] === "uk" && UK_COUNT_FORMS[singular]) {
    const form = new Intl.PluralRules("uk").select(count);
    return UK_COUNT_FORMS[singular][form === "one" ? 0 : form === "few" ? 1 : 2];
  }
  const forms = countLocalizations[getSupportedLocale(locale)]?.[singular];
  if (forms) return forms[new Intl.PluralRules(locale).select(count) === "one" ? 0 : 1];
  if (count === 1) return singular;
  return plural ?? `${singular}s`;
}

export function formatCountLabel(
  count: number,
  singular: string,
  plural?: string,
  locale = "en",
): string {
  return `${new Intl.NumberFormat(locale).format(count)} ${pluralize(count, singular, plural, locale)}`;
}

/**
 * Format token count in compact form
 * @alias formatCompactNumber - provided for semantic clarity
 */
export const formatTokens = formatCompactNumber;

/**
 * Format a USD cost. Uses up to 4 significant fraction digits so that small
 * per-request costs (e.g. $0.0009) remain visible while larger ones stay
 * readable (e.g. $1.23). When `locale` is given, formats with `Intl.NumberFormat`.
 * @param usd Cost in US dollars
 */
export function formatCostUsd(usd: number, locale?: string): string {
  const digits = usd !== 0 && Math.abs(usd) < 0.01 ? 4 : 2;
  if (locale) {
    return new Intl.NumberFormat(locale, {
      style: "currency",
      currency: "USD",
      minimumFractionDigits: digits,
      maximumFractionDigits: digits,
    }).format(usd);
  }
  return `$${usd.toFixed(digits)}`;
}

/**
 * Format milliseconds duration as human-readable string
 * @param ms Duration in milliseconds
 * @returns Formatted string (e.g., "1.23s", "456ms")
 */
export function formatDuration(ms: number): string {
  if (ms >= 1000) {
    return `${(ms / 1000).toFixed(2)}s`;
  }
  return `${ms}ms`;
}

/**
 * Format a date as relative time (e.g., "5 min ago", "2 hours ago", "yesterday")
 */
export function formatRelativeTime(dateString: string, locale?: string): string {
  const date = new Date(dateString);
  const now = new Date();
  const diffMs = now.getTime() - date.getTime();
  const diffSecs = Math.floor(diffMs / 1000);
  const diffMins = Math.floor(diffSecs / 60);
  const diffHours = Math.floor(diffMins / 60);
  const diffDays = Math.floor(diffHours / 24);

  if (locale && getSupportedLocale(locale) !== "en") {
    if (diffSecs < 60)
      return getSupportedLocale(locale) === "uk"
        ? "щойно"
        : (uiMessagesByLocale[getSupportedLocale(locale)]?.["just now"] ?? "just now");
    const format = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
    if (diffMins < 60) return format.format(-diffMins, "minute");
    if (diffHours < 24) return format.format(-diffHours, "hour");
    if (diffDays < 7) return format.format(-diffDays, "day");
    return date.toLocaleDateString(locale);
  }
  if (diffSecs < 60) return "just now";
  if (diffMins < 60) return `${diffMins} min ago`;
  if (diffHours < 24) return `${diffHours} hour${diffHours > 1 ? "s" : ""} ago`;
  if (diffDays === 1) return "yesterday";
  if (diffDays < 7) return `${diffDays} days ago`;
  return date.toLocaleDateString();
}

/**
 * Format a date for display using locale settings
 */
export function formatDate(dateString: string, locale?: string): string {
  return new Date(dateString).toLocaleString(locale);
}

/**
 * Format a date as short date (without time)
 */
export function formatShortDate(dateString: string, locale?: string): string {
  return new Date(dateString).toLocaleDateString(locale);
}

/**
 * Format a Date as relative distance from now (e.g., "5 minutes ago", "in 2 hours").
 * Handles both past and future dates when addSuffix is true.
 */
export function formatDistanceToNow(
  date: Date,
  options?: { addSuffix?: boolean },
  locale?: string,
): string {
  const now = new Date();
  const diff = now.getTime() - date.getTime();
  const seconds = Math.floor(Math.abs(diff) / 1000);
  const minutes = Math.floor(seconds / 60);
  const hours = Math.floor(minutes / 60);
  const days = Math.floor(hours / 24);

  if (locale) {
    const [value, unit] =
      days > 0
        ? ([days, "day"] as const)
        : hours > 0
          ? ([hours, "hour"] as const)
          : minutes > 0
            ? ([minutes, "minute"] as const)
            : ([seconds, "second"] as const);
    return options?.addSuffix
      ? new Intl.RelativeTimeFormat(locale, { numeric: "auto" }).format(
          diff < 0 ? value : -value,
          unit,
        )
      : new Intl.NumberFormat(locale, { style: "unit", unit, unitDisplay: "long" }).format(value);
  }
  let result = "";
  if (days > 0) {
    result = `${days} day${days > 1 ? "s" : ""}`;
  } else if (hours > 0) {
    result = `${hours} hour${hours > 1 ? "s" : ""}`;
  } else if (minutes > 0) {
    result = `${minutes} minute${minutes > 1 ? "s" : ""}`;
  } else {
    result = "less than a minute";
  }

  if (options?.addSuffix) {
    return diff > 0 ? `${result} ago` : `in ${result}`;
  }
  return result;
}

/**
 * Format bytes in human-readable form (B, KB, MB, GB).
 * Pass `{ roundKb: true }` for compact media badges that round sub-MB values to whole KB (min 1 KB).
 */
export function formatBytes(bytes: number, options?: { roundKb?: boolean }): string {
  if (options?.roundKb) {
    if (bytes >= 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024 * 1024)).toFixed(1)} GB`;
    if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
    return `${Math.max(1, Math.round(bytes / 1024))} KB`;
  }
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(1)} GB`;
}

/**
 * Format file size in human-readable form (B, KB, MB, GB), or null for missing/negative values.
 */
export function formatFileSize(sizeBytes: number | undefined): string | null {
  if (typeof sizeBytes !== "number" || !Number.isFinite(sizeBytes) || sizeBytes < 0) return null;
  return formatBytes(sizeBytes);
}

/**
 * Format milliseconds as compact duration including minute range.
 * Unlike formatDuration which only handles ms/s, this also handles minutes.
 */
export function formatDurationCompact(ms: number): string {
  if (ms < 1000) return `${Math.round(ms)}ms`;
  if (ms < 60000) return `${(ms / 1000).toFixed(1)}s`;
  return `${(ms / 60000).toFixed(1)}m`;
}
