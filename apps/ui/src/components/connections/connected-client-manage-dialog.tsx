"use client";

// Manage one of my AI clients: what it may do and in which of my organizations.
// Narrowing never needs a new approval; widening back to "Read and run" is
// refused when the client asked only for read access (the server keeps it
// read-only), so the form just sends what the person picked.

import { useState } from "react";
import { Badge } from "@/components/ui/badge";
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
import { useUpdateConnectedClient } from "@/hooks/use-connected-clients";
import type { ConnectedClient, ConnectedClientAccess } from "@/lib/api/types";
import { useUiTranslations } from "@/providers/locale-provider";
import { RadioCards } from "./ai-client-parts";

type OrgScope = "all" | "selected";

export function ConnectedClientManageDialog({
  client,
  onClose,
}: {
  client: ConnectedClient;
  onClose: () => void;
}) {
  const ui = useUiTranslations();
  const update = useUpdateConnectedClient();
  const [access, setAccess] = useState<ConnectedClientAccess>(client.access);
  const [scope, setScope] = useState<OrgScope>(client.all_organizations ? "all" : "selected");
  const [selected, setSelected] = useState<Set<string>>(
    () => new Set(client.organizations.filter((org) => org.selected).map((org) => org.id)),
  );

  const toggle = (id: string, checked: boolean) => {
    setSelected((current) => {
      const next = new Set(current);
      if (checked) next.add(id);
      else next.delete(id);
      return next;
    });
  };

  const save = async () => {
    try {
      await update.mutateAsync({
        grantId: client.id,
        input: {
          access,
          organization_ids: scope === "all" ? null : [...selected],
        },
      });
      onClose();
    } catch {
      // Shown below through update.error.
    }
  };

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <DialogContent chatProtected="Manage AI client">
        <DialogHeader>
          <DialogTitle>
            {ui("Manage")} {client.client_name}
          </DialogTitle>
          <DialogDescription>
            {ui("Changes apply within a minute. Narrowing never needs a new approval.")}
          </DialogDescription>
        </DialogHeader>
        <div className="space-y-5">
          <RadioCards<ConnectedClientAccess>
            name="client_access"
            legend={ui("Access")}
            value={access}
            onChange={setAccess}
            options={[
              {
                value: "read_and_run",
                label: "Read and run",
                hint: "Read and change data, run agents, send messages.",
              },
              {
                value: "read_only",
                label: "Read only",
                hint: "Read agents, sessions, files and history.",
              },
            ]}
          />
          <fieldset className="space-y-2">
            <legend className="mb-2 text-sm font-medium">{ui("Organizations")}</legend>
            <label className="flex items-center gap-2 text-sm">
              <Checkbox
                id="client_all_orgs"
                checked={scope === "all"}
                onCheckedChange={(checked) => setScope(checked ? "all" : "selected")}
              />
              {ui("All my organizations")}
            </label>
            <div className="space-y-2 border-l pl-4">
              {client.organizations.map((org) => {
                const reason = org.refused_because;
                return (
                  <label key={org.id} className="flex items-center gap-2 text-sm">
                    <Checkbox
                      id={`client_org_${org.id}`}
                      checked={scope === "all" || selected.has(org.id)}
                      disabled={scope === "all"}
                      onCheckedChange={(checked) => toggle(org.id, checked)}
                    />
                    <span>{org.name}</span>
                    {reason && <Badge variant="destructive">{reason}</Badge>}
                  </label>
                );
              })}
            </div>
          </fieldset>
          {update.error && (
            <p className="text-sm text-destructive">
              {ui("The client could not be updated:")} {update.error.message}
            </p>
          )}
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>
            {ui("Cancel")}
          </Button>
          <Button
            onClick={save}
            disabled={update.isPending || (scope === "selected" && selected.size === 0)}
          >
            {update.isPending ? ui("Saving…") : ui("Save")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
