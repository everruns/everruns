// External AI clients (Claude, ChatGPT, Cursor, ...) the signed-in person
// approved to act as them on /mcp. User-scoped: not tied to the selected org.

import { api } from "./client";
import type {
  ConnectedClientAccess,
  ConnectedClientsResponse,
  OrgAiClientMode,
  OrgAiClientRule,
  OrgAiClientsResponse,
  OrgIdentityProvidersResponse,
} from "./types";

export async function getConnectedClients(): Promise<ConnectedClientsResponse> {
  const response = await api.get<ConnectedClientsResponse>("/v1/platform/user/connected-clients");
  return response.data;
}

export async function revokeConnectedClient(grantId: string): Promise<void> {
  await api.delete(`/v1/platform/user/connected-clients/${encodeURIComponent(grantId)}`);
}

export interface UpdateConnectedClient {
  access: ConnectedClientAccess;
  /** Organization public ids; omit for all of the person's organizations. */
  organization_ids?: string[] | null;
}

export async function updateConnectedClient(
  grantId: string,
  input: UpdateConnectedClient,
): Promise<void> {
  await api.patch(`/v1/platform/user/connected-clients/${encodeURIComponent(grantId)}`, input);
}

// Organization view (admins): clients members use in the organization and the
// organization's policy over them.

function orgBase(org: string): string {
  return `/v1/platform/orgs/${encodeURIComponent(org)}/ai-clients`;
}

export async function getOrgAiClients(org: string): Promise<OrgAiClientsResponse> {
  return (await api.get<OrgAiClientsResponse>(orgBase(org))).data;
}

export async function setOrgAiClientMode(org: string, mode: OrgAiClientMode): Promise<void> {
  await api.put(`${orgBase(org)}/mode`, { mode });
}

export async function setOrgAiClientRule(
  org: string,
  input: { client_id: string; user_id?: string | null; rule: OrgAiClientRule },
): Promise<void> {
  await api.put(`${orgBase(org)}/rules`, input);
}

// Enterprise sign-in (admins): identity providers whose ID-JAG assertions AI
// clients may exchange for access to the organization.

function providersBase(org: string): string {
  return `/v1/platform/orgs/${encodeURIComponent(org)}/identity-providers`;
}

export interface CreateOrgIdentityProvider {
  name: string;
  issuer: string;
  tenant?: string | null;
  jwks_uri?: string | null;
  max_access: ConnectedClientAccess;
}

export async function getOrgIdentityProviders(org: string): Promise<OrgIdentityProvidersResponse> {
  return (await api.get<OrgIdentityProvidersResponse>(providersBase(org))).data;
}

export async function createOrgIdentityProvider(
  org: string,
  input: CreateOrgIdentityProvider,
): Promise<void> {
  await api.post(providersBase(org), input);
}

export async function removeOrgIdentityProvider(org: string, id: string): Promise<void> {
  await api.delete(`${providersBase(org)}/${encodeURIComponent(id)}`);
}
