"use client";

import type { ModelWithProvider, ReasoningEffort } from "@/lib/api/types";
import { useUiTranslations } from "@/providers/locale-provider";

const EFFORT_LABELS: Record<ReasoningEffort, string> = {
  none: "Off",
  minimal: "Minimal",
  low: "Low",
  medium: "Medium",
  high: "High",
  xhigh: "Extra high",
  max: "Maximum",
};

export function ModelDefaultReasoning({
  label,
  defaultLabel,
  model,
  value,
  disabled,
  onChange,
}: {
  label: string;
  defaultLabel?: string;
  model?: ModelWithProvider;
  value: string;
  disabled: boolean;
  onChange: (value: string) => void;
}) {
  const ui = useUiTranslations();
  const options = model?.profile?.reasoning ? (model.profile.reasoning_effort?.values ?? []) : [];
  const unsupported = !!value && !options.some((option) => option.value === value);
  return (
    <div className="mt-2 space-y-1">
      <label className="flex items-center gap-3 text-xs text-muted-foreground">
        <span>{ui("Reasoning")}</span>
        <select
          aria-label={`${label} · ${ui("Reasoning")}`}
          value={value}
          disabled={disabled || (!options.length && !value)}
          onChange={(event) => onChange(event.target.value)}
          className="h-8 min-w-0 flex-1 border border-input bg-background px-2 text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
        >
          <option value="">{defaultLabel ?? ui("Model default")}</option>
          {unsupported && <option value={value}>{value}</option>}
          {options.map((option) => (
            <option key={option.value} value={option.value}>
              {ui(EFFORT_LABELS[option.value])}
            </option>
          ))}
        </select>
      </label>
      {unsupported && (
        <p role="status" className="text-xs text-warning">
          {ui("This model no longer supports the saved reasoning level. Choose another level.")}
        </p>
      )}
      {!model && (
        <p className="text-xs text-muted-foreground">
          {ui("Choose a model to configure its reasoning level.")}
        </p>
      )}
    </div>
  );
}
