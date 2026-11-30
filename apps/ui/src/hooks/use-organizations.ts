"use client";

import { useQuery, useMutation, useQueryClient } from "@tanstack/react-query";
import {
  createOrganization,
  getOrgEgressAllowlist,
  getOrganization,
  setOrgEgressAllowlist,
  updateOrganization,
} from "@/lib/api/organizations";
import { queryKeys } from "@/lib/query-keys";
import { authKeys } from "@/hooks/use-auth";
import type { UpdateOrganizationRequest } from "@/lib/api/types";
import { useOrg } from "@/providers/org-provider";

export function useOrganization() {
  const { currentOrg, isLoading: orgLoading } = useOrg();
  const org = currentOrg?.public_id;

  const query = useQuery({
    queryKey: queryKeys.organizations.detail(org ?? ""),
    queryFn: () => getOrganization(org!),
    enabled: !!org,
    staleTime: 30000,
  });

  // Include org loading state so pages show skeleton while org initializes
  return {
    ...query,
    isLoading: orgLoading || query.isLoading,
  };
}

export function useCreateOrganization() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: createOrganization,
    onSuccess: async () => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: queryKeys.organizations.all }),
        // Refresh user's org list so the new org appears in the sidebar dropdown.
        // The org list is sourced from the auth user query (["auth", "user"]),
        // not queryKeys.users.me, so we must invalidate authKeys.user().
        // Awaiting ensures the org list is up-to-date before mutateAsync resolves,
        // preventing race conditions where setCurrentOrg runs before the new org
        // appears in the organizations array (which would reset to the old org).
        queryClient.invalidateQueries({ queryKey: authKeys.user() }),
      ]);
    },
  });
}

export function useUpdateOrganization() {
  const queryClient = useQueryClient();
  const { currentOrg } = useOrg();
  const org = currentOrg?.public_id;

  return useMutation({
    mutationFn: (data: UpdateOrganizationRequest) => updateOrganization(org!, data),
    onSuccess: async (organization, data) => {
      if (org) queryClient.setQueryData(queryKeys.organizations.detail(org), organization);
      const refreshes = [queryClient.invalidateQueries({ queryKey: queryKeys.organizations.all })];
      if (org) {
        refreshes.push(
          queryClient.invalidateQueries({
            queryKey: queryKeys.organizations.detail(org),
          }),
        );
        if (
          [
            "default_model_id",
            "chat_model_id",
            "small_model_id",
            "coding_model_id",
            "research_model_id",
            "default_model_request_defaults",
            "small_model_request_defaults",
            "coding_model_request_defaults",
            "research_model_request_defaults",
          ].some((field) => Object.hasOwn(data, field))
        ) {
          refreshes.push(
            queryClient.invalidateQueries({ queryKey: queryKeys.sessions.scoped(org) }),
          );
        }
      }
      // Refresh auth user query so the sidebar org dropdown reflects updates
      refreshes.push(queryClient.invalidateQueries({ queryKey: authKeys.user() }));
      await Promise.all(refreshes);
    },
  });
}

/** The current org's outbound allowlist extension. */
export function useOrgEgressAllowlist() {
  const { currentOrg } = useOrg();
  const org = currentOrg?.public_id;

  return useQuery({
    queryKey: queryKeys.organizations.egressAllowlist(org ?? ""),
    queryFn: () => getOrgEgressAllowlist(org!),
    enabled: !!org,
  });
}

function useOrgEgressAllowlistMutation<T>(
  mutate: (org: string, value: T) => ReturnType<typeof getOrgEgressAllowlist>,
) {
  const queryClient = useQueryClient();
  const { currentOrg } = useOrg();
  const org = currentOrg?.public_id;

  return useMutation({
    mutationFn: (value: T) => mutate(org!, value),
    onSuccess: (allowlist) => {
      if (org) {
        queryClient.setQueryData(queryKeys.organizations.egressAllowlist(org), allowlist);
      }
    },
  });
}

/** Replace the current org's extension patterns. */
export function useSetOrgEgressAllowlist() {
  return useOrgEgressAllowlistMutation<string[]>(setOrgEgressAllowlist);
}
