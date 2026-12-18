"use client";

// Pieces shared by My AI clients and the organization's AI clients page.

import { useUiTranslations } from "@/providers/locale-provider";

export function ClientLogo({ logo, name }: { logo?: string | null; name: string }) {
  // The server serves the logo as a data: URL it fetched once, so this never
  // loads a third-party image (and the page CSP allows only self and data:).
  if (logo?.startsWith("data:image/")) {
    return (
      // eslint-disable-next-line @next/next/no-img-element
      <img
        src={logo}
        alt=""
        className="size-7 shrink-0 border bg-background object-contain"
        width={28}
        height={28}
      />
    );
  }
  const initial = name.trim().charAt(0).toUpperCase() || "?";
  return (
    <span
      aria-hidden="true"
      className="flex size-7 shrink-0 items-center justify-center border bg-muted text-xs font-semibold text-muted-foreground"
    >
      {initial}
    </span>
  );
}

export interface RadioCardOption<T extends string> {
  value: T;
  label: string;
  hint: string;
}

/** A column of radio cards: one choice, each with a line saying what it does. */
export function RadioCards<T extends string>({
  name,
  legend,
  options,
  value,
  onChange,
  disabled,
}: {
  name: string;
  legend: string;
  options: RadioCardOption<T>[];
  value: T;
  onChange: (value: T) => void;
  disabled?: boolean;
}) {
  const ui = useUiTranslations();
  return (
    <fieldset className="space-y-2" disabled={disabled}>
      <legend className="mb-2 text-sm font-medium">{legend}</legend>
      {options.map((option) => {
        const id = `${name}_${option.value}`;
        const checked = value === option.value;
        return (
          <label
            key={option.value}
            htmlFor={id}
            className={`flex cursor-pointer items-start gap-3 border p-3 text-sm ${checked ? "border-primary ring-1 ring-primary" : ""}`}
          >
            <input
              id={id}
              type="radio"
              name={name}
              className="mt-1"
              checked={checked}
              onChange={() => onChange(option.value)}
            />
            <span className="space-y-1">
              <span className="block font-medium">{ui(option.label)}</span>
              <span className="block text-muted-foreground">{ui(option.hint)}</span>
            </span>
          </label>
        );
      })}
    </fieldset>
  );
}
