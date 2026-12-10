"use client";
// Confirm a link after the person proved the account (approved mockup screen
// "Confirm link"): who was proved, what moves, then Link or Cancel.
import { use } from "react";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useMutation, useQuery } from "@tanstack/react-query";
import { useUiTranslations } from "@/providers/locale-provider";
import { usePageTitle } from "@/hooks";
import { Button } from "@/components/ui/button";
import { confirmLink, getLinkRequest, providerLabel } from "@/lib/api/actor-links";

export default function ConfirmLinkPage({ params }: { params: Promise<{ requestId: string }> }) {
  const { requestId } = use(params);
  const ui = useUiTranslations();
  const router = useRouter();
  usePageTitle(ui("Link account"), ui("Settings"));
  const request = useQuery({
    queryKey: ["link-request", requestId],
    queryFn: () => getLinkRequest(requestId),
    // A GitHub sign-in may land a moment after the redirect.
    refetchInterval: (query) => (query.state.data?.status === "pending" ? 3000 : false),
  });
  const confirm = useMutation({
    mutationFn: () => confirmLink(requestId),
    onSuccess: () => router.push("/settings/user-profile"),
  });

  if (request.isLoading) return <p>{ui("Loading…")}</p>;
  if (!request.data)
    return <p className="text-destructive">{ui("This link could not be found.")}</p>;
  const r = request.data;
  const label = ui(providerLabel(r.provider));
  const account = r.account?.display_name ?? r.account?.subject;
  const preview = r.preview;

  return (
    <div className="max-w-xl space-y-6">
      <div>
        <h2 className="text-xl font-semibold">
          {r.status === "proved" && account
            ? ui("Link {provider} account {account}?", { provider: label, account })
            : ui("Link a {provider} account", { provider: label })}
        </h2>
        {r.status === "pending" && (
          <p className="text-sm text-muted-foreground">
            {ui("Waiting for {provider} to confirm the account is yours…", { provider: label })}
          </p>
        )}
        {r.status === "linked" && (
          <p className="text-sm text-muted-foreground">{ui("This account is linked.")}</p>
        )}
        {r.status === "cancelled" && (
          <p className="text-sm text-muted-foreground">
            {ui("This attempt was replaced or cancelled. Start linking again.")}
          </p>
        )}
      </div>
      {r.status === "proved" && preview && (
        <div className="space-y-4">
          {preview.existing_actor_id ? (
            <>
              <p className="text-sm">
                {ui(
                  "{provider} confirmed you own this account. Agents in this organization already know it as {name}.",
                  { provider: label, name: preview.existing_actor_name ?? account ?? "" },
                )}
              </p>
              <div>
                <p className="mb-2 text-sm font-medium">{ui("What moves to you")}</p>
                <ul className="list-disc space-y-1 pl-5 text-sm">
                  <li>
                    {ui("{count} sessions it took part in", { count: String(preview.sessions) })}
                  </li>
                  <li>{ui("{count} connections", { count: String(preview.connections) })}</li>
                  <li>
                    {preview.roles.length
                      ? ui("Roles: {roles}", { roles: preview.roles.join(", ") })
                      : ui("No roles")}
                  </li>
                </ul>
              </div>
              <p className="border-l-2 border-accent bg-accent/10 p-3 text-sm">
                {ui(
                  "Its own identity is archived, not deleted. Its history stays and points to you. You keep every role either of you held.",
                )}
              </p>
            </>
          ) : (
            <p className="text-sm">
              {ui(
                "{provider} confirmed you own this account. Agents have not met it yet; from now on they will know it as you.",
                { provider: label },
              )}
            </p>
          )}
          <div className="flex justify-end gap-2">
            <Button variant="outline" onClick={() => router.push("/settings/user-profile")}>
              {ui("Cancel")}
            </Button>
            <Button disabled={confirm.isPending} onClick={() => confirm.mutate()}>
              {ui("Link account")}
            </Button>
          </div>
          {confirm.error && <p className="text-sm text-destructive">{confirm.error.message}</p>}
        </div>
      )}
      {r.status !== "proved" && (
        <Link className="text-sm text-primary underline" href="/settings/user-profile">
          {ui("Back to your profile")}
        </Link>
      )}
    </div>
  );
}
