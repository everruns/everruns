// Harness API: read-only. Harnesses are code presets addressed by name
// (`base`, `conversation`, `worker`, `coding`); there is nothing to create,
// change or delete.

import { api } from "./client";
import type { Harness } from "./types";

interface HarnessList {
  data: Harness[];
}

export async function listHarnesses(): Promise<Harness[]> {
  const response = await api.get<HarnessList>("/v1/platform/harnesses");
  return response.data.data;
}

export async function getHarness(name: string): Promise<Harness> {
  const response = await api.get<Harness>(`/v1/platform/harnesses/${encodeURIComponent(name)}`);
  return response.data;
}
