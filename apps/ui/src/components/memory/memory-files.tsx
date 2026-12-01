"use client";
import { useMemo } from "react";
import {
  FileWorkspace,
  type WorkspaceFileSource,
  type WorkspaceFile,
} from "@everruns/workspace-ui";
import { api } from "@/lib/api/client";
import { useUiTranslations } from "@/providers/locale-provider";
import { useConfirmation } from "@/components/ui/confirmation-provider";

export function memoryFileSource(memoryId: string, writable: boolean): WorkspaceFileSource {
  const base = `/v1/platform/memories/${encodeURIComponent(memoryId)}/fs`;
  const url = (path: string) =>
    path === "/"
      ? base
      : `${base}/${path.replace(/^\//, "").split("/").map(encodeURIComponent).join("/")}`;
  return {
    key: `memory:${memoryId}`,
    list: async (path) => (await api.get<{ data: WorkspaceFile[] }>(url(path))).data.data,
    read: async (path) => {
      const file = (await api.get<{ content: string; encoding: string }>(url(path))).data;
      if (file.encoding !== "text") throw new Error("Binary file");
      return file;
    },
    writes: writable
      ? {
          save: (path, content, create) =>
            create
              ? api.post(url(path), { content, encoding: "text" })
              : api.put(url(path), { content, encoding: "text" }),
          remove: (path) => api.delete(url(path)),
        }
      : undefined,
  };
}
export function MemoryFiles({ memoryId, writable }: { memoryId: string; writable: boolean }) {
  const t = useUiTranslations();
  const confirm = useConfirmation();
  const source = useMemo(() => memoryFileSource(memoryId, writable), [memoryId, writable]);
  return (
    <FileWorkspace
      source={source}
      t={t}
      confirmDelete={(path) => confirm(`${t("Delete file")}: ${path}?`)}
    />
  );
}
