"use client";

import { RotateCcw, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useWarningDismissals } from "@/hooks/use-warning-dismissals";
import { useUiTranslations } from "@/providers/locale-provider";

export function WarningDismissAction({
  warningKey,
  title,
  showLabel = false,
}: {
  warningKey: string;
  title: string;
  showLabel?: boolean;
}) {
  const ui = useUiTranslations();
  const warnings = useWarningDismissals();
  const dismissed = warnings.keys.has(warningKey);
  const label = dismissed
    ? ui("Restore warning: {title}", { title })
    : ui("Dismiss warning: {title}", { title });
  const Icon = dismissed ? RotateCcw : X;
  return (
    <span className="inline-flex shrink-0 flex-col items-end gap-1">
      <Button
        type="button"
        variant="ghost"
        size={showLabel ? "sm" : "icon"}
        className={showLabel ? undefined : "size-8"}
        aria-label={label}
        title={label}
        disabled={warnings.isLoading || warnings.isSaving}
        onClick={() =>
          void (dismissed ? warnings.restore(warningKey) : warnings.dismiss(warningKey)).catch(
            () => {},
          )
        }
      >
        <Icon className="size-3.5" aria-hidden="true" />
        {showLabel && (dismissed ? ui("Restore warning") : ui("Dismiss warning"))}
      </Button>
      {warnings.error && (
        <span role="alert" className="max-w-32 text-xs text-destructive">
          {ui("Could not save dismissed warnings. Try again.")}
        </span>
      )}
    </span>
  );
}
