import { ImageResponse } from "next/og";
import { hostOf } from "../../../server/config";
import {
  applicationColor,
  applicationPresentation,
  installHeaders,
} from "../../../server/application-pwa";

export async function GET(request: Request, { params }: { params: Promise<{ size: string }> }) {
  const { size } = await params;
  if (!["180", "192", "512"].includes(size)) return new Response(null, { status: 404 });
  try {
    const config = await applicationPresentation(hostOf(request));
    if (config) {
      const pixels = Number(size);
      return new ImageResponse(
        <div
          style={{
            width: "100%",
            height: "100%",
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            background: applicationColor,
            color: "#ffffff",
            fontSize: pixels * 0.5,
            fontWeight: 700,
          }}
        >
          {Array.from(config.name.trim())[0]?.toUpperCase() || "A"}
        </div>,
        { width: pixels, height: pixels, headers: installHeaders },
      );
    }
  } catch {
    // Do not substitute another publication's identity when lookup fails.
  }
  return new Response(null, { status: 404, headers: installHeaders });
}
