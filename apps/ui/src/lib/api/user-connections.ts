// Console connection shortcuts resolve the default actor in the selected org.

import { api } from "./client";
import type { UserConnection, UserMcpConnectionsResponse, ConnectionProvider } from "./types";

export async function getUserConnections(): Promise<UserConnection[]> {
  const response = await api.get<UserConnection[]>("/v1/actors/me/connections");
  return response.data;
}

export async function getUserMcpConnections(cursor?: string): Promise<UserMcpConnectionsResponse> {
  const params = new URLSearchParams({ limit: "50" });
  if (cursor) params.set("cursor", cursor);
  const response = await api.get<UserMcpConnectionsResponse>(
    `/v1/actors/me/mcp-connections?${params.toString()}`,
  );
  return response.data;
}

export async function getConnectionProviders(): Promise<ConnectionProvider[]> {
  const response = await api.get<ConnectionProvider[]>("/v1/connection-providers");
  return response.data;
}

export async function createApiKeyConnection(
  provider: string,
  apiKey: string,
  extraFields?: Record<string, string>,
): Promise<UserConnection> {
  const response = await api.post<UserConnection>(`/v1/actors/me/connections/${provider}`, {
    api_key: apiKey,
    ...extraFields,
  });
  return response.data;
}

export async function deleteUserConnection(provider: string): Promise<void> {
  await api.delete(`/v1/actors/me/connections/${encodeURIComponent(provider)}`);
}
