"use client";

import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useMemo } from "react";
import { useOrg } from "@/providers/org-provider";
import { useUserPreference } from "@/hooks/use-user-preferences";
import {
  getUserPreference,
  setUserPreference,
  type UserPreference,
} from "@/lib/api/user-preferences";
import { queryKeys } from "@/lib/query-keys";
import { addWarningDismissal, parseWarningDismissals } from "@/lib/warning-dismissals";

export function useWarningDismissals() {
  const { currentOrg } = useOrg();
  const preferenceKey = `ui.warning-dismissals.${currentOrg?.public_id ?? "none"}`;
  const preference = useUserPreference(preferenceKey, !!currentOrg);
  const client = useQueryClient();
  const mutation = useMutation({
    // Serialize rows sharing this preference, including different mounted
    // lists, and read the cache at execution so rapid dismissals compose.
    scope: { id: preferenceKey },
    mutationFn: async ({
      key,
      warningKey,
      restore,
    }: {
      key: string;
      warningKey: string;
      restore: boolean;
    }) => {
      const queryKey = queryKeys.userPreferences.detail(key);
      const current = await client.fetchQuery({
        queryKey,
        queryFn: () => getUserPreference(key),
        staleTime: 0,
      });
      const saved = parseWarningDismissals(current?.value);
      const value = restore
        ? saved.filter((entry) => entry !== warningKey)
        : addWarningDismissal(saved, warningKey);
      return setUserPreference(key, value);
    },
    onSuccess: (saved: UserPreference) => {
      // Use the response's key, even if the person switched organizations.
      client.setQueryData(queryKeys.userPreferences.detail(saved.key), saved);
      void client.invalidateQueries({ queryKey: queryKeys.userPreferences.list(), exact: true });
    },
  });

  const keys = useMemo(
    () =>
      new Set(
        preference.isError || preference.data?.key !== preferenceKey
          ? []
          : parseWarningDismissals(preference.data?.value),
      ),
    [preference.data?.value, preference.data?.key, preferenceKey, preference.isError],
  );

  return {
    keys,
    isLoading: !currentOrg || preference.isLoading || preference.isPlaceholderData,
    isSaving: mutation.isPending,
    error: mutation.error,
    dismiss: (warningKey: string) =>
      mutation.mutateAsync({ key: preferenceKey, warningKey, restore: false }),
    restore: (warningKey: string) =>
      mutation.mutateAsync({ key: preferenceKey, warningKey, restore: true }),
  };
}
