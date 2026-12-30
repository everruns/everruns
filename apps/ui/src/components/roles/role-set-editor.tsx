"use client";

// Create or edit a role set: its name, the everyone-may-give-work default,
// and each role with what it lets holders do. Saving replaces the whole set;
// a role kept by name keeps its holders (knowledge/runtime-resources/roles.md).

import { useState } from "react";
import { Plus, Trash2 } from "lucide-react";
import { useUiTranslations } from "@/providers/locale-provider";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { TagInput } from "@/components/ui/tag-input";
import { RoleApprovalsField } from "./role-approvals-field";
import type { RoleDefinition, RoleSetInput } from "@/lib/api/roles";

const EMPTY_ROLE: RoleDefinition = {
  name: "",
  description: null,
  can_steer: true,
  can_assign: [],
  can_approve: [],
  rules: [],
};

/** `github/everruns, slack/T024BE7LD` <-> rules. */
function rulesText(role: RoleDefinition): string {
  return (role.rules ?? []).map((r) => `${r.provider}/${r.realm}`).join(", ");
}

function parseRules(text: string): RoleDefinition["rules"] {
  return text
    .split(",")
    .map((part) => part.trim())
    .filter(Boolean)
    .map((part) => {
      const [provider, ...realm] = part.split("/");
      return { provider: provider.trim().toLowerCase(), realm: realm.join("/").trim() };
    })
    .filter((rule) => rule.provider && rule.realm);
}

export function RoleSetEditor({
  open,
  onOpenChange,
  initial,
  title,
  saving,
  error,
  onSave,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  initial: RoleSetInput;
  title: string;
  saving?: boolean;
  error?: string | null;
  onSave: (input: RoleSetInput) => void;
}) {
  const ui = useUiTranslations();
  const [draft, setDraft] = useState<RoleSetInput>(initial);
  const [rules, setRules] = useState<string[]>(initial.roles.map(rulesText));

  const setRole = (index: number, patch: Partial<RoleDefinition>) =>
    setDraft((d) => ({
      ...d,
      roles: d.roles.map((role, i) => (i === index ? { ...role, ...patch } : role)),
    }));
  const addRole = () => {
    setDraft((d) => ({ ...d, roles: [...d.roles, { ...EMPTY_ROLE }] }));
    setRules((r) => [...r, ""]);
  };
  const dropRole = (index: number) => {
    setDraft((d) => ({ ...d, roles: d.roles.filter((_, i) => i !== index) }));
    setRules((r) => r.filter((_, i) => i !== index));
  };

  const names = draft.roles.map((r) => r.name.trim()).filter(Boolean);
  const valid = draft.name.trim() !== "" && names.length === draft.roles.length;

  const submit = () =>
    onSave({
      ...draft,
      name: draft.name.trim(),
      description: draft.description?.trim() || null,
      roles: draft.roles.map((role, i) => ({
        ...role,
        name: role.name.trim(),
        description: role.description?.trim() || null,
        can_assign: (role.can_assign ?? []).filter((n) => names.includes(n)),
        can_approve: (role.can_approve ?? [])
          .map((entry) => ({ ...entry, permission: entry.permission.trim() }))
          .filter((entry) => entry.permission),
        rules: parseRules(rules[i] ?? ""),
      })),
    });

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[90vh] overflow-y-auto sm:max-w-3xl">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>
            {ui(
              "Roles decide who may give agents work, approve held actions and assign roles. Agents pick one role set.",
            )}
          </DialogDescription>
        </DialogHeader>

        <div className="space-y-5">
          <div className="grid gap-4 sm:grid-cols-2">
            <Field id="role-set-name" label={ui("Name")}>
              <Input
                id="role-set-name"
                value={draft.name}
                placeholder={ui("Repository")}
                onChange={(e) => setDraft({ ...draft, name: e.target.value })}
              />
            </Field>
            <Field id="role-set-description" label={ui("Description")}>
              <Input
                id="role-set-description"
                value={draft.description ?? ""}
                placeholder={ui("Who may steer the repository agents")}
                onChange={(e) => setDraft({ ...draft, description: e.target.value })}
              />
            </Field>
          </div>

          <div className="flex items-center justify-between gap-4 border bg-muted/40 px-4 py-3">
            <div>
              <p id="everyone-steers-label" className="text-sm font-medium">
                {ui("Everyone may give agents work")}
              </p>
              <p className="text-xs text-muted-foreground">
                {ui(
                  "Off: only holders of a role that gives work may start work. Restricted tools stay gated either way.",
                )}
              </p>
            </div>
            <Switch
              aria-labelledby="everyone-steers-label"
              checked={draft.everyone_steers}
              onCheckedChange={(checked) => setDraft({ ...draft, everyone_steers: checked })}
            />
          </div>

          <div className="space-y-3">
            <h3 className="text-sm font-semibold">{ui("Roles")}</h3>
            {draft.roles.map((role, index) => (
              <fieldset key={index} className="space-y-3 border p-4">
                <legend className="sr-only">
                  {ui("Role")} {index + 1}
                </legend>
                <div className="grid gap-3 sm:grid-cols-[1fr_2fr_auto] sm:items-end">
                  <Field id={`role-${index}-name`} label={ui("Role name")}>
                    <Input
                      id={`role-${index}-name`}
                      value={role.name}
                      placeholder={ui("Maintainer")}
                      onChange={(e) => setRole(index, { name: e.target.value })}
                    />
                  </Field>
                  <Field id={`role-${index}-description`} label={ui("What it is for")}>
                    <Input
                      id={`role-${index}-description`}
                      value={role.description ?? ""}
                      placeholder={ui("Approves merges and deletes")}
                      onChange={(e) => setRole(index, { description: e.target.value })}
                    />
                  </Field>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    aria-label={ui("Remove role")}
                    onClick={() => dropRole(index)}
                  >
                    <Trash2 />
                  </Button>
                </div>
                <div className="flex items-center gap-2 text-sm">
                  <Checkbox
                    id={`role-${index}-steer`}
                    checked={role.can_steer ?? true}
                    onCheckedChange={(checked) => setRole(index, { can_steer: checked })}
                  />
                  <label htmlFor={`role-${index}-steer`}>
                    {ui("Holders may give agents work")}
                  </label>
                </div>
                <RoleApprovalsField
                  idPrefix={`role-${index}-approve`}
                  value={role.can_approve ?? []}
                  onChange={(can_approve) => setRole(index, { can_approve })}
                />
                <Field
                  id={`role-${index}-assign`}
                  label={ui("Holders may assign")}
                  description={ui("Role names from this set, including this one.")}
                >
                  <TagInput
                    id={`role-${index}-assign`}
                    value={(role.can_assign ?? []).join(", ")}
                    placeholder={ui("Add a role…")}
                    onChange={(value) =>
                      setRole(index, {
                        can_assign: value
                          .split(",")
                          .map((n) => n.trim())
                          .filter(Boolean),
                      })
                    }
                  />
                </Field>
                <Field
                  id={`role-${index}-rules`}
                  label={ui("Given automatically to")}
                  description={ui(
                    "Everyone with a matching sign-in: github/<owner>, slack/<team id>, everruns/<org id>. Comma separated.",
                  )}
                >
                  <Input
                    id={`role-${index}-rules`}
                    value={rules[index] ?? ""}
                    placeholder="github/everruns"
                    onChange={(e) =>
                      setRules((r) => r.map((text, i) => (i === index ? e.target.value : text)))
                    }
                  />
                </Field>
              </fieldset>
            ))}
            <Button type="button" variant="outline" onClick={addRole}>
              <Plus />
              {ui("Add role")}
            </Button>
          </div>
          {error && (
            <p role="alert" className="text-sm text-destructive">
              {error}
            </p>
          )}
        </div>

        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>
            {ui("Cancel")}
          </Button>
          <Button onClick={submit} disabled={!valid || saving} loading={saving}>
            {ui("Save role set")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
