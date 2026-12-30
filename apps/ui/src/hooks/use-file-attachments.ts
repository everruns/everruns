"use client";

import { useCallback, useMemo } from "react";
import type { PendingFile } from "@/lib/api/files";
import {
  createPendingFile,
  cleanupPendingFiles,
  validateFileUpload,
  uploadFile,
} from "@/lib/api/files";
import { useAttachmentQueue } from "./use-attachment-queue";

interface UseFileAttachmentsOptions {
  sessionId?: string;
  maxFiles?: number;
}

/** PDFs and zips go through file upload; everything else is ignored here. */
export function isAttachmentFile(file: File): boolean {
  const name = file.name.toLowerCase();
  return (
    file.type === "application/pdf" ||
    file.type === "application/zip" ||
    file.type === "application/x-zip-compressed" ||
    name.endsWith(".pdf") ||
    name.endsWith(".zip")
  );
}

const getFileId = (f: PendingFile) => f.id;
const isFileSettled = (f: PendingFile) => f.status === "ready" || f.status === "error";
const isFileUploading = (f: PendingFile) => f.status === "uploading";
const matchPasteFile = (item: DataTransferItem) =>
  item.type === "application/pdf" || item.type === "application/zip";

const onFileSuccess = (
  f: PendingFile,
  result: { id: string; filename?: string | null },
): PendingFile => ({
  ...f,
  status: "ready" as const,
  uploadedFileId: result.id,
  uploadedFilename: result.filename ?? f.file.name,
});

const onFileError = (f: PendingFile, error: string): PendingFile => ({
  ...f,
  status: "error" as const,
  error,
});

/**
 * Hook to manage file (PDF and zip) attachments for chat input.
 */
export function useFileAttachments(options: UseFileAttachmentsOptions = {}) {
  const { sessionId, maxFiles = 5 } = options;

  const startUpload = useCallback(
    (pending: PendingFile) => uploadFile(pending.file, sessionId),
    [sessionId],
  );

  const queue = useAttachmentQueue({
    maxItems: maxFiles,
    kindLabel: "files",
    validate: validateFileUpload,
    getId: getFileId,
    createPending: createPendingFile,
    startUpload,
    onSuccess: onFileSuccess,
    onError: onFileError,
    isSettled: isFileSettled,
    isUploading: isFileUploading,
    cleanupAll: cleanupPendingFiles,
    matchPasteItem: matchPasteFile,
    matchDropFile: isAttachmentFile,
    sequentialUpload: true,
  });

  const uploadedFileIds = useMemo(
    () =>
      queue.items
        .filter((f) => f.status === "ready" && f.uploadedFileId)
        .map((f) => ({
          fileId: f.uploadedFileId!,
          filename: f.uploadedFilename ?? f.file.name,
        })),
    [queue.items],
  );

  return {
    pendingFiles: queue.items,
    allUploaded: queue.allUploaded,
    uploadedFileIds,
    addFiles: queue.addFiles,
    removeFile: queue.removeItem,
    clearFiles: queue.clearItems,
    handlePaste: queue.handlePaste,
    handleDragOver: queue.handleDragOver,
    handleDrop: queue.handleDrop,
    hasFiles: queue.hasItems,
    isUploading: queue.isUploading,
  };
}
