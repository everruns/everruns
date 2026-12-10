"use client";
// Account › Linked accounts: the person links their Slack or GitHub account to
// themselves by proving they own it (approved mockup "Linked identities").
// GitHub: sign in to GitHub, come back to the confirm screen. Slack: send a
// one-time code to an agent in a direct message; this card waits for it.
import { useEffect, useState } from "react";
import { useRouter } from "next/navigation";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useConfirmation } from "@/components/ui/confirmation-provider";
import { useUiTranslations } from "@/providers/locale-provider";
import { useOrg } from "@/providers/org-provider";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { CopyButton } from "@/components/ui/copy-button";
import {
  type ActorLinkRequest,
  getLinkRequest,
  githubLinkUrl,
  listMyLinks,
  providerLabel,
  startLink,
  unlinkMine,
} from "@/lib/api/actor-links";

export function MyLinkedAccounts() {
  const ui = useUiTranslations();
  const router = useRouter();
  const requestConfirmation = useConfirmation();
  const { currentOrg } = useOrg();
  const client = useQueryClient();
  const key = ["my-linked-accounts", currentOrg?.public_id];
  const links = useQuery({ queryKey: key, enabled: !!currentOrg, queryFn: listMyLinks });
  const [slack, setSlack] = useState<ActorLinkRequest | null>(null);

  const start = useMutation({
    mutationFn: startLink,
    onSuccess: (request) => {
      if (request.provider === "github") {
        const url = githubLinkUrl(request);
        if (url) window.location.assign(url);
      } else {
        setSlack(request);
      }
    },
  });
  const unlink = useMutation({
    mutationFn: unlinkMine,
    onSuccess: () => client.invalidateQueries({ queryKey: key }),
  });

  // Wait for the Slack direct message that proves the account.
  const waiting = useQuery({
    queryKey: ["link-request", slack?.id],
    enabled: !!slack,
    refetchInterval: 3000,
    queryFn: () => getLinkRequest(slack!.id),
  });
  useEffect(() => {
    if (waiting.data?.status === "proved") {
      router.push(`/settings/user-profile/link/${waiting.data.id}`);
    }
  }, [waiting.data, router]);

  return (
    <section aria-labelledby="linked-accounts" className="space-y-3">
      <div>
        <h3 id="linked-accounts" className="text-lg font-semibold">
          {ui("Linked accounts")}
        </h3>
        <p className="text-sm text-muted-foreground">
          {ui(
            "When you talk to an agent from Slack or GitHub, a linked account is you: same roles, same approvals, same sessions.",
          )}
        </p>
      </div>
      {links.isLoading && <p className="text-sm">{ui("Loading linked accounts…")}</p>}
      {links.error && (
        <p className="text-sm text-destructive">{ui("Linked accounts could not be loaded.")}</p>
      )}
      <div className="divide-y border">
        {links.data?.map((binding) => (
          <div key={binding.id} className="flex items-center justify-between gap-3 p-3">
            <div className="min-w-0">
              <p className="text-sm font-medium">{ui(providerLabel(binding.provider))}</p>
              {binding.provider !== "everruns" && (
                <p className="break-all text-xs text-muted-foreground">
                  {binding.realm} · {binding.subject}
                </p>
              )}
            </div>
            {binding.management_user_id ? (
              <Badge variant="secondary">{ui("Primary")}</Badge>
            ) : binding.linked_at ? (
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={unlink.isPending}
                onClick={async () => {
                  if (
                    await requestConfirmation(
                      ui(
                        "Unlink this account? It starts over as a separate person; what it brought stays with you.",
                      ),
                    )
                  )
                    unlink.mutate(binding.id);
                }}
              >
                {ui("Unlink")}
              </Button>
            ) : null}
          </div>
        ))}
      </div>
      <div className="flex flex-wrap gap-2">
        <Button
          type="button"
          variant="outline"
          disabled={start.isPending}
          onClick={() => start.mutate("slack")}
        >
          {ui("Link a Slack account")}
        </Button>
        <Button
          type="button"
          variant="outline"
          disabled={start.isPending}
          onClick={() => start.mutate("github")}
        >
          {ui("Sign in to GitHub to link")}
        </Button>
      </div>
      {slack?.code && waiting.data?.status !== "proved" && (
        <div className="space-y-2 border-l-2 border-primary bg-muted/40 p-3 text-sm">
          <p>
            {ui(
              "Send this to any agent in Slack as a direct message. It proves the Slack account is yours. The code expires in 15 minutes.",
            )}
          </p>
          <div className="flex items-center gap-2">
            <code className="bg-background px-2 py-1 font-mono text-base">link {slack.code}</code>
            <CopyButton value={`link ${slack.code}`} />
          </div>
          <p className="text-xs text-muted-foreground">{ui("Waiting for your message…")}</p>
        </div>
      )}
      {(start.error || unlink.error) && (
        <p className="text-sm text-destructive">
          {(start.error ?? unlink.error)?.message ?? ui("Something went wrong.")}
        </p>
      )}
      <p className="text-xs text-muted-foreground">
        {ui(
          "Linking moves that account's sessions, connections and roles to you. Unlinking keeps them with you and starts the account fresh as a separate person.",
        )}
      </p>
    </section>
  );
}
