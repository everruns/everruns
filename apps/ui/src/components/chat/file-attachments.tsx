"use client";
import { AttachmentList } from "@everruns/workspace-ui";
import { useUiTranslations } from "@/providers/locale-provider";
import type { PendingFile } from "@/lib/api/files";
export function FileAttachments({
  files,
  onRemove,
}: {
  files: PendingFile[];
  onRemove: (id: string) => void;
}) {
  const ui = useUiTranslations();
  return (
    <AttachmentList
      attachments={files.map((f) => ({
        id: f.id,
        name: f.file.name,
        size: f.file.size,
        status: f.status === "ready" ? "uploaded" : f.status,
        error: f.error,
      }))}
      onRemove={onRemove}
      labels={{
        remove: (name) => ui("Remove {value0}", { value0: name }),
        error: ui("Upload failed"),
        uploading: ui("Uploading…"),
      }}
    />
  );
}
