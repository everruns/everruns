"use client";

import { useState, useCallback, useEffect } from "react";

export interface UseAttachmentQueueConfig<TItem, TUploadResult> {
  maxItems: number;
  kindLabel: string;
  validate: (file: File) => string | null;
  getId: (item: TItem) => string;
  createPending: (file: File) => TItem;
  startUpload: (item: TItem) => Promise<TUploadResult> | null;
  onSuccess: (item: TItem, result: TUploadResult) => TItem;
  onError: (item: TItem, errorMessage: string) => TItem;
  isSettled: (item: TItem) => boolean;
  isUploading: (item: TItem) => boolean;
  onRemoveItem?: (item: TItem) => void;
  cleanupAll?: (items: TItem[]) => void;
  matchPasteItem: (item: DataTransferItem) => boolean;
  matchDropFile: (file: File) => boolean;
  sequentialUpload?: boolean;
}

/**
 * Shared attachment upload queue for chat input (images and model-input files).
 * Handles validation, slot caps, upload state transitions, paste/drop, and cleanup.
 */
export function useAttachmentQueue<TItem, TUploadResult>(
  config: UseAttachmentQueueConfig<TItem, TUploadResult>,
) {
  const {
    maxItems,
    kindLabel,
    validate,
    getId,
    createPending,
    startUpload,
    onSuccess,
    onError,
    isSettled,
    isUploading: isItemUploading,
    onRemoveItem,
    cleanupAll,
    matchPasteItem,
    matchDropFile,
    sequentialUpload = false,
  } = config;

  const [items, setItems] = useState<TItem[]>([]);

  const allUploaded = items.every(isSettled);
  const isUploading = items.some(isItemUploading);

  useEffect(() => {
    return () => {
      cleanupAll?.(items);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const addFiles = useCallback(
    async (files: File[]) => {
      const validFiles: File[] = [];
      const errors: string[] = [];

      for (const file of files) {
        const error = validate(file);
        if (!error) {
          validFiles.push(file);
        } else {
          errors.push(error);
        }
      }

      const remainingSlots = maxItems - items.length;
      const filesToAdd = validFiles.slice(0, remainingSlots);

      if (filesToAdd.length < validFiles.length) {
        errors.push(`Only ${maxItems} ${kindLabel} allowed. Some ${kindLabel} were not added.`);
      }

      if (errors.length > 0) {
        console.warn(`${kindLabel} validation errors:`, errors);
      }

      if (filesToAdd.length === 0) return;

      const newItems = filesToAdd.map(createPending);
      setItems((prev) => [...prev, ...newItems]);

      const runOne = async (pending: TItem) => {
        const promise = startUpload(pending);
        if (!promise) return;
        const targetId = getId(pending);
        try {
          const result = await promise;
          setItems((prev) =>
            prev.map((item) => (getId(item) === targetId ? onSuccess(item, result) : item)),
          );
        } catch (error) {
          const message = error instanceof Error ? error.message : "Upload failed";
          setItems((prev) =>
            prev.map((item) => (getId(item) === targetId ? onError(item, message) : item)),
          );
        }
      };

      if (sequentialUpload) {
        for (const pending of newItems) {
          await runOne(pending);
        }
      } else {
        for (const pending of newItems) {
          void runOne(pending);
        }
      }
    },
    [
      items.length,
      maxItems,
      kindLabel,
      validate,
      createPending,
      startUpload,
      getId,
      onSuccess,
      onError,
      sequentialUpload,
    ],
  );

  const removeItem = useCallback(
    (id: string) => {
      setItems((prev) => {
        const target = prev.find((item) => getId(item) === id);
        if (target) onRemoveItem?.(target);
        return prev.filter((item) => getId(item) !== id);
      });
    },
    [getId, onRemoveItem],
  );

  const clearItems = useCallback(() => {
    cleanupAll?.(items);
    setItems([]);
  }, [cleanupAll, items]);

  const handlePaste = useCallback(
    (event: React.ClipboardEvent | ClipboardEvent) => {
      const clipboardItems = event.clipboardData?.items;
      if (!clipboardItems) return;

      const matched: File[] = [];
      for (const item of Array.from(clipboardItems)) {
        if (matchPasteItem(item)) {
          const file = item.getAsFile();
          if (file) matched.push(file);
        }
      }

      if (matched.length > 0) {
        event.preventDefault();
        void addFiles(matched);
      }
    },
    [matchPasteItem, addFiles],
  );

  const handleDragOver = useCallback((event: React.DragEvent) => {
    event.preventDefault();
    event.stopPropagation();
  }, []);

  const handleDrop = useCallback(
    (event: React.DragEvent) => {
      event.preventDefault();
      event.stopPropagation();

      const files = event.dataTransfer?.files;
      if (!files || files.length === 0) return;

      const matched = Array.from(files).filter(matchDropFile);
      if (matched.length > 0) {
        void addFiles(matched);
      }
    },
    [matchDropFile, addFiles],
  );

  return {
    items,
    allUploaded,
    isUploading,
    hasItems: items.length > 0,
    addFiles,
    removeItem,
    clearItems,
    handlePaste,
    handleDragOver,
    handleDrop,
  };
}
