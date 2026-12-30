"use client";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  listPermissionGrants,
  revokePermissionGrant,
  type GrantFilter,
} from "@/lib/api/permissions";
import { useOrg } from "@/providers/org-provider";

const KEY = ["permission-grants"] as const;

export function usePermissionGrants(filter: GrantFilter) {
  const { currentOrg } = useOrg();
  return useQuery({
    queryKey: [...KEY, currentOrg?.public_id, filter.agentId ?? null, filter.mine ?? false],
    queryFn: () => listPermissionGrants(filter),
    enabled: !!currentOrg,
  });
}

export function useRevokePermissionGrant() {
  const client = useQueryClient();
  return useMutation({
    mutationFn: revokePermissionGrant,
    onSuccess: () => client.invalidateQueries({ queryKey: KEY }),
  });
}
