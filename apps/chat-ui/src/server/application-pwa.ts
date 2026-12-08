import type { MetadataRoute } from "next";
import { cache } from "react";
import { bootstrap, channelForHost } from "./config";

// Only the public presentation projection enters install metadata, never the
// authenticated resource manifest or an Application management identifier.
export const applicationPresentation = cache(async (host: string) => {
  const target = await channelForHost(host);
  if (!target.startsWith("application_")) return null;
  const config = await bootstrap(target);
  return { name: config.name as string, description: config.description as string };
});

export const applicationColor = "#0A1636";
export const installHeaders = { "Cache-Control": "no-store", Vary: "Host" };

export function applicationManifest(config: {
  name: string;
  description: string;
}): MetadataRoute.Manifest {
  return {
    // Each published hostname is its own installation. Deep links must not
    // create separate apps or become the launch URL.
    id: "/",
    name: config.name,
    short_name: config.name,
    description: config.description,
    start_url: "/",
    scope: "/",
    display: "standalone",
    background_color: applicationColor,
    theme_color: applicationColor,
    icons: [192, 512].map((size) => ({
      src: `/application-icon/${size}`,
      sizes: `${size}x${size}`,
      type: "image/png",
      purpose: "any",
    })),
  };
}
