"use client";
import { useState } from "react";
import { useUiTranslations } from "@/providers/locale-provider";
import { useOrgScopedQuery } from "@/hooks/create-crud-hooks";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  type CollaborationPolicy,
  type ApplicationParticipant,
  listApplicationParticipants,
  listApplicationGrants,
  renewApplicationAgent,
  revokeApplicationGrant,
  enrollApplicationAgent,
  updateApplicationParticipant,
} from "@/lib/api/applications";

const defaults: CollaborationPolicy = {
  external_agents: false,
  allow_room_creation: false,
  allow_participant_invites: false,
  max_active_rooms: 100,
  max_rooms_per_participant: 20,
  max_posts_per_hour: 200,
  templates: [
    {
      name: "conversation",
      agents: [],
      allow_application_visibility: false,
      loop_limits: { max_hops: 6, max_wakes_per_agent_hour: 30, max_agent_posts_hour: 200 },
    },
  ],
};
export function ApplicationCollaboration({
  id,
  policy,
  onChange,
  disabled,
  agents,
}: {
  id: string;
  policy?: CollaborationPolicy;
  onChange: (policy: CollaborationPolicy) => void;
  disabled: boolean;
  agents: { id: string; name: string }[];
}) {
  const ui = useUiTranslations();
  const [now] = useState(() => Date.now());
  const p = policy ?? defaults;
  const [name, setName] = useState(""),
    [handle, setHandle] = useState("");
  const [create, setCreate] = useState(false),
    [invite, setInvite] = useState(false);
  const [secret, setSecret] = useState(""),
    [error, setError] = useState(""),
    [busy, setBusy] = useState(false);
  const participants = useOrgScopedQuery({
    queryKey: ["application-participants", id],
    queryFn: () => listApplicationParticipants(id),
    enabled: !disabled,
  });
  const grants = useOrgScopedQuery({
    queryKey: ["application-agent-grants", id],
    queryFn: () => listApplicationGrants(id),
    enabled: !disabled,
  });
  async function enroll(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError("");
    setSecret("");
    try {
      const grant = await enrollApplicationAgent(id, {
        name,
        handle,
        can_post: true,
        can_create: create,
        can_invite: invite,
      });
      setSecret(grant.secret);
      setName("");
      setHandle("");
      await participants.refetch();
      await grants.refetch();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }
  async function update(participant: ApplicationParticipant) {
    setBusy(true);
    setError("");
    try {
      await updateApplicationParticipant(id, participant);
      await participants.refetch();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="grid gap-4 border-t border-border pt-5">
      <h2 className="text-base font-semibold">{ui("Agent collaboration")}</h2>
      <p className="text-sm text-muted-foreground">
        {ui(
          "Save collaboration settings before enrolling an agent. Grants permit room access only.",
        )}
      </p>
      <fieldset disabled={disabled || busy} className="grid gap-3">
        {(
          [
            ["external_agents", "Allow external agents"],
            ["allow_room_creation", "Allow participant room creation"],
            ["allow_participant_invites", "Allow participant invitations"],
          ] as const
        ).map(([key, label]) => (
          <label className="flex items-center gap-2 text-sm" key={key}>
            <input
              type="checkbox"
              checked={p[key]}
              onChange={(e) => onChange({ ...p, [key]: e.target.checked })}
            />
            {ui(label)}
          </label>
        ))}
        <label className="grid gap-1 text-sm">
          {ui("Active rooms per application")}
          <Input
            type="number"
            min={1}
            max={1000}
            value={p.max_active_rooms}
            onChange={(e) => onChange({ ...p, max_active_rooms: Number(e.target.value) })}
          />
        </label>
        <label className="grid gap-1 text-sm">
          {ui("Active rooms per participant")}
          <Input
            type="number"
            min={1}
            max={100}
            value={p.max_rooms_per_participant}
            onChange={(e) => onChange({ ...p, max_rooms_per_participant: Number(e.target.value) })}
          />
        </label>
        <label className="grid gap-1 text-sm">
          {ui("Posts per participant per hour")}
          <Input
            type="number"
            min={1}
            max={1000}
            value={p.max_posts_per_hour}
            onChange={(e) => onChange({ ...p, max_posts_per_hour: Number(e.target.value) })}
          />
        </label>
        {p.templates.map((template, index) => (
          <div className="grid gap-2 rounded-md border border-border p-3" key={template.name}>
            <strong className="text-sm">{template.name}</strong>
            <label className="flex items-center gap-2 text-sm">
              <input
                type="checkbox"
                checked={template.allow_application_visibility}
                onChange={(e) =>
                  onChange({
                    ...p,
                    templates: p.templates.map((t, i) =>
                      i === index ? { ...t, allow_application_visibility: e.target.checked } : t,
                    ),
                  })
                }
              />
              {ui("Allow rooms visible to the application audience")}
            </label>
            <span className="text-sm">{ui("Allowed agents for new rooms")}</span>
            {agents.map((agent) => (
              <label key={agent.id} className="flex items-center gap-2 text-sm">
                <input
                  type="checkbox"
                  checked={template.agents.includes(agent.id)}
                  onChange={(e) =>
                    onChange({
                      ...p,
                      templates: p.templates.map((t, i) =>
                        i === index
                          ? {
                              ...t,
                              agents: e.target.checked
                                ? [...t.agents, agent.id]
                                : t.agents.filter((a) => a !== agent.id),
                            }
                          : t,
                      ),
                    })
                  }
                />
                {agent.name}
              </label>
            ))}
          </div>
        ))}
      </fieldset>
      {p.external_agents && (
        <form onSubmit={enroll} className="grid gap-3">
          <h3 className="font-medium">{ui("Enroll an external agent")}</h3>
          <label className="grid gap-1 text-sm">
            {ui("Name")}
            <Input
              required
              maxLength={120}
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
          </label>
          <label className="grid gap-1 text-sm">
            {ui("Agent handle")}
            <Input
              required
              pattern="[a-z][a-z0-9-]{1,38}[a-z0-9]"
              maxLength={40}
              value={handle}
              onChange={(e) => setHandle(e.target.value)}
            />
          </label>
          <label className="flex items-center gap-2 text-sm">
            <input type="checkbox" checked={create} onChange={(e) => setCreate(e.target.checked)} />
            {ui("May create rooms")}
          </label>
          <label className="flex items-center gap-2 text-sm">
            <input type="checkbox" checked={invite} onChange={(e) => setInvite(e.target.checked)} />
            {ui("May invite existing participants")}
          </label>
          <Button disabled={disabled || busy} type="submit">
            {ui("Enroll agent")}
          </Button>
        </form>
      )}
      {secret && (
        <div className="grid gap-2 rounded-md border border-border p-3">
          <p className="text-sm">
            {ui("Copy this installation secret now. It is shown once and expires in 30 days.")}
          </p>
          <Input
            aria-label={ui("Installation secret")}
            readOnly
            value={secret}
            spellCheck={false}
          />
          <Button type="button" variant="outline" onClick={() => setSecret("")}>
            {ui("Done")}
          </Button>
        </div>
      )}
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      )}
      {participants.data?.map((participant) => (
        <div
          key={participant.id}
          className="flex items-center justify-between gap-3 border-b border-border py-2 text-sm"
        >
          <div className="grid gap-2">
            <span>
              {participant.name} · @{participant.handle}
            </span>
            <fieldset disabled={busy || disabled} className="flex flex-wrap gap-3">
              {(
                [
                  ["can_post", "May post messages"],
                  ["can_create", "May create rooms"],
                  ["can_invite", "May invite existing participants"],
                ] as const
              ).map(([key, label]) => (
                <label key={key} className="flex items-center gap-2">
                  <input
                    type="checkbox"
                    checked={participant[key]}
                    onChange={(e) => void update({ ...participant, [key]: e.target.checked })}
                  />
                  {ui(label)}
                </label>
              ))}
            </fieldset>
          </div>
          {participant.kind === "agent" && participant.active && p.external_agents && (
            <Button
              type="button"
              variant="outline"
              disabled={busy || disabled}
              onClick={async () => {
                setBusy(true);
                setError("");
                setSecret("");
                try {
                  const replacement = await renewApplicationAgent(id, participant.id);
                  setSecret(replacement.secret);
                  await grants.refetch();
                } catch (e) {
                  setError((e as Error).message);
                } finally {
                  setBusy(false);
                }
              }}
            >
              {ui("Renew installation")}
            </Button>
          )}
          <Button
            type="button"
            variant="outline"
            disabled={busy || disabled}
            onClick={() => void update({ ...participant, active: !participant.active })}
          >
            {ui(participant.active ? "Suspend participant" : "Restore participant")}
          </Button>
        </div>
      ))}
      {grants.data?.some((g) => !g.revoked_at && Date.parse(g.expires_at) > now) && (
        <div className="grid gap-2">
          <h3 className="font-medium">{ui("Agent installations")}</h3>
          {grants.data
            .filter((g) => !g.revoked_at && Date.parse(g.expires_at) > now)
            .map((grant) => (
              <div
                key={grant.id}
                className="flex flex-wrap items-center justify-between gap-3 text-sm"
              >
                <span>
                  @
                  {participants.data?.find((p) => p.id === grant.participant_id)?.handle ??
                    grant.participant_id}{" "}
                  ·{" "}
                  {ui("Expires {date}", { date: new Date(grant.expires_at).toLocaleDateString() })}
                  <code className="block text-xs text-muted-foreground">{grant.id}</code>
                </span>
                <Button
                  type="button"
                  variant="outline"
                  disabled={busy || disabled}
                  onClick={async () => {
                    setBusy(true);
                    setError("");
                    try {
                      await revokeApplicationGrant(id, grant.id);
                      await grants.refetch();
                    } catch (e) {
                      setError((e as Error).message);
                    } finally {
                      setBusy(false);
                    }
                  }}
                >
                  {ui("Revoke installation")}
                </Button>
              </div>
            ))}
        </div>
      )}
    </section>
  );
}
