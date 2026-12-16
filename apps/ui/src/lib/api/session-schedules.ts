// Session Schedules API functions
// Org is sent via everruns_org cookie (set by OrgProvider via /v1/platform/users/me/switch-org)

import { api } from "./client";
import type { SessionSchedule, UpdateSessionScheduleRequest } from "./types";

/** List all schedules for a session */
export async function listSessionSchedules(sessionId: string): Promise<SessionSchedule[]> {
  const response = await api.get<SessionSchedule[]>(`/v1/platform/sessions/${sessionId}/schedules`);
  return response.data;
}

/** Update a schedule (enable/disable) */
export async function updateSessionSchedule(
  sessionId: string,
  scheduleId: string,
  request: UpdateSessionScheduleRequest,
): Promise<SessionSchedule> {
  const response = await api.patch<SessionSchedule>(
    `/v1/platform/sessions/${sessionId}/schedules/${scheduleId}`,
    request,
  );
  return response.data;
}
