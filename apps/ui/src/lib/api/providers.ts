// Provider and Model API functions
// Org is sent via everruns_org cookie (set by OrgProvider via /v1/platform/users/me/switch-org)

import { api, getBackendUrl } from "./client";
import type {
  Provider,
  Model,
  ModelWithProvider,
  CreateProviderRequest,
  CheckCredentialsRequest,
  CredentialCheckResult,
  UpdateProviderRequest,
  CreateModelRequest,
  UpdateModelRequest,
  ListResponse,
  SyncModelsResponse,
  ProvidersConfigResponse,
} from "./types";

// Provider CRUD
export async function getProviders(): Promise<Provider[]> {
  const response = await api.get<ListResponse<Provider>>("/v1/platform/providers");
  return response.data.data;
}

export async function getProvider(providerId: string): Promise<Provider> {
  const response = await api.get<Provider>(`/v1/platform/providers/${providerId}`);
  return response.data;
}

export async function createProvider(data: CreateProviderRequest): Promise<Provider> {
  const response = await api.post<Provider>("/v1/platform/providers", data);
  return response.data;
}

// Probes the key against the provider without storing anything, so org setup
// can reject a bad key at entry instead of at the first agent run.
export async function checkProviderCredentials(
  data: CheckCredentialsRequest,
): Promise<CredentialCheckResult> {
  const response = await api.post<CredentialCheckResult>(
    "/v1/platform/providers/check-credentials",
    data,
  );
  return response.data;
}

export async function updateProvider(
  providerId: string,
  data: UpdateProviderRequest,
): Promise<Provider> {
  const response = await api.patch<Provider>(`/v1/platform/providers/${providerId}`, data);
  return response.data;
}

export async function deleteProvider(providerId: string): Promise<void> {
  await api.delete(`/v1/platform/providers/${providerId}`);
}

export async function syncProviderModels(providerId: string): Promise<SyncModelsResponse> {
  const response = await api.post<SyncModelsResponse>(
    `/v1/platform/providers/${providerId}/sync-models`,
  );
  return response.data;
}

// Clear the "new" flag on a provider's discovered models: only models
// discovered after this call, and still disabled, read back as new.
export async function reviewProviderModels(providerId: string): Promise<Provider> {
  const response = await api.post<Provider>(`/v1/platform/providers/${providerId}/models/review`);
  return response.data;
}

// Caller policies plus the per-driver credential schemas the Settings UI renders
// as discrete typed inputs (multi-field AWS keys, Entra OAuth fields).
export async function getProvidersConfig(): Promise<ProvidersConfigResponse> {
  const response = await api.get<ProvidersConfigResponse>("/v1/platform/providers/config");
  return response.data;
}

// Driver ids whose backend driver declares an interactive OAuth connect flow.
// This mirrors `DriverDescriptor::oauth` on the server, which stays the source
// of truth: `authorize` rejects drivers that do not declare it. It is kept
// client-side deliberately — the whole driver list, key placeholders, and base
// URLs are already hardcoded here, and the Add-Provider hint needs per-driver
// capability before any provider row exists. Folding all of this onto a backend
// driver-capability catalog endpoint is a separate, larger change (tracked as a
// follow-up); until then this single-entry set is the smallest consistent shim.
const OAUTH_PROVIDER_TYPES = new Set<string>(["openrouter"]);

export function providerSupportsOAuth(providerType: string): boolean {
  return OAUTH_PROVIDER_TYPES.has(providerType);
}

// Browser-navigation URL that begins the provider's OAuth connect flow. This is
// a server redirect (sets a state cookie), so it must hit the backend directly
// rather than going through the API client.
export type ProviderOAuthReturnTo = "setup";

export function providerOAuthAuthorizeUrl(
  providerId: string,
  returnTo?: ProviderOAuthReturnTo,
): string {
  const url = `${getBackendUrl()}/v1/platform/providers/${providerId}/oauth/authorize`;
  return returnTo ? `${url}?return_to=${returnTo}` : url;
}

// Begin the provider's OAuth connect flow from a click. A top-level navigation
// cannot refresh an expired session cookie (only API calls retry after a
// refresh), so touch the provider through the API client first: that renews the
// session if needed, and the authorize redirect then carries a live cookie.
export async function startProviderOAuth(
  providerId: string,
  returnTo?: ProviderOAuthReturnTo,
): Promise<void> {
  await getProvider(providerId);
  window.location.assign(providerOAuthAuthorizeUrl(providerId, returnTo));
}

// Model CRUD
export async function getModels(): Promise<ModelWithProvider[]> {
  const response = await api.get<ListResponse<ModelWithProvider>>("/v1/platform/models");
  return response.data.data;
}

export async function getProviderModels(providerId: string): Promise<Model[]> {
  const response = await api.get<ListResponse<Model>>(
    `/v1/platform/providers/${providerId}/models`,
  );
  return response.data.data;
}

export async function getModel(modelId: string): Promise<ModelWithProvider> {
  const response = await api.get<ModelWithProvider>(`/v1/platform/models/${modelId}`);
  return response.data;
}

export async function createModel(providerId: string, data: CreateModelRequest): Promise<Model> {
  const response = await api.post<Model>(`/v1/platform/providers/${providerId}/models`, data);
  return response.data;
}

export async function updateModel(modelId: string, data: UpdateModelRequest): Promise<Model> {
  const response = await api.patch<Model>(`/v1/platform/models/${modelId}`, data);
  return response.data;
}

export async function deleteModel(modelId: string): Promise<void> {
  await api.delete(`/v1/platform/models/${modelId}`);
}
