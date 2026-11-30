// MCP Apps (SEP-1865) host helpers for the console: read the view a tool call
// recorded, build the frame's content security policy, and talk to the server
// endpoints that load views and relay a view's calls.
//
// See knowledge/integrations/mcp-apps-host.md.

import { api } from "@/lib/api/client";

export * from "@everruns/generative-ui/mcp-apps";
import type {
  McpAppCall,
  McpAppView,
  McpAppToolCallResponse,
} from "@everruns/generative-ui/mcp-apps";

export async function getMcpAppView(sessionId: string, app: McpAppCall): Promise<McpAppView> {
  const params = new URLSearchParams({ server: app.server, uri: app.resource_uri });
  const response = await api.get<McpAppView>(
    `/v1/platform/sessions/${sessionId}/mcp-apps/view?${params.toString()}`,
  );
  return response.data;
}

export async function callMcpAppTool(
  sessionId: string,
  request: { server: string; name: string; arguments: unknown; confirmed: boolean },
): Promise<McpAppToolCallResponse> {
  const response = await api.post<McpAppToolCallResponse>(
    `/v1/platform/sessions/${sessionId}/mcp-apps/tools-call`,
    request,
  );
  return response.data;
}

export async function readMcpAppResource(
  sessionId: string,
  request: { server: string; uri: string },
): Promise<Record<string, unknown>> {
  const response = await api.post<Record<string, unknown>>(
    `/v1/platform/sessions/${sessionId}/mcp-apps/resources-read`,
    request,
  );
  return response.data;
}

/** Window event a view's `ui/message` raises; the session's composer fills its draft. */
export const COMPOSE_DRAFT_EVENT = "everruns:compose-draft";

export interface ComposeDraftDetail {
  sessionId: string;
  text: string;
}
