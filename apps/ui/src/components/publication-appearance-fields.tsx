"use client";
import { useId } from "react";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { useUiTranslations } from "@/providers/locale-provider";
import type { PublicationAppearance } from "@/lib/api/applications";

export function PublicationAppearanceFields({
  value,
  onChange,
  application = false,
}: {
  value?: PublicationAppearance;
  onChange: (value: PublicationAppearance) => void;
  application?: boolean;
}) {
  const ui = useUiTranslations();
  const id = useId();
  const appearance: PublicationAppearance = { theme: "current", color_mode: "system", ...value };
  return (
    <fieldset className="space-y-3">
      <legend className="text-sm font-medium">{ui("Appearance")}</legend>
      <p className="text-sm text-muted-foreground">
        {ui(
          application
            ? "Applies throughout this application, including its Chats. Visitors cannot change it."
            : "Applies to this standalone Work Chat. When used in an Application, the Application’s appearance applies.",
        )}
      </p>
      <div className="grid gap-4 sm:grid-cols-2">
        <div className="space-y-2">
          <Label htmlFor={`${id}-theme`}>{ui("Theme")}</Label>
          <Select
            value={appearance.theme}
            onValueChange={(theme) =>
              onChange({ ...appearance, theme: theme as PublicationAppearance["theme"] })
            }
          >
            <SelectTrigger id={`${id}-theme`} className="w-full">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="current">{ui("Current")}</SelectItem>
              <SelectItem value="everruns">Everruns</SelectItem>
              <SelectItem value="chatgpt">ChatGPT</SelectItem>
            </SelectContent>
          </Select>
        </div>
        <div className="space-y-2">
          <Label htmlFor={`${id}-mode`}>{ui("Color mode")}</Label>
          <Select
            value={appearance.color_mode}
            onValueChange={(color_mode) =>
              onChange({
                ...appearance,
                color_mode: color_mode as PublicationAppearance["color_mode"],
              })
            }
          >
            <SelectTrigger id={`${id}-mode`} className="w-full">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="system">{ui("System")}</SelectItem>
              <SelectItem value="light">{ui("Light")}</SelectItem>
              <SelectItem value="dark">{ui("Dark")}</SelectItem>
            </SelectContent>
          </Select>
        </div>
      </div>
      <p className="text-xs text-muted-foreground">
        {ui(
          "System follows each visitor’s device. Light and Dark use the same color mode for everyone.",
        )}
      </p>
    </fieldset>
  );
}
