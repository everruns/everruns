"use client";

import { useMutation, useQueries, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  archiveRoleSet,
  assignRole,
  createRoleSet,
  listHeldRoles,
  listRoleHolders,
  listRoleSets,
  removeRole,
  updateRoleSet,
  type RoleHolders,
  type RoleSetInput,
} from "@/lib/api/roles";
import { useOrg } from "@/providers/org-provider";

const KEY = ["role-sets"] as const;

export function useRoleSets(options: { enabled?: boolean } = {}) {
  const { currentOrg } = useOrg();
  return useQuery({
    queryKey: [...KEY, "list", currentOrg?.public_id],
    queryFn: listRoleSets,
    enabled: !!currentOrg && options.enabled !== false,
    staleTime: 30000,
  });
}

export function useRoleHolders(setId: string | undefined) {
  const { currentOrg } = useOrg();
  return useQuery({
    queryKey: [...KEY, "holders", setId, currentOrg?.public_id],
    queryFn: () => listRoleHolders(setId!),
    enabled: !!currentOrg && !!setId,
  });
}

/** Assigned holders of every set, keyed by set id, for the Actors list's role chips. */
export function useAllRoleHolders(setIds: string[]) {
  const { currentOrg } = useOrg();
  const results = useQueries({
    queries: setIds.map((id) => ({
      queryKey: [...KEY, "holders", id, currentOrg?.public_id],
      queryFn: () => listRoleHolders(id),
      enabled: !!currentOrg,
    })),
  });
  const bySet = new Map<string, RoleHolders[]>();
  setIds.forEach((id, i) => {
    const data = results[i]?.data;
    if (data) bySet.set(id, data);
  });
  return bySet;
}

export function useHeldRoles(holder: string | undefined) {
  const { currentOrg } = useOrg();
  return useQuery({
    queryKey: [...KEY, "held", holder, currentOrg?.public_id],
    queryFn: () => listHeldRoles(holder!),
    enabled: !!currentOrg && !!holder,
  });
}

export function useRoleSetMutations() {
  const client = useQueryClient();
  const refresh = () => client.invalidateQueries({ queryKey: KEY });
  return {
    create: useMutation({
      mutationFn: (input: RoleSetInput) => createRoleSet(input),
      onSuccess: refresh,
    }),
    update: useMutation({
      mutationFn: ({ id, input }: { id: string; input: RoleSetInput }) => updateRoleSet(id, input),
      onSuccess: refresh,
    }),
    archive: useMutation({ mutationFn: (id: string) => archiveRoleSet(id), onSuccess: refresh }),
    assign: useMutation({
      mutationFn: ({ id, role, holder }: { id: string; role: string; holder: string }) =>
        assignRole(id, role, holder),
      onSuccess: refresh,
    }),
    remove: useMutation({
      mutationFn: ({ id, role, holder }: { id: string; role: string; holder: string }) =>
        removeRole(id, role, holder),
      onSuccess: refresh,
    }),
  };
}
