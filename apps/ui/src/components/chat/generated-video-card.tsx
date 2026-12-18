/**
 * Decisions:
 * - `generate_video` saves each clip as a session file and returns its path.
 *   The card plays that file from the session's own download route, the same
 *   one desktop recordings use, so no clip URL from a provider ever reaches
 *   the page.
 * - Only a path under `/workspace` that ends in `.mp4` is played, and it is
 *   encoded segment by segment, so a result cannot point the player at
 *   another route or origin.
 * - Like generated images, a clip is the answer: the card sits outside the
 *   folded work log, above the reply.
 */
"use client";

import { Clapperboard, Download } from "lucide-react";
import type { ToolCompletedData } from "@/lib/api/types";
import { getFullText } from "./tool-call-utils";
import { sessionFileDownloadUrl } from "./desktop-recordings";
import { useUiTranslations } from "@/providers/locale-provider";

export const VIDEO_TOOLS = new Set(["generate_video"]);

export interface GeneratedVideo {
  /** Session file path without the `/workspace` prefix, as the files API names it. */
  path: string;
  filename: string;
  model: string | null;
  seconds: number | null;
  sizeBytes: number | null;
  costUsd: number | null;
}

function asNumber(value: unknown): number | null {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string" && value.trim() !== "") {
    const parsed = Number(value);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

/** The finished clip in a `generate_video` result, if any. */
export function extractGeneratedVideo(toolName: string, resultText: string): GeneratedVideo | null {
  if (!VIDEO_TOOLS.has(toolName) || !resultText.trimStart().startsWith("{")) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(resultText);
  } catch {
    return null;
  }
  if (!parsed || typeof parsed !== "object") return null;
  const record = parsed as Record<string, unknown>;
  const file = record.session_file;
  if (record.status !== "completed" || typeof file !== "string") return null;
  if (!file.startsWith("/workspace/") || !file.toLowerCase().endsWith(".mp4")) return null;
  const path = file.slice("/workspace".length);
  if (path.split("/").some((segment) => segment === "..")) return null;
  return {
    path,
    filename:
      typeof record.filename === "string"
        ? record.filename
        : (path.split("/").pop() ?? "video.mp4"),
    model: typeof record.model === "string" ? record.model : null,
    seconds: asNumber(record.seconds),
    sizeBytes: asNumber(record.size_bytes),
    costUsd: asNumber(record.cost_usd),
  };
}

/** Whether a finished tool call produced a clip worth showing outside the fold. */
export function hasGeneratedVideo(toolName: string, result: ToolCompletedData | undefined) {
  if (!VIDEO_TOOLS.has(toolName) || !result) return false;
  return extractGeneratedVideo(toolName, getFullText(result.result)) !== null;
}

function formatBytes(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
}

/** A finished `generate_video` call: the clip plays inline, with its length and cost. */
export function GeneratedVideoCard({
  sessionId,
  toolName,
  result,
}: {
  sessionId: string;
  toolName: string;
  result: ToolCompletedData;
}) {
  const ui = useUiTranslations();
  const video = extractGeneratedVideo(toolName, getFullText(result.result));
  if (!video) return null;
  const url = sessionFileDownloadUrl(sessionId, video.path);
  const details = [
    video.model,
    video.seconds ? `${video.seconds} s` : null,
    video.costUsd != null ? `$${video.costUsd.toFixed(2)}` : null,
  ]
    .filter(Boolean)
    .join(" · ");

  return (
    <section
      className="max-w-2xl overflow-hidden rounded-[8px] border border-border/70 bg-background"
      data-testid="generated-video-card"
    >
      <header className="flex items-center gap-2 border-b border-border/70 px-3 py-2 text-xs">
        <Clapperboard className="h-3.5 w-3.5 text-muted-foreground" />
        <span className="font-medium text-foreground">{ui("Generated video")}</span>
        <span className="min-w-0 flex-1 truncate text-muted-foreground">{details}</span>
        <span className="shrink-0 truncate text-muted-foreground">
          {[video.filename, video.sizeBytes ? formatBytes(video.sizeBytes) : null]
            .filter(Boolean)
            .join(" · ")}
        </span>
        <a
          href={url}
          download={video.filename}
          className="inline-flex shrink-0 items-center gap-1 text-muted-foreground transition-colors hover:text-foreground"
        >
          <Download className="h-3.5 w-3.5" />
          {ui("Download")}
        </a>
      </header>
      {/* Generated clips have no caption track to offer. */}
      {/* eslint-disable-next-line jsx-a11y/media-has-caption */}
      <video
        aria-label={ui("Generated video {value0}", { value0: video.filename })}
        controls
        playsInline
        preload="metadata"
        src={url}
        className="block max-h-[480px] w-full bg-black"
      />
    </section>
  );
}
