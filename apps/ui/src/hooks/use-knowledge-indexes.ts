"use client";

import { listKnowledgeIndexes } from "@/lib/api/knowledge-indexes";
import type { ListKnowledgeIndexesParams } from "@/lib/api/types";
import { queryKeys } from "@/lib/query-keys";
import { useOrgScopedQuery } from "./create-crud-hooks";

export function useKnowledgeIndexes(
  options: ListKnowledgeIndexesParams & { enabled?: boolean } = {},
) {
  const includeArchived = options.includeArchived ?? false;
  const search = options.search?.trim() ?? "";

  return useOrgScopedQuery({
    queryKey: queryKeys.knowledgeIndexes.list(includeArchived, search),
    queryFn: () => listKnowledgeIndexes({ includeArchived, search }),
    enabled: options.enabled ?? true,
    refetchInterval: (query) =>
      query.state.data?.some(
        (index) => index.sync_status === "pending" || index.sync_status === "syncing",
      )
        ? 2000
        : false,
  });
}
