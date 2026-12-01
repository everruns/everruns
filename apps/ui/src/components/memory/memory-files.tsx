"use client";

// Reuse the same authorized file browser and document viewer as Knowledge and
// session files. Memory entries remain typed notes; documents are evidence files.
import { useMemo, useState } from "react";
import { FileBrowser, FileViewer } from "@/components/files";
import type { FileSource } from "@/components/files";
import { api } from "@/lib/api/client";
import type { FileInfo, SessionFile } from "@/lib/api/types";

type MemoryFile = {
  path: string;
  is_directory?: boolean;
  size_bytes: number;
  created_at: string;
  updated_at: string;
  content?: string;
  encoding?: "text" | "base64";
};
export function memoryFileSource(id: string): FileSource {
  const base = `/v1/platform/memories/${encodeURIComponent(id)}/fs`;
  const encoded = (path: string) =>
    path.split("/").filter(Boolean).map(encodeURIComponent).join("/");
  const info = (file: MemoryFile): FileInfo => ({
    id: file.path,
    session_id: id,
    path: file.path,
    name: file.path.split("/").at(-1) ?? file.path,
    filename: file.path.split("/").at(-1) ?? file.path,
    content_type: "",
    metadata: {},
    is_directory: !!file.is_directory,
    is_readonly: true,
    size_bytes: file.size_bytes,
    created_at: file.created_at,
    updated_at: file.updated_at,
  });
  return {
    key: `memory:${id}`,
    root: "/",
    async list(path) {
      const response = await api.get<{ data: MemoryFile[] }>(
        path === "/" ? base : `${base}/${encoded(path)}`,
      );
      return response.data.data.map(info);
    },
    async read(path): Promise<SessionFile> {
      const response = await api.get<MemoryFile>(`${base}/${encoded(path)}`);
      return {
        ...info(response.data),
        content: response.data.content,
        encoding: response.data.encoding ?? "text",
      };
    },
    downloadUrl: (path) => `/api${base}/_/download/${encoded(path)}`,
  };
}
export function MemoryFiles({ memoryId }: { memoryId: string }) {
  const source = useMemo(() => memoryFileSource(memoryId), [memoryId]);
  const [selected, setSelected] = useState<FileInfo | null>(null);
  return (
    <div className="grid h-[65vh] min-h-96 gap-4 md:grid-cols-[18rem_1fr]">
      <FileBrowser source={source} onFileSelect={setSelected} selectedPath={selected?.path} />
      {selected && <FileViewer key={selected.path} source={source} file={selected} />}
    </div>
  );
}
