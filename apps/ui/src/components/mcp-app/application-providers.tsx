"use client";
import { usePathname } from "next/navigation";
import type { ReactNode } from "react";
import { AuthProvider } from "@/providers/auth-provider";
import { OrgProvider } from "@/providers/org-provider";
import { FeatureFlagsProvider } from "@/providers/feature-flags-provider";
import { McpAppProvider } from "./provider";

export function ApplicationProviders({
  children,
  initialOrgId,
}: {
  children: ReactNode;
  initialOrgId: string | null;
}) {
  // Header route matchers ignore case and canonicalize trailing slashes.
  // Keep the provider boundary at least as restrictive as that exemption.
  const pathname = usePathname().toLowerCase().replace(/\/+$/, "");
  if (pathname === "/mcp-app/published-view") return children;
  if (pathname === "/mcp-app" || pathname.startsWith("/mcp-app/"))
    return <McpAppProvider>{children}</McpAppProvider>;
  return (
    <AuthProvider>
      <OrgProvider initialOrgId={initialOrgId}>
        <FeatureFlagsProvider>{children}</FeatureFlagsProvider>
      </OrgProvider>
    </AuthProvider>
  );
}
