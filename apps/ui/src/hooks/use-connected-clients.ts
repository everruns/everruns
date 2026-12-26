"use client";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  createOrgIdentityProvider,
  getConnectedClients,
  getOrgIdentityProviders,
  removeOrgIdentityProvider,
  type CreateOrgIdentityProvider,
  getOrgAiClients,
  revokeConnectedClient,
  setOrgAiClientMode,
  setOrgAiClientRule,
  updateConnectedClient,
  type UpdateConnectedClient,
} from "@/lib/api/connected-clients";
import type { OrgAiClientMode, OrgAiClientRule } from "@/lib/api/types";
import { queryKeys } from "@/lib/query-keys";
import { useOrg } from "@/providers/org-provider";

export function useConnectedClients() {
  return useQuery({
    queryKey: queryKeys.connectedClients.list(),
    queryFn: async () => (await getConnectedClients()).data,
    staleTime: 30000,
  });
}

export function useRevokeConnectedClient() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (grantId: string) => revokeConnectedClient(grantId),
    onSuccess: () => {
      queryClient.invalidateQueries({
        queryKey: queryKeys.connectedClients.all,
      });
    },
  });
}

export function useUpdateConnectedClient() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ grantId, input }: { grantId: string; input: UpdateConnectedClient }) =>
      updateConnectedClient(grantId, input),
    onSuccess: () => {
      queryClient.invalidateQueries({
        queryKey: queryKeys.connectedClients.all,
      });
    },
  });
}

export function useOrgAiClients() {
  const { currentOrg } = useOrg();
  return useQuery({
    queryKey: queryKeys.connectedClients.org(currentOrg?.public_id),
    enabled: !!currentOrg,
    queryFn: () => getOrgAiClients(currentOrg!.public_id),
    staleTime: 30000,
  });
}

export function useSetOrgAiClientMode() {
  const { currentOrg } = useOrg();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (mode: OrgAiClientMode) => setOrgAiClientMode(currentOrg!.public_id, mode),
    onSuccess: () => {
      queryClient.invalidateQueries({
        queryKey: queryKeys.connectedClients.all,
      });
    },
  });
}

export function useSetOrgAiClientRule() {
  const { currentOrg } = useOrg();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (input: { client_id: string; user_id?: string | null; rule: OrgAiClientRule }) =>
      setOrgAiClientRule(currentOrg!.public_id, input),
    onSuccess: () => {
      queryClient.invalidateQueries({
        queryKey: queryKeys.connectedClients.all,
      });
    },
  });
}

export function useOrgIdentityProviders() {
  const { currentOrg } = useOrg();
  return useQuery({
    queryKey: queryKeys.connectedClients.identityProviders(currentOrg?.public_id),
    enabled: !!currentOrg,
    queryFn: async () => (await getOrgIdentityProviders(currentOrg!.public_id)).data,
    staleTime: 30000,
  });
}

export function useCreateOrgIdentityProvider() {
  const { currentOrg } = useOrg();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (input: CreateOrgIdentityProvider) =>
      createOrgIdentityProvider(currentOrg!.public_id, input),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.connectedClients.all });
    },
  });
}

export function useRemoveOrgIdentityProvider() {
  const { currentOrg } = useOrg();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => removeOrgIdentityProvider(currentOrg!.public_id, id),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.connectedClients.all });
    },
  });
}
