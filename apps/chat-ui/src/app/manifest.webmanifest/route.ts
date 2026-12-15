import { hostOf } from "../../server/config";
import {
  applicationManifest,
  applicationPresentation,
  installHeaders,
} from "../../server/application-pwa";

export async function GET(request: Request) {
  try {
    const config = await applicationPresentation(hostOf(request));
    if (config)
      return Response.json(applicationManifest(config), {
        headers: { ...installHeaders, "Content-Type": "application/manifest+json" },
      });
  } catch {
    // Unknown, unpublished and unavailable hosts cannot advertise an app.
  }
  return new Response(null, { status: 404, headers: installHeaders });
}
