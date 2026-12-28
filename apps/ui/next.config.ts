import type { NextConfig } from "next";

export function webMcpPermissionsPolicy(env: {
  feature: string | undefined;
  deploymentGrade: string | undefined;
  devMode: string | undefined;
}): string {
  const deployment = env.deploymentGrade?.toLowerCase();
  const local =
    deployment === "dev" ||
    deployment === "development" ||
    (env.deploymentGrade === undefined && (env.devMode === "true" || env.devMode === "1"));
  const grade = env.feature ?? "adoption";
  const available =
    grade === "internal" || grade === "adoption" || grade === "prod" || (grade === "dev" && local);
  return available ? "tools=(self)" : "tools=()";
}

// Set only by the `e2e:serve` script: a built console that keeps the /dev pages, which show in
// development only. A release build never sets it, so it cannot ship those pages.
const e2eBuild = process.env.UI_E2E_BUILD === "1";

const nextConfig: NextConfig = {
  // `next start`, which serves the end-to-end build, does not support standalone output. It also
  // runs in production mode and refuses the flag that the build step needs.
  output: e2eBuild ? undefined : "standalone",
  ...(e2eBuild &&
    process.env.NODE_ENV === "development" && { experimental: { allowDevelopmentBuild: true } }),
  // `npm run build` generates route types and runs tsrs before compilation.
  // Keep TypeScript installed for tools that consume its JavaScript API.
  typescript: { ignoreBuildErrors: true },
  transpilePackages: [
    "@everruns/generative-ui",
    "@everruns/workspace-ui",
    "@rjsf/core",
    "@rjsf/utils",
    "@rjsf/validator-ajv8",
    "@x0k/json-schema-merge",
  ],
  async redirects() {
    return [
      // Retired entry points redirect before layouts can stream a successful response.
      { source: "/knowledge-indexes", destination: "/knowledge", permanent: true },
      { source: "/knowledge-indexes/:path*", destination: "/knowledge", permanent: true },
      {
        source: "/agents/:agentId/endpoints/:path*",
        destination: "/agents/:agentId/channels/:path*",
        permanent: true,
      },
      // The org MCP catalog moved from the main navigation to Settings >
      // Organization (knowledge/integrations/user-mcp-servers.md, step 8).
      // Personal MCP servers live in Settings > MCP servers.
      { source: "/mcp-servers", destination: "/settings/mcp-catalog", permanent: true },
      { source: "/mcp-servers/:path*", destination: "/settings/mcp-catalog", permanent: true },
      // Sandbox Templates and provider accounts became tabs of Sandboxes.
      { source: "/sandbox-templates", destination: "/sandboxes/templates", permanent: true },
      {
        source: "/sandbox-templates/:path*",
        destination: "/sandboxes/templates/:path*",
        permanent: true,
      },
      { source: "/sandbox-provider-accounts", destination: "/sandboxes/accounts", permanent: true },
      // Virtual users became Actors under Identities (Actors and Roles tabs).
      { source: "/virtual-users", destination: "/identities", permanent: true },
      { source: "/virtual-users/:path*", destination: "/identities/:path*", permanent: true },
    ];
  },
  async headers() {
    // THREAT[TM-WEB-014]: deny browser tool registration unless the deployment gate is open;
    // when open, keep discovery and invocation restricted to the document's own origin.
    return [
      {
        source: "/mcp-app/:path*",
        headers: [{ key: "Content-Security-Policy", value: "default-src 'self'; script-src 'self' 'unsafe-inline' 'unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self'; media-src 'self' data: blob:; connect-src 'self'; frame-src 'self' blob:; object-src 'none'; base-uri 'self'; form-action 'none'" }],
      },
      {
        source: "/:path*",
        headers: [
          {
            key: "Permissions-Policy",
            value: webMcpPermissionsPolicy({
              feature: process.env.FEATURE_WEBMCP,
              deploymentGrade: process.env.DEPLOYMENT_GRADE,
              devMode: process.env.DEV_MODE,
            }),
          },
        ],
      },
    ];
  },
  // API routing handled by Caddy reverse proxy and backend route layout.
  // No Next.js rewrites needed
};

export default nextConfig;
