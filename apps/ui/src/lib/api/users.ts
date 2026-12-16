// Users API client functions
import { api } from "./client";
import type { UpdateProfileRequest, ProfileResponse } from "./types";

interface SwitchOrgResponse {
  success: boolean;
  org_id: string;
}

/**
 * Update current user's profile (name).
 */
export async function updateProfile(req: UpdateProfileRequest): Promise<ProfileResponse> {
  const response = await api.patch<ProfileResponse>("/v1/platform/users/me", req);
  return response.data;
}

/**
 * Switch the current organization.
 * Sets a server-side cookie (everruns_org) that will be sent with all subsequent requests.
 * This is the preferred method for org selection as cookies work with SSE (EventSource).
 */
export async function switchOrg(orgId: string): Promise<SwitchOrgResponse> {
  const response = await api.post<SwitchOrgResponse>("/v1/platform/users/me/switch-org", {
    org_id: orgId,
  });
  return response.data;
}
