"use client";

import { localizedEntityDescription } from "@/lib/entity-localization";
import { useLocale as useDisplayLocale, useUiTranslations } from "@/providers/locale-provider";

import { useId, useMemo } from "react";
import { Combobox } from "@/components/ui/combobox";
import { useHarnesses } from "@/hooks";
import type { Harness } from "@/lib/api/types";
import { getDisplayName } from "@/lib/entity-lifecycle";

// The decision guide lives in the public docs so the picker and the docs never
// disagree about when each harness fits.
export const HARNESS_GUIDE_URL = "https://everruns.com/docs/features/harnesses/#choosing-a-harness";

interface HarnessSelectProps {
  /** Optional ID for the select trigger */
  id?: string;
  /** Selected harness preset name (`base`, `conversation`, `worker`, `coding`) */
  value: string;
  /** Callback when selection changes, with the preset name */
  onValueChange: (harnessName: string) => void;
  /** Placeholder text when nothing selected */
  placeholder?: string;
  /** Additional className for trigger */
  className?: string;
  /** Disable the select */
  disabled?: boolean;
  /** Include a "no harness" option */
  includeNoneOption?: boolean;
  /** Label for the empty option */
  noneLabel?: string;
}

/**
 * Harness preset select. Harnesses are code presets addressed by name, so the
 * value is the preset name. Each option, and the closed control, includes the
 * preset's purpose so the choice is understandable without opening it.
 */
export function HarnessSelect({
  id,
  value,
  onValueChange,
  placeholder = "Select harness",
  className,
  disabled,
  includeNoneOption = false,
  noneLabel = "None",
}: HarnessSelectProps) {
  const { displayLocale } = useDisplayLocale();
  const ui = useUiTranslations();
  const noneValue = "__none__";
  const purposeId = `${useId()}-purpose`;
  const { data: harnesses = [], isLoading, error } = useHarnesses();
  const harnessMap = useMemo(() => {
    return new Map<string, Harness>(harnesses.map((h) => [h.name, h]));
  }, [harnesses]);

  // Resolve name → display name. When harnesses haven't loaded yet (org
  // switch race), show "Loading…" instead of the raw name (EVE-142).
  // When no value is set and includeNoneOption is true, show the noneLabel.
  const selected = value ? harnessMap.get(value) : undefined;
  const displayValue = value
    ? getDisplayName(selected, displayLocale) || (isLoading ? ui("Loading…") : value)
    : includeNoneOption
      ? ui(noneLabel)
      : undefined;
  const purpose = selected ? localizedEntityDescription(selected, displayLocale).trim() : "";

  return (
    <div className="flex w-full min-w-0 flex-col gap-1.5">
      <Combobox
        id={id}
        value={value || (includeNoneOption ? noneValue : value)}
        onValueChange={(next) => onValueChange(next === noneValue ? "" : next)}
        valueLabel={displayValue}
        placeholder={ui(placeholder)}
        searchPlaceholder={ui("Search harnesses")}
        aria-describedby={purpose ? purposeId : undefined}
        disabled={disabled}
        loading={isLoading}
        error={error ? ui("Could not load harnesses. Try again.") : undefined}
        clearable={false}
        className={className}
        options={[
          ...(includeNoneOption ? [{ value: noneValue, label: ui(noneLabel) }] : []),
          ...harnesses.map((harness) => ({
            value: harness.name,
            label: getDisplayName(harness, displayLocale),
            description: localizedEntityDescription(harness, displayLocale).trim(),
          })),
        ]}
      />
      {purpose ? (
        <p id={purposeId} className="line-clamp-3 text-xs leading-snug text-muted-foreground">
          {purpose}
        </p>
      ) : null}
      <a
        href={HARNESS_GUIDE_URL}
        target="_blank"
        rel="noreferrer"
        className="w-fit text-xs text-muted-foreground underline underline-offset-2 hover:text-foreground"
      >
        {ui("Which harness should I use?")}
      </a>
    </div>
  );
}
