"use client";

// Organization admins: identity providers members can sign AI clients in
// through (Identity Assertion JWT Authorization Grants, ID-JAG).
// knowledge/integrations/mcp-connected-clients.md, "Enterprise sign-in (ID-JAG)".

import { useState } from "react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import {
  useCreateOrgIdentityProvider,
  useOrgIdentityProviders,
  useRemoveOrgIdentityProvider,
} from "@/hooks/use-connected-clients";
import { formatRelativeTime } from "@/lib/formatting";
import type { ConnectedClientAccess } from "@/lib/api/types";
import { useLocale as useFormattingLocale, useUiTranslations } from "@/providers/locale-provider";
import { useOrg } from "@/providers/org-provider";
import { ClientLogo, RadioCards } from "./ai-client-parts";

export function OrgIdentityProvidersSection() {
  const ui = useUiTranslations();
  const { displayLocale } = useFormattingLocale();
  const providers = useOrgIdentityProviders();
  const remove = useRemoveOrgIdentityProvider();
  const [adding, setAdding] = useState(false);
  const items = providers.data ?? [];

  return (
    <div className="space-y-3 border p-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="max-w-2xl space-y-1">
          <h2 className="text-base font-semibold">{ui("Enterprise sign-in")}</h2>
          <p className="text-sm text-muted-foreground">
            {ui(
              "Let members connect AI clients through your company identity provider (Okta, Entra ID, ...), without a consent screen. The provider issues an identity assertion (ID-JAG) and the client exchanges it here for access to this organization only. The client policy above still applies.",
            )}
          </p>
        </div>
        <Button size="sm" onClick={() => setAdding(true)}>
          {ui("Add identity provider")}
        </Button>
      </div>
      {providers.error && (
        <p className="text-sm text-destructive">
          {ui("Identity providers could not be loaded:")} {providers.error.message}
        </p>
      )}
      {items.length > 0 ? (
        <div className="border">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>{ui("Identity provider")}</TableHead>
                <TableHead>{ui("Tenant")}</TableHead>
                <TableHead>{ui("Most access it can give")}</TableHead>
                <TableHead>{ui("People linked")}</TableHead>
                <TableHead>{ui("Added")}</TableHead>
                <TableHead className="text-right">{ui("Actions")}</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {items.map((provider) => (
                <TableRow key={provider.id}>
                  <TableCell>
                    <div className="flex items-center gap-2">
                      <ClientLogo name={provider.name} />
                      <div className="min-w-0">
                        <div className="font-medium">{provider.name}</div>
                        <div className="font-mono text-xs text-muted-foreground">
                          {provider.issuer}
                        </div>
                      </div>
                    </div>
                  </TableCell>
                  <TableCell className="text-muted-foreground">
                    {provider.tenant ?? ui("Any")}
                  </TableCell>
                  <TableCell>
                    <Badge variant="outline">
                      {provider.max_access === "read_only" ? ui("Read only") : ui("Read and run")}
                    </Badge>
                  </TableCell>
                  <TableCell>{provider.linked_people}</TableCell>
                  <TableCell>
                    {formatRelativeTime(provider.created_at, displayLocale)}
                    {provider.created_by_name && (
                      <span className="text-muted-foreground"> · {provider.created_by_name}</span>
                    )}
                  </TableCell>
                  <TableCell className="text-right">
                    <Button
                      variant="outline"
                      size="sm"
                      disabled={remove.isPending}
                      onClick={() => remove.mutate(provider.id)}
                    >
                      {ui("Remove")}
                    </Button>
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
      ) : (
        !providers.isLoading && (
          <p className="text-sm text-muted-foreground">{ui("No identity provider is trusted.")}</p>
        )
      )}
      <p className="text-xs text-muted-foreground">
        {ui(
          "A person is matched by the provider's subject id once linked, otherwise by email among this organization's members. Nobody new joins the organization this way. Removing a provider ends its connections.",
        )}
      </p>
      {remove.error && (
        <p className="text-sm text-destructive">
          {ui("The provider could not be removed:")} {remove.error.message}
        </p>
      )}
      {adding && <AddIdentityProviderDialog onClose={() => setAdding(false)} />}
    </div>
  );
}

function AddIdentityProviderDialog({ onClose }: { onClose: () => void }) {
  const ui = useUiTranslations();
  const { currentOrg } = useOrg();
  const create = useCreateOrgIdentityProvider();
  const [name, setName] = useState("");
  const [issuer, setIssuer] = useState("");
  const [tenant, setTenant] = useState("");
  const [jwksUri, setJwksUri] = useState("");
  const [maxAccess, setMaxAccess] = useState<ConnectedClientAccess>("read_and_run");

  const save = async () => {
    try {
      await create.mutateAsync({
        name,
        issuer,
        tenant: tenant.trim() || null,
        jwks_uri: jwksUri.trim() || null,
        max_access: maxAccess,
      });
      onClose();
    } catch {
      // Shown below through create.error.
    }
  };

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <DialogContent chatProtected="Add identity provider">
        <DialogHeader>
          <DialogTitle>{ui("Add identity provider")}</DialogTitle>
          <DialogDescription>
            {ui("Members signed in to this provider can connect AI clients to {org}.", {
              org: currentOrg?.name ?? "",
            })}
          </DialogDescription>
        </DialogHeader>
        <div className="space-y-4">
          <div className="space-y-1">
            <Label htmlFor="idp_name">{ui("Name")}</Label>
            <Input id="idp_name" value={name} onChange={(e) => setName(e.target.value)} />
          </div>
          <div className="space-y-1">
            <Label htmlFor="idp_issuer">{ui("Issuer URL")}</Label>
            <Input
              id="idp_issuer"
              className="font-mono"
              placeholder="https://acme.okta.com"
              value={issuer}
              onChange={(e) => setIssuer(e.target.value)}
            />
          </div>
          <div className="space-y-1">
            <Label htmlFor="idp_tenant">{ui("Tenant (optional)")}</Label>
            <Input
              id="idp_tenant"
              placeholder={ui("Only when the provider sends a tenant claim")}
              value={tenant}
              onChange={(e) => setTenant(e.target.value)}
            />
          </div>
          <div className="space-y-1">
            <Label htmlFor="idp_jwks">{ui("Keys URL (optional)")}</Label>
            <Input
              id="idp_jwks"
              className="font-mono"
              placeholder={ui("Found from the issuer's OpenID configuration when empty")}
              value={jwksUri}
              onChange={(e) => setJwksUri(e.target.value)}
            />
          </div>
          <RadioCards<ConnectedClientAccess>
            name="idp_max_access"
            legend={ui("Most access it can give")}
            value={maxAccess}
            onChange={setMaxAccess}
            options={[
              {
                value: "read_and_run",
                label: "Read and run",
                hint: "A client can still ask for less with scope mcp:read.",
              },
              {
                value: "read_only",
                label: "Read only",
                hint: "Read-only tools and commands, whatever the client asks for.",
              },
            ]}
          />
          {create.error && (
            <p className="text-sm text-destructive">
              {ui("The provider could not be added:")} {create.error.message}
            </p>
          )}
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>
            {ui("Cancel")}
          </Button>
          <Button onClick={save} disabled={create.isPending || !name.trim() || !issuer.trim()}>
            {create.isPending ? ui("Saving…") : ui("Add")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
