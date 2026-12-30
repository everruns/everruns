"use client";

// Identities > Roles: the org's role sets, one open at a time, with each
// role's grants, automatic rules and assigned holders. Org admins edit sets
// and holders here; others read them (knowledge/runtime-resources/roles.md).

import { useMemo, useState } from "react";
import { Plus, X } from "lucide-react";
import { useUiTranslations } from "@/providers/locale-provider";
import { useOrg } from "@/providers/org-provider";
import { useAgents } from "@/hooks";
import { useRoleHolders, useRoleSetMutations, useRoleSets } from "@/hooks/use-roles";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { EmptyState } from "@/components/layout";
import { Skeleton } from "@/components/ui/skeleton";
import { Switch } from "@/components/ui/switch";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { VirtualUserIcon } from "@/components/icons/facet-icons";
import { SCOPE_LABELS } from "@/lib/api/permissions";
import { describeRule, roleSetInput, type RoleSet, type RoleSetInput } from "@/lib/api/roles";
import { AssignRoleDialog } from "./assign-role-dialog";
import { RoleSetEditor } from "./role-set-editor";
import { agentsUsingRoleSet } from "./role-config";

const NEW_SET: RoleSetInput = {
  name: "",
  description: null,
  everyone_steers: false,
  roles: [{ name: "Maintainer", description: null, can_steer: true, can_assign: [], rules: [] }],
};

function errorText(error: unknown): string | null {
  return error instanceof Error ? error.message : error ? String(error) : null;
}

export function useCanManageRoles() {
  const { currentOrg } = useOrg();
  return currentOrg?.role === "owner" || currentOrg?.role === "admin";
}

export function RoleSetsPanel() {
  const ui = useUiTranslations();
  const canManage = useCanManageRoles();
  const { data: sets, isLoading, error } = useRoleSets();
  const [picked, setPicked] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const mutations = useRoleSetMutations();
  const current = (sets ?? []).find((s) => s.id === picked) ?? sets?.[0];

  if (isLoading) {
    return (
      <div className="grid gap-4 md:grid-cols-[260px_1fr]">
        <Skeleton className="h-24" />
        <Skeleton className="h-64" />
      </div>
    );
  }
  if (error) {
    return (
      <div className="border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">
        {ui("Error loading role sets:")} {error.message}
      </div>
    );
  }

  const create = (
    <RoleSetEditor
      key={creating ? "new-open" : "new"}
      open={creating}
      onOpenChange={setCreating}
      title={ui("New role set")}
      initial={NEW_SET}
      saving={mutations.create.isPending}
      error={errorText(mutations.create.error)}
      onSave={(input) =>
        mutations.create.mutate(input, {
          onSuccess: (set) => {
            setPicked(set.id);
            setCreating(false);
          },
        })
      }
    />
  );

  if (!sets?.length) {
    return (
      <>
        <EmptyState
          icon={<VirtualUserIcon />}
          title={ui("No role sets yet.")}
          description={ui(
            "A role set says who may give an agent work and who may approve its restricted tools.",
          )}
          action={
            canManage && (
              <Button variant="accent" onClick={() => setCreating(true)}>
                <Plus />
                {ui("New role set")}
              </Button>
            )
          }
        />
        {create}
      </>
    );
  }

  return (
    <div className="flex flex-col gap-5 md:flex-row md:items-start">
      <div className="flex flex-col gap-2 md:w-64 md:shrink-0">
        <ul aria-label={ui("Role sets")} className="flex flex-col gap-2">
          {sets.map((set) => {
            const selected = set.id === current?.id;
            return (
              <li key={set.id}>
                <button
                  type="button"
                  aria-pressed={selected}
                  onClick={() => setPicked(set.id)}
                  className={`flex w-full flex-col gap-1 border px-3.5 py-3 text-left transition-colors ${
                    selected ? "border-accent/50 bg-accent/10" : "bg-card hover:bg-muted"
                  }`}
                >
                  <span className="text-sm font-semibold">{set.name}</span>
                  <span className="text-xs text-muted-foreground">
                    {set.roles.length} {ui(set.roles.length === 1 ? "role" : "roles")}
                  </span>
                </button>
              </li>
            );
          })}
        </ul>
        {canManage && (
          <Button variant="outline" onClick={() => setCreating(true)}>
            <Plus />
            {ui("New role set")}
          </Button>
        )}
      </div>
      {current && <RoleSetDetail key={current.id} set={current} canManage={canManage} />}
      {create}
    </div>
  );
}

function RoleSetDetail({ set, canManage }: { set: RoleSet; canManage: boolean }) {
  const ui = useUiTranslations();
  const { data: agents } = useAgents({});
  const { data: holders } = useRoleHolders(set.id);
  const mutations = useRoleSetMutations();
  const [editing, setEditing] = useState(false);
  const [assigning, setAssigning] = useState<string | null>(null);
  const users = useMemo(() => agentsUsingRoleSet(agents ?? [], set.name), [agents, set.name]);
  const holdersOf = (role: string) =>
    holders?.find((h) => h.role.toLowerCase() === role.toLowerCase())?.holders ?? [];

  const save = (input: RoleSetInput, after?: () => void) =>
    mutations.update.mutate({ id: set.id, input }, { onSuccess: after });

  return (
    <section
      aria-label={set.name}
      className="min-w-0 flex-1 space-y-5 border bg-card px-5 py-5 sm:px-6"
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="space-y-1">
          <h2 className="text-lg font-semibold">{set.name}</h2>
          {set.description && <p className="text-sm text-muted-foreground">{set.description}</p>}
          <p className="text-xs text-muted-foreground">
            {users.length === 0
              ? ui("No agent uses this set yet. Pick it on an agent's Access tab.")
              : `${ui("Used by")} ${users.map((a) => a.display_name || a.name).join(", ")}`}
          </p>
        </div>
        {canManage && (
          <div className="flex gap-2">
            <Button variant="outline" onClick={() => setEditing(true)}>
              {ui("Edit set")}
            </Button>
            <Button
              variant="ghost"
              onClick={() => {
                if (
                  window.confirm(
                    ui(
                      "Archive this role set? Agents that name it hold no role until they pick another.",
                    ),
                  )
                )
                  mutations.archive.mutate(set.id);
              }}
            >
              {ui("Archive")}
            </Button>
          </div>
        )}
      </div>

      <div className="flex items-center justify-between gap-4 bg-muted/50 px-4 py-3">
        <div>
          <p id={`${set.id}-everyone`} className="text-sm font-medium">
            {ui("Everyone may give agents work")}
          </p>
          <p className="text-xs text-muted-foreground">
            {set.everyone_steers
              ? ui(
                  "Anyone who can reach the agent may start work. Roles still gate restricted tools.",
                )
              : ui("Only holders of a role that gives work may start work. Others are refused.")}
          </p>
        </div>
        <Switch
          aria-labelledby={`${set.id}-everyone`}
          checked={set.everyone_steers}
          disabled={!canManage || mutations.update.isPending}
          onCheckedChange={(checked) => save({ ...roleSetInput(set), everyone_steers: checked })}
        />
      </div>

      <div className="overflow-x-auto">
        <Table className="min-w-[860px]">
          <TableHeader>
            <TableRow>
              <TableHead>{ui("Role")}</TableHead>
              <TableHead>{ui("Can start work")}</TableHead>
              <TableHead>{ui("Can approve")}</TableHead>
              <TableHead>{ui("Can assign")}</TableHead>
              <TableHead>{ui("Given automatically to")}</TableHead>
              <TableHead>{ui("Assigned to")}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {set.roles.map((role) => (
              <TableRow key={role.name}>
                <TableCell className="align-top">
                  <div className="font-semibold">{role.name}</div>
                  {role.description && (
                    <div className="text-xs text-muted-foreground">{role.description}</div>
                  )}
                </TableCell>
                <TableCell className="align-top text-sm">
                  {role.can_steer === false ? ui("No") : ui("Yes")}
                </TableCell>
                <TableCell className="align-top text-sm">
                  {role.can_approve?.length ? (
                    <ul className="space-y-1">
                      {role.can_approve.map((entry) => (
                        <li key={entry.permission}>
                          <span className="font-mono text-xs">{entry.permission}</span>{" "}
                          <span className="text-xs text-muted-foreground">
                            {ui("up to: {scope}", {
                              scope: ui(SCOPE_LABELS[entry.up_to ?? "once"]),
                            })}
                          </span>
                        </li>
                      ))}
                    </ul>
                  ) : (
                    "-"
                  )}
                </TableCell>
                <TableCell className="align-top text-sm">
                  {role.can_assign?.length ? role.can_assign.join(", ") : "-"}
                </TableCell>
                <TableCell className="align-top text-xs">
                  {role.rules?.length ? role.rules.map(describeRule).join(", ") : "-"}
                </TableCell>
                <TableCell className="align-top">
                  <div className="flex flex-wrap items-center gap-1.5">
                    {holdersOf(role.name).map((holder) => (
                      <Badge key={holder.id} variant="outline" className="gap-1">
                        {holder.kind === "agent" ? `${ui("Agent")}: ` : ""}
                        {holder.name}
                        {canManage && (
                          <button
                            type="button"
                            aria-label={`${ui("Remove")} ${role.name} ${ui("from")} ${holder.name}`}
                            className="text-muted-foreground hover:text-foreground"
                            onClick={() =>
                              mutations.remove.mutate({
                                id: set.id,
                                role: role.name,
                                holder: holder.id,
                              })
                            }
                          >
                            <X className="size-3" />
                          </button>
                        )}
                      </Badge>
                    ))}
                    {canManage && (
                      <Button variant="ghost" size="sm" onClick={() => setAssigning(role.name)}>
                        <Plus />
                        {ui("Assign")}
                      </Button>
                    )}
                  </div>
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </div>
      <p className="text-xs text-muted-foreground">
        {ui(
          "Agents see this list through their roles tools, so they can tell a requester who may approve. Removing a role archives it; its assignments stop counting.",
        )}
      </p>

      <RoleSetEditor
        key={editing ? "edit-open" : "edit"}
        open={editing}
        onOpenChange={setEditing}
        title={`${ui("Edit")} ${set.name}`}
        initial={roleSetInput(set)}
        saving={mutations.update.isPending}
        error={errorText(mutations.update.error)}
        onSave={(input) => save(input, () => setEditing(false))}
      />
      <AssignRoleDialog setId={set.id} role={assigning} onClose={() => setAssigning(null)} />
    </section>
  );
}
