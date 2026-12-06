"use client";

// The console's pending file/image presentation. URLs are resolved by the host;
// this component never turns an opaque resource id into an authorized URL.
import { FileText, Loader2, X, AlertCircle } from "lucide-react";
export interface ComposerAttachment {
  id: string;
  name: string;
  size?: number;
  previewUrl?: string;
  status: "pending" | "uploading" | "uploaded" | "error";
  error?: string;
}
function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
export function AttachmentList({
  attachments,
  onRemove,
  labels,
}: {
  attachments: readonly ComposerAttachment[];
  onRemove: (id: string) => void;
  labels: { remove: (name: string) => string; error: string; uploading: string };
}) {
  if (!attachments.length) return null;
  return (
    <div className="er-attachments">
      {attachments.map((file) => (
        <div
          key={file.id}
          className={file.previewUrl ? "er-attachment er-attachment-image" : "er-attachment"}
        >
          {file.status === "error" ? (
            <AlertCircle aria-hidden="true" />
          ) : file.previewUrl ? (
            // URLs belong to the same authority as the host's data adapter.
            // eslint-disable-next-line @next/next/no-img-element
            <img src={file.previewUrl} alt={file.name} />
          ) : (
            <FileText aria-hidden="true" />
          )}
          <div className="er-attachment-caption">
            <span title={file.name}>{file.name}</span>
            <small>
              {file.status === "error"
                ? (file.error ?? labels.error)
                : file.size !== undefined
                  ? formatSize(file.size)
                  : null}
            </small>
          </div>
          {file.status === "uploading" && (
            <span role="status" aria-label={labels.uploading}>
              <Loader2 className="er-spin" aria-hidden="true" />
            </span>
          )}
          <button
            type="button"
            onClick={() => onRemove(file.id)}
            aria-label={labels.remove(file.name)}
          >
            <X />
          </button>
        </div>
      ))}
    </div>
  );
}
