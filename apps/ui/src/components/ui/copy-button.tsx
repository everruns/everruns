"use client";
import { CopyButton as SharedCopyButton } from "@everruns/workspace-ui";
import { useUiTranslations } from "@/providers/locale-provider";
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
      className={className}
      copiedLabel={ui("Copied")}
      errorLabel={ui("Copy failed")}
    />
  );
}
