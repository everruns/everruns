import { api, getBackendUrl } from "./client";

/** An external account agents in this organization know as a person. */
export interface ActorBinding {
  id: string;
  provider: string;
  realm: string;
  subject: string;
  management_user_id?: string | null;
  /** Set when the person proved the account and linked it to themselves. */
  linked_at?: string | null;
}

export interface LinkPreview {
  existing_actor_id?: string | null;
  existing_actor_name?: string | null;
  sessions: number;
  connections: number;
  roles: string[];
}

export interface ActorLinkRequest {
  id: string;
  provider: "slack" | "github";
  status: "pending" | "proved" | "linked" | "cancelled";
  expires_at: string;
  code?: string;
  authorize_url?: string;
  account?: { realm: string; subject: string; display_name?: string | null };
  preview?: LinkPreview;
}

export const listMyLinks = async () =>
  (await api.get<{ data: ActorBinding[] }>("/v1/platform/user/links")).data.data;

export const startLink = async (provider: "slack" | "github") =>
  (await api.post<ActorLinkRequest>("/v1/platform/user/links", { provider })).data;

export const getLinkRequest = async (id: string) =>
  (await api.get<ActorLinkRequest>(`/v1/platform/user/links/requests/${id}`)).data;

export const confirmLink = async (id: string) =>
  (
    await api.post<{
      binding_id: string;
      merged_actor_id?: string | null;
      already_linked: boolean;
    }>(`/v1/platform/user/links/requests/${id}/confirm`)
  ).data;

export const unlinkMine = async (bindingId: string) =>
  api.post(`/v1/platform/user/links/${bindingId}/unlink`);

/** The browser URL that signs in to GitHub for a link request. */
export const githubLinkUrl = (request: ActorLinkRequest) =>
  request.authorize_url ? `${getBackendUrl()}${request.authorize_url}` : null;

export const providerLabel = (provider: string) =>
  provider === "slack"
    ? "Slack"
    : provider === "github"
      ? "GitHub"
      : provider === "everruns"
        ? "Everruns console"
        : provider;
