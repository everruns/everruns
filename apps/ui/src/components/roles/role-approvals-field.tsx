"use client";

// What holders of a role may allow when an agent asks, and for how long.

import { Plus, X } from "lucide-react";
import { useUiTranslations } from "@/providers/locale-provider";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { PERMISSION_SCOPES, SCOPE_LABELS, type PermissionScope } from "@/lib/api/permissions";
import type { RoleApproval } from "@/lib/api/roles";

export function RoleApprovalsField({
  idPrefix,
  value,
  onChange,
}: {
  idPrefix: string;
  value: RoleApproval[];
  onChange: (next: RoleApproval[]) => void;
}) {
  const ui = useUiTranslations();
  const edit = (index: number, patch: Partial<RoleApproval>) =>
    onChange(value.map((entry, i) => (i === index ? { ...entry, ...patch } : entry)));
  return (
    <div role="group" aria-labelledby={`${idPrefix}-label`} className="space-y-1.5">
      <p id={`${idPrefix}-label`} className="text-sm font-medium">
        {ui("Holders may approve")}
      </p>
      <p className="text-xs text-muted-foreground">
        {ui(
          "Permissions such as github.pull_request.merge, a group such as mcp.manage, or github.* for all of them.",
        )}
      </p>
      {value.map((entry, index) => (
        <div key={index} className="flex items-center gap-2">
          <Input
            aria-label={ui("Permission")}
            className="font-mono text-xs"
            value={entry.permission}
            placeholder="github.*"
            onChange={(event) => edit(index, { permission: event.target.value })}
          />
          <Select
            value={entry.up_to ?? "once"}
            onValueChange={(scope) => edit(index, { up_to: scope as PermissionScope })}
          >
            <SelectTrigger aria-label={ui("For up to")} className="w-36 shrink-0">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {PERMISSION_SCOPES.map((scope) => (
                <SelectItem key={scope} value={scope}>
                  {ui(SCOPE_LABELS[scope])}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            aria-label={ui("Remove permission")}
            onClick={() => onChange(value.filter((_, i) => i !== index))}
          >
            <X />
          </Button>
        </div>
      ))}
      <Button
        type="button"
        variant="outline"
        size="sm"
        onClick={() => onChange([...value, { permission: "", up_to: "once" }])}
      >
        <Plus />
        {ui("Add permission")}
      </Button>
    </div>
  );
}
