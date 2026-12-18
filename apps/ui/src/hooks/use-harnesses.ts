// Harness hooks: read-only presets addressed by name.
"use client";

import { getHarness, listHarnesses } from "@/lib/api/harnesses";
import { queryKeys } from "@/lib/query-keys";
import { useOrgScopedQuery } from "./create-crud-hooks";

/** The harness presets (Base, Conversation, Worker, Coding). */
export function useHarnesses() {
  return useOrgScopedQuery({
    queryKey: queryKeys.harnesses.list(),
    queryFn: listHarnesses,
    staleTime: 5 * 60_000,
  });
}

/** One harness preset by name. */
export function useHarness(name: string | undefined) {
  return useOrgScopedQuery({
    queryKey: queryKeys.harnesses.detail(name ?? ""),
    queryFn: () => getHarness(name!),
    enabled: !!name,
    staleTime: 5 * 60_000,
  });
}
