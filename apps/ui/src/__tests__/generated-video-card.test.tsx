import { render, screen } from "@testing-library/react";
import {
  extractGeneratedVideo,
  GeneratedVideoCard,
  hasGeneratedVideo,
} from "@/components/chat/generated-video-card";
import { generatedImageCards } from "@/components/chat/generated-gif-player";
import type { Event, ToolCompletedData } from "@/lib/api/types";

function videoResult(overrides: Record<string, unknown> = {}): string {
  return JSON.stringify({
    status: "completed",
    video_id: "video_abc",
    session_file: "/workspace/.outputs/videos/shot-01.mp4",
    filename: "shot-01.mp4",
    media_type: "video/mp4",
    size_bytes: 7_340_032,
    seconds: "4",
    model: "muse-video-2.0",
    cost_usd: 0.32,
    ...overrides,
  });
}

function completed(text: string, toolName = "generate_video"): ToolCompletedData {
  return {
    tool_call_id: "call-video",
    tool_name: toolName,
    success: true,
    status: "success",
    result: [{ type: "text", text }],
  };
}

describe("extractGeneratedVideo", () => {
  it("reads a finished clip from generate_video results only", () => {
    expect(extractGeneratedVideo("generate_video", videoResult())).toEqual({
      path: "/.outputs/videos/shot-01.mp4",
      filename: "shot-01.mp4",
      model: "muse-video-2.0",
      seconds: 4,
      sizeBytes: 7_340_032,
      costUsd: 0.32,
    });
    expect(extractGeneratedVideo("generate_image", videoResult())).toBeNull();
    expect(extractGeneratedVideo("generate_video", "not json")).toBeNull();
  });

  it("shows nothing for a clip still rendering", () => {
    const rendering = JSON.stringify({
      status: "rendering",
      video_id: "video_abc",
    });
    expect(extractGeneratedVideo("generate_video", rendering)).toBeNull();
    expect(hasGeneratedVideo("generate_video", completed(rendering))).toBe(false);
  });

  it("refuses paths outside the workspace or that are not MP4", () => {
    for (const file of [
      "/etc/passwd.mp4",
      "https://evil.example/a.mp4",
      "/workspace/../secrets.mp4",
      "/workspace/clip.html",
    ]) {
      expect(
        extractGeneratedVideo("generate_video", videoResult({ session_file: file })),
      ).toBeNull();
    }
  });
});

describe("GeneratedVideoCard", () => {
  it("plays the session file with its length and cost", () => {
    render(
      <GeneratedVideoCard
        sessionId="session_01"
        toolName="generate_video"
        result={completed(videoResult())}
      />,
    );
    const card = screen.getByTestId("generated-video-card");
    expect(card).toHaveTextContent("Generated video");
    expect(card).toHaveTextContent("muse-video-2.0 · 4 s · $0.32");
    expect(card).toHaveTextContent("shot-01.mp4 · 7.0 MB");
    const video = card.querySelector("video");
    expect(video?.getAttribute("src")).toMatch(
      /\/v1\/platform\/sessions\/session_01\/fs\/_\/download\/\.outputs\/videos\/shot-01\.mp4$/,
    );
  });

  it("sits beside generated images outside the fold", () => {
    const events = [
      {
        id: "e1",
        type: "tool.completed",
        ts: "2026-12-18T00:00:00Z",
        data: completed(videoResult()),
      },
    ] as unknown as Event[];
    expect(generatedImageCards(events, "session_01")).toHaveLength(1);
    expect(generatedImageCards(events)).toHaveLength(0);
  });
});
