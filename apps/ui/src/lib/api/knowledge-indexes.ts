// Knowledge Index API

import { api } from "./client";
import type { KnowledgeIndex, ListKnowledgeIndexesParams, ListResponse } from "./types";

function knowledgeIndexQuery(params: ListKnowledgeIndexesParams = {}): string {
  const query = new URLSearchParams();
  if (params.includeArchived) {
    query.set("include_archived", "true");
  }
  const search = params.search?.trim();
  if (search) {
    query.set("search", search);
  }
  const suffix = query.toString();
  return suffix ? `/v1/platform/knowledge-indexes?${suffix}` : "/v1/platform/knowledge-indexes";
}

export async function listKnowledgeIndexes(
  params: ListKnowledgeIndexesParams = {},
): Promise<KnowledgeIndex[]> {
  const response = await api.get<ListResponse<KnowledgeIndex>>(knowledgeIndexQuery(params));
  return response.data.data;
}
