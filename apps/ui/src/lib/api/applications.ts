import { api } from "./client";
export type PublicationAppearance = {
  theme: "current" | "everruns" | "chatgpt";
  color_mode: "system" | "light" | "dark";
};
export type CollaborationPolicy = {
  external_agents: boolean;
  allow_room_creation: boolean;
  allow_participant_invites: boolean;
  max_active_rooms: number;
  max_rooms_per_participant: number;
  max_posts_per_hour: number;
  templates: {
    name: string;
    agents: string[];
    allow_application_visibility: boolean;
    loop_limits: {
      max_hops: number;
      max_wakes_per_agent_hour: number;
      max_agent_posts_hour: number;
    };
  }[];
};
export type ApplicationParticipant = {
  id: string;
  name: string;
  handle: string;
  kind: "person" | "agent";
  active: boolean;
  can_post: boolean;
  can_create: boolean;
  can_invite: boolean;
};
export type ApplicationResource = {
  slug: string;
  name: string;
  kind: "chat" | "room" | "memory";
  resource_id: string;
  writable: boolean;
};
export type ApplicationInput = {
  name: string;
  slug: string;
  description: string;
  config: {
    appearance?: PublicationAppearance;
    membership: "open" | "invites" | "org_users";
    invites: string[];
    show_in_sidebar: boolean;
    automations: boolean;
    api_only?: boolean;
    collaboration?: CollaborationPolicy;
  };
  resources: ApplicationResource[];
};
export type Application = ApplicationInput & {
  id: string;
  status: "draft" | "published" | "archived";
  version: number;
  public_url: string | null;
  url_aliases?: string[];
  created_at: string;
  updated_at: string;
};
export const listApplications = async (includeArchived = false) =>
  (await api.get<Application[]>(`/v1/platform/applications?include_archived=${includeArchived}`))
    .data;
export const getApplication = async (id: string) =>
  (await api.get<Application>(`/v1/platform/applications/${id}`)).data;
export const createApplication = async (input: ApplicationInput) =>
  (await api.post<Application>("/v1/platform/applications", input)).data;
export const updateApplication = async (id: string, input: ApplicationInput, version: number) =>
  (await api.patch<Application>(`/v1/platform/applications/${id}`, { ...input, version })).data;
export const setApplicationStatus = async (
  id: string,
  status: Application["status"],
  version: number,
) =>
  (await api.post<Application>(`/v1/platform/applications/${id}/status`, { status, version })).data;
export const listApplicationLaunchers = async () =>
  (await api.get<{ id: string; name: string; url: string }[]>("/v1/platform/application-launchers"))
    .data;

export const createApplicationResource = async (
  id: string,
  input: {
    version: number;
    kind: ApplicationResource["kind"];
    name: string;
    slug: string;
    agent_id?: string;
  },
) => (await api.post<Application>(`/v1/platform/applications/${id}/resources`, input)).data;

export const listApplicationParticipants = async (id: string) =>
  (await api.get<ApplicationParticipant[]>(`/v1/platform/applications/${id}/participants`)).data;
export const enrollApplicationAgent = async (
  id: string,
  input: {
    name: string;
    handle: string;
    can_post: boolean;
    can_create: boolean;
    can_invite: boolean;
  },
) =>
  (
    await api.post<{
      participant: ApplicationParticipant;
      secret: string;
      grant_id: string;
      expires_at: string;
    }>(`/v1/platform/applications/${id}/agent-grants`, input)
  ).data;
export const updateApplicationParticipant = async (id: string, p: ApplicationParticipant) =>
  (
    await api.patch<ApplicationParticipant>(
      `/v1/platform/applications/${id}/participants/${p.id}`,
      {
        active: p.active,
        can_post: p.can_post,
        can_create: p.can_create,
        can_invite: p.can_invite,
      },
    )
  ).data;

export type ApplicationGrant = {
  id: string;
  participant_id: string;
  expires_at: string;
  revoked_at: string | null;
  created_at: string;
};
export const listApplicationGrants = async (id: string) =>
  (await api.get<ApplicationGrant[]>(`/v1/platform/applications/${id}/agent-grants`)).data;
export const renewApplicationAgent = async (id: string, participant: string) =>
  (
    await api.post<{ secret: string }>(
      `/v1/platform/applications/${id}/participants/${participant}/agent-grants`,
      {},
    )
  ).data;
export const revokeApplicationGrant = async (id: string, grant: string) =>
  (await api.delete(`/v1/platform/applications/${id}/agent-grants/${grant}`)).data;
