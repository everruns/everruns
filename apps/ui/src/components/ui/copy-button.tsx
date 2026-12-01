"use client";
import { CopyButton as SharedCopyButton } from "@everruns/workspace-ui";
import { useUiTranslations } from "@/providers/locale-provider";
import { cn } from "@/lib/utils";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "./tooltip";
export function CopyButton({
  value,
  label = "Copy",
  kind = "value",
  className,
}: {
  value: string;
  label?: string;
  kind?: "value" | "id";
  className?: string;
}) {
  const ui = useUiTranslations();
  return (
    <SharedCopyButton
      value={value}
      label={label}
      kind={kind}
      className={cn("-my-1 shrink-0 p-0", className)}
      copiedLabel={ui("Copied")}
      errorLabel={ui("Copy failed")}
      renderTooltip={(button, status) => (
        <TooltipProvider>
          <Tooltip>
            <TooltipTrigger asChild>{button}</TooltipTrigger>
            <TooltipContent className="max-w-[min(40rem,calc(100vw-2rem))] break-all font-mono">
              <span>{label}</span>
              {status === "copied" && <span className="ml-2 text-success">{ui("Copied")}</span>}
            </TooltipContent>
          </Tooltip>
        </TooltipProvider>
      )}
    />
  );
}
