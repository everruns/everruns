// Skills registry API functions
// Org is sent via everruns_org cookie (set by OrgProvider via /v1/platform/users/me/switch-org)

import { api, throwApiError } from "./client";
import { createCrudApi } from "./crud";
import { withOrgHeader } from "./active-org";
import type {
  CreateSkillRequest,
  Skill,
  SkillContent,
  SkillUsageMap,
  UpdateSkillRequest,
} from "./types";

export const skillsCrudApi = createCrudApi<Skill, CreateSkillRequest, UpdateSkillRequest>(
  "/v1/platform/skills",
);

export const createSkill = skillsCrudApi.create;
export const updateSkill = skillsCrudApi.update;

export async function getSkillContent(skillId: string): Promise<SkillContent> {
  const response = await api.get<SkillContent>(`/v1/platform/skills/${skillId}/content`);
  return response.data;
}

export async function getSkillsUsage(): Promise<SkillUsageMap> {
  const response = await api.get<SkillUsageMap>("/v1/platform/skills/usage");
  return response.data;
}

export async function uploadSkillArchive(file: File): Promise<Skill> {
  const formData = new FormData();
  formData.append("file", file);

  // Raw fetch needed for FormData (no Content-Type header — browser sets multipart boundary)
  const response = await fetch("/api/v1/platform/skills/upload", {
    method: "POST",
    credentials: "include",
    headers: withOrgHeader(),
    body: formData,
  });

  if (!response.ok) {
    await throwApiError(response);
  }

  return response.json();
}
