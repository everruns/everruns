// Capability hooks
//
// Note: Agent-specific capabilities are now part of the agent resource.
// Use useAgent() to get an agent with its capabilities included.
"use client";

import { useMutation, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import {
  createDeclarativeCapability,
  deleteDeclarativeCapability,
  getCapability,
  getDeclarativeCapability,
  listCapabilities,
  listDeclarativeCapabilities,
  listGuardrailExamples,
  updateDeclarativeCapability,
} from "@/lib/api/capabilities";
import type {
  CapabilityId,
  CreateDeclarativeCapabilityRequest,
  UpdateDeclarativeCapabilityRequest,
} from "@/lib/api/types";
import { queryKeys } from "@/lib/query-keys";
import { useOrg } from "@/providers/org-provider";
import { useOrgScopedQuery } from "./create-crud-hooks";
import { useResourceOrgFallback } from "./use-resource-org-fallback";

function invalidateCapabilityQueries(queryClient: QueryClient) {
  queryClient.invalidateQueries({ queryKey: queryKeys.capabilities.all });
  queryClient.invalidateQueries({ queryKey: queryKeys.declarativeCapabilities.all });
}

export function useCapabilities(options: { enabled?: boolean; includeRetired?: boolean } = {}) {
  const { currentOrg, isLoading: orgLoading } = useOrg();
  const org = currentOrg?.public_id;
  const includeRetired = options.includeRetired ?? false;

  const query = useQuery({
    queryKey: ["capabilities", org, includeRetired],
    queryFn: () => listCapabilities(includeRetired, org),
    enabled: !!org && (options.enabled ?? true),
  });

  // Include org loading state so pages show skeleton while org initializes
  return {
    ...query,
    isLoading: orgLoading || query.isLoading,
  };
}

export function useCapability(capabilityId: CapabilityId | undefined) {
  const query = useOrgScopedQuery({
    queryKey: ["capability", capabilityId],
    queryFn: () => getCapability(capabilityId!),
    enabled: !!capabilityId,
  });

  const fallback = useResourceOrgFallback({
    resourceId: capabilityId,
    error: query.error,
    isLoading: query.isLoading,
  });

  return {
    ...query,
    isLoading: query.isLoading || fallback.isCheckingOtherOrgs,
  };
}

export function useGuardrailExamples(options: { enabled?: boolean } = {}) {
  return useOrgScopedQuery({
    queryKey: queryKeys.capabilities.guardrailExamples(),
    queryFn: () => listGuardrailExamples(),
    enabled: options.enabled ?? true,
  });
}

export function useDeclarativeCapabilities(options: { enabled?: boolean } = {}) {
  return useOrgScopedQuery({
    queryKey: queryKeys.declarativeCapabilities.list(),
    queryFn: () => listDeclarativeCapabilities(),
    enabled: options.enabled ?? true,
  });
}

export function useDeclarativeCapability(id: string | undefined) {
  const query = useOrgScopedQuery({
    queryKey: queryKeys.declarativeCapabilities.detail(id ?? ""),
    queryFn: () => getDeclarativeCapability(id!),
    enabled: !!id,
  });

  const fallback = useResourceOrgFallback({
    resourceId: id,
    error: query.error,
    isLoading: query.isLoading,
  });

  return {
    ...query,
    isLoading: query.isLoading || fallback.isCheckingOtherOrgs,
  };
}

export function useCreateDeclarativeCapability() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (request: CreateDeclarativeCapabilityRequest) =>
      createDeclarativeCapability(request),
    onSuccess: () => invalidateCapabilityQueries(queryClient),
  });
}

export function useUpdateDeclarativeCapability() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({ id, request }: { id: string; request: UpdateDeclarativeCapabilityRequest }) =>
      updateDeclarativeCapability(id, request),
    onSuccess: () => invalidateCapabilityQueries(queryClient),
  });
}

export function useDeleteDeclarativeCapability() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (id: string) => deleteDeclarativeCapability(id),
    onSuccess: () => invalidateCapabilityQueries(queryClient),
  });
}
