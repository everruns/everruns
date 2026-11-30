"use client";
import { useQuery } from "@tanstack/react-query";
import { api } from "@/lib/api/client";
import { CopyButton } from "@/components/ui/copy-button";
import { useUiTranslations } from "@/providers/locale-provider";

/** The API owns the canonical resource URL, including its deployment origin. */
export function PublishedMcpAddress({ configPath }: { configPath: string }) {
  const ui = useUiTranslations();
  const config = useQuery({
    queryKey: ["published-mcp-address", configPath],
    retry: false,
    queryFn: async () => (await api.get<{ mcp_url?: string }>(configPath)).data,
  });
  const address = config.data?.mcp_url;
  if (!address) return null;
  return (
    <section className="my-4 flex flex-col gap-2">
      <h3 className="text-sm font-semibold">{ui("MCP App")}</h3>
      <p className="text-sm text-muted-foreground">
        {ui("Connect this address in an MCP Apps host. Access follows the published audience.")}
      </p>
      <div className="flex min-w-0 gap-2">
        <code className="min-w-0 flex-1 overflow-x-auto border bg-muted/40 p-2 text-xs">
          {address}
        </code>
        <CopyButton value={address} label={ui("Copy MCP address")} className="my-0 size-8 border" />
      </div>
    </section>
  );
}
