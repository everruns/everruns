"use client";

import { useUiTranslations } from "@/providers/locale-provider";
import { AttachmentList } from "@everruns/workspace-ui";
import { useState } from "react";
import { ImageIcon, Download } from "lucide-react";
import type { PendingImage } from "@/lib/api/images";
import { isImageFilePart, type ContentPart } from "@/lib/api/types";
import { getThumbnailUrl, getImageUrl } from "@/lib/api/images";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";

export function ImageAttachments({
  images,
  onRemove,
}: {
  images: PendingImage[];
  onRemove: (id: string) => void;
}) {
  const ui = useUiTranslations();
  return (
    <AttachmentList
      attachments={images.map((image) => ({
        id: image.tempId,
        name: image.filename,
        status: image.status,
        error: image.error,
        previewUrl: image.imageId ? getThumbnailUrl(image.imageId) : image.previewUrl,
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

/**
 * Component to display image content in a message (for viewing uploaded images)
 */
interface MessageImageProps {
  imageId: string;
  filename?: string;
}

export function MessageImage({ imageId, filename }: MessageImageProps) {
  const ui = useUiTranslations();
  const [isOpen, setIsOpen] = useState(false);
  const thumbnailUrl = getThumbnailUrl(imageId);
  const fullImageUrl = getImageUrl(imageId);

  const handleDownload = () => {
    const link = document.createElement("a");
    link.href = fullImageUrl;
    link.download = filename || `image-${imageId}`;
    document.body.appendChild(link);
    link.click();
    document.body.removeChild(link);
  };

  return (
    <>
      <div className="inline-block">
        <button type="button" onClick={() => setIsOpen(true)} className="block cursor-pointer">
          {/* eslint-disable-next-line @next/next/no-img-element */}
          <img
            src={thumbnailUrl}
            alt={filename || "Image"}
            className="max-h-[200px] max-w-[200px] border border-border/70 shadow-[inset_0_1px_0_hsl(var(--background)/0.92)] transition-opacity hover:opacity-90"
            title={filename || ui("Click to view full size")}
          />
        </button>
        {filename && (
          <span className="mt-1 block max-w-[200px] truncate text-xs text-muted-foreground">
            {filename}
          </span>
        )}
      </div>

      <Dialog open={isOpen} onOpenChange={setIsOpen}>
        <DialogContent className="max-w-4xl max-h-[90vh] p-0 overflow-hidden">
          <DialogTitle className="sr-only">{filename || ui("Image preview")}</DialogTitle>
          <div className="relative flex flex-col">
            {/* Image container */}
            <div className="flex-1 overflow-auto p-4 flex items-center justify-center bg-muted/30">
              {/* eslint-disable-next-line @next/next/no-img-element */}
              <img
                src={fullImageUrl}
                alt={filename || "Image"}
                className="max-w-full max-h-[70vh] object-contain rounded"
              />
            </div>
            {/* Footer with filename and download */}
            <div className="flex items-center justify-between p-3 border-t bg-background">
              <span className="text-sm text-muted-foreground truncate max-w-[60%]">
                {filename || ui("Image")}
              </span>
              <Button
                variant="outline"
                size="sm"
                onClick={handleDownload}
                className="flex items-center gap-2"
              >
                <Download className="w-4 h-4" />
                {ui("Download")}
              </Button>
            </div>
          </div>
        </DialogContent>
      </Dialog>
    </>
  );
}

/**
 * Placeholder for image that failed to load
 */
export function ImagePlaceholder({ filename }: { filename?: string }) {
  return (
    <div className="inline-flex h-20 w-20 flex-col items-center justify-center border border-border/70 bg-card shadow-[inset_0_1px_0_hsl(var(--background)/0.92)]">
      <ImageIcon className="h-6 w-6 text-muted-foreground" />
      {filename && (
        <span className="mt-1 max-w-[70px] truncate text-[10px] text-muted-foreground">
          {filename}
        </span>
      )}
    </div>
  );
}

/** The image files in a message's content, for `MessageImage`. */
export function getMessageImages(
  content: ContentPart[],
): Array<{ image_id: string; filename?: string }> {
  return content.filter(isImageFilePart).map((part) => ({
    image_id: part.image_id,
    filename: part.filename,
  }));
}
