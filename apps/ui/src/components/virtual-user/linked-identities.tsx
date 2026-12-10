"use client";
// Admin view of an actor's external accounts (approved mockup "Admin › Actor ›
// Linked identities"). Admins can unlink an account a person linked (someone
// left) or revoke one agents met on first use, but never link one: only the
// person can, by proving they own it (Settings › Profile › Linked accounts).
import { useConfirmation } from "@/components/ui/confirmation-provider";
import { useUiTranslations } from "@/providers/locale-provider";
import { useQuery, useMutation, useQueryClient } from "@tanstack/react-query";
import { useOrg } from "@/providers/org-provider";
import { api } from "@/lib/api/client";
import { type ActorBinding, providerLabel } from "@/lib/api/actor-links";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";

export function LinkedIdentities({ identityId }: { identityId: string }) {
  const requestConfirmation = useConfirmation();
  const ui = useUiTranslations();
  const { currentOrg } = useOrg();
  const client = useQueryClient();
  const key = ["virtual-user-bindings", identityId, currentOrg?.public_id];
  const query = useQuery({
    queryKey: key,
    enabled: !!currentOrg,
    queryFn: async () =>
      (await api.get<{ data: ActorBinding[] }>(`/v1/platform/actors/${identityId}/bindings`)).data
        .data,
  });
  const remove = useMutation({
    mutationFn: async (binding: ActorBinding) =>
      binding.linked_at
        ? api.post(`/v1/platform/actors/${identityId}/bindings/${binding.id}/unlink`)
        : api.delete(`/v1/platform/actors/${identityId}/bindings/${binding.id}`),
    onSuccess: () => client.invalidateQueries({ queryKey: key }),
  });
  if (query.isLoading) return <p>{ui("Loading linked identities…")}</p>;
  if (query.error)
    return <p className="text-destructive">{ui("Linked identities could not be loaded.")}</p>;
  return (
    <div className="space-y-3">
      {!query.data?.length && (
        <p className="text-sm text-muted-foreground">{ui("No linked identities.")}</p>
      )}
      {query.data?.map((binding) => (
        <div key={binding.id} className="flex items-center justify-between gap-3 border p-3">
          <div className="min-w-0">
            <p className="text-sm font-medium">{ui(providerLabel(binding.provider))}</p>
            <p className="break-all text-xs text-muted-foreground">
              {binding.realm} · {binding.subject}
            </p>
          </div>
          <div className="flex shrink-0 items-center gap-2">
            {binding.management_user_id && <Badge variant="secondary">{ui("Primary")}</Badge>}
            {binding.linked_at && <Badge variant="success">{ui("Linked by sign-in")}</Badge>}
            {!binding.management_user_id && (
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={remove.isPending}
                onClick={async () => {
                  if (
                    await requestConfirmation(
                      binding.linked_at
                        ? ui(
                            "Unlink this account? It starts over as a separate actor; what it brought stays with this person.",
                          )
                        : ui(
                            "Revoke this identity? Its current runtime credentials will be revoked and it cannot be used again.",
                          ),
                    )
                  )
                    remove.mutate(binding);
                }}
              >
                {binding.linked_at ? ui("Unlink") : ui("Revoke")}
              </Button>
            )}
          </div>
        </div>
      ))}
      {remove.error && (
        <p className="text-sm text-destructive">{ui("Identity could not be unlinked.")}</p>
      )}
      <p className="text-xs text-muted-foreground">
        {ui(
          "Only the person can link an account, by signing in to it. Accounts are never matched by email.",
        )}
      </p>
    </div>
  );
}
