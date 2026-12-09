"use client";

// Give one role of a set to an actor (a person). Agents get roles on their
// own Access tab.

import { useState } from "react";
import { useUiTranslations } from "@/providers/locale-provider";
import { useRoleSetMutations } from "@/hooks/use-roles";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { VirtualUserSelect } from "@/components/virtual-user/virtual-user-select";

export function AssignRoleDialog({
  setId,
  role,
  onClose,
}: {
  setId: string;
  role: string | null;
  onClose: () => void;
}) {
  const ui = useUiTranslations();
  const { assign } = useRoleSetMutations();
  const [actor, setActor] = useState("");

  const close = () => {
    setActor("");
    assign.reset();
    onClose();
  };

  return (
    <Dialog open={role !== null} onOpenChange={(open) => !open && close()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>
            {ui("Assign")} {role}
          </DialogTitle>
          <DialogDescription>
            {ui(
              "The actor holds the role in every agent that uses this set. Org membership is not changed.",
            )}
          </DialogDescription>
        </DialogHeader>
        <VirtualUserSelect
          value={actor}
          onValueChange={setActor}
          usage="end_user"
          includeNone={false}
          placeholder={ui("Select actor")}
        />
        {assign.error && (
          <p role="alert" className="text-sm text-destructive">
            {assign.error.message}
          </p>
        )}
        <DialogFooter>
          <Button variant="outline" onClick={close}>
            {ui("Cancel")}
          </Button>
          <Button
            disabled={!actor || !role || assign.isPending}
            loading={assign.isPending}
            onClick={() =>
              role && assign.mutate({ id: setId, role, holder: actor }, { onSuccess: close })
            }
          >
            {ui("Assign role")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
