"use client";

import { useCallback, useMemo } from "react";
import type { PendingImage } from "@/lib/api/images";
import { createPendingImage, cleanupPendingImages, validateImageFile } from "@/lib/api/images";
import { useAttachmentQueue } from "./use-attachment-queue";

interface UseImageAttachmentsOptions {
  sessionId?: string;
  maxImages?: number;
}

const validateImage = (file: File): string | null => {
  const result = validateImageFile(file);
  return result.valid ? null : `${file.name}: ${result.error}`;
};

const getImageId = (img: PendingImage) => img.tempId;
const startImageUpload = (img: PendingImage) => img.uploadPromise;
const isImageSettled = (img: PendingImage) => img.status === "uploaded" || img.status === "error";
const isImageUploading = (img: PendingImage) => img.status === "uploading";
const matchPasteImage = (item: DataTransferItem) => item.type.startsWith("image/");
const matchDropImage = (file: File) => file.type.startsWith("image/");

const onImageSuccess = (img: PendingImage, result: { id: string }): PendingImage => ({
  ...img,
  status: "uploaded" as const,
  imageId: result.id,
  uploadPromise: null,
});

const onImageError = (img: PendingImage, error: string): PendingImage => ({
  ...img,
  status: "error" as const,
  error,
  uploadPromise: null,
});

const revokeImagePreview = (image: PendingImage) => {
  if (image.file && image.previewUrl.startsWith("blob:")) {
    URL.revokeObjectURL(image.previewUrl);
  }
};

/**
 * Hook to manage image attachments for chat input.
 */
export function useImageAttachments(options: UseImageAttachmentsOptions = {}) {
  const { sessionId, maxImages = 10 } = options;

  const createPending = useCallback(
    (file: File) => createPendingImage(file, sessionId),
    [sessionId],
  );

  const queue = useAttachmentQueue({
    maxItems: maxImages,
    kindLabel: "images",
    validate: validateImage,
    getId: getImageId,
    createPending,
    startUpload: startImageUpload,
    onSuccess: onImageSuccess,
    onError: onImageError,
    isSettled: isImageSettled,
    isUploading: isImageUploading,
    onRemoveItem: revokeImagePreview,
    cleanupAll: cleanupPendingImages,
    matchPasteItem: matchPasteImage,
    matchDropFile: matchDropImage,
  });

  const uploadedImageIds = useMemo(
    () =>
      queue.items
        .filter((img) => img.status === "uploaded" && img.imageId)
        .map((img) => ({ imageId: img.imageId!, filename: img.filename })),
    [queue.items],
  );

  return {
    pendingImages: queue.items,
    allUploaded: queue.allUploaded,
    uploadedImageIds,
    addFiles: queue.addFiles,
    removeImage: queue.removeItem,
    clearImages: queue.clearItems,
    handlePaste: queue.handlePaste,
    handleDragOver: queue.handleDragOver,
    handleDrop: queue.handleDrop,
    hasImages: queue.hasItems,
    isUploading: queue.isUploading,
  };
}
