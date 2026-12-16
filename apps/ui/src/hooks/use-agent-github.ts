"use client";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  chooseAgentEverrunsApp,
  connectAgentGitHub,
  disconnectAgentGitHub,
  getAgentGitHub,
  listGitHubRepositories,
  setAgentGitHubAsHelper,
  type AgentGitHubAsHelper,
  type AgentGitHubConnectResponse,
} from "@/lib/api/agent-github";
import { navigateTo } from "@/lib/browser-navigation";
import { queryKeys } from "@/lib/query-keys";

export function useAgentGitHub(agentId: string, enabled = true) {
  return useQuery({
    queryKey: queryKeys.agentGithub.status(agentId),
    queryFn: () => getAgentGitHub(agentId),
    enabled,
  });
}

export function useGitHubRepositories(
  identityId: string | null | undefined,
  enabled = true,
) {
  return useQuery({
    queryKey: queryKeys.agentGithub.repositories(identityId ?? ""),
    queryFn: () => listGitHubRepositories(identityId as string),
    enabled: enabled && !!identityId,
  });
}

/// Sends the browser to GitHub: a top-level form POST of the App manifest when
/// the App must be created, otherwise a plain redirect to the install page.
export function redirectToGitHub(response: AgentGitHubConnectResponse) {
  if (response.kind === "install") {
    navigateTo(response.url);
    return;
  }
  const form = document.createElement("form");
  form.method = "post";
  form.action = response.action;
  form.style.display = "none";
  const input = document.createElement("input");
  input.type = "hidden";
  input.name = "manifest";
  input.value = response.manifest;
  form.appendChild(input);
  document.body.appendChild(form);
  form.submit();
}

export function useConnectAgentGitHub(agentId: string, returnTo?: string) {
  return useMutation({
    // `ownerOrg` names the GitHub organization that should own the App. A private App can
    // only be installed on its owner, so an org's repositories need the App created there.
    mutationFn: (ownerOrg?: string) =>
      connectAgentGitHub(agentId, {
        return_to: returnTo ?? `/agents/${agentId}?tab=integrations`,
        ...(ownerOrg ? { owner_org: ownerOrg } : {}),
      }),
    onSuccess: redirectToGitHub,
  });
}

export function useDisconnectAgentGitHub(agentId: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (identityId: string) => disconnectAgentGitHub(identityId),
    onSuccess: () =>
      queryClient.invalidateQueries({
        queryKey: queryKeys.agentGithub.status(agentId),
      }),
  });
}

/** Make the agent act as the shared Everruns App through one of the org's links. */
export function useSetAgentGitHubAsHelper(agentId: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (asHelper: AgentGitHubAsHelper) =>
      setAgentGitHubAsHelper(agentId, asHelper),
    onSuccess: (status) =>
      queryClient.setQueryData(queryKeys.agentGithub.status(agentId), status),
  });
}

export function useChooseAgentEverrunsApp(agentId: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (connectionId: string) =>
      chooseAgentEverrunsApp(agentId, connectionId),
    onSuccess: (status) =>
      queryClient.setQueryData(queryKeys.agentGithub.status(agentId), status),
  });
}
