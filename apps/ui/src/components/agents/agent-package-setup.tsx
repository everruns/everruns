"use client";

import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import Form from "@rjsf/core";
import validator from "@rjsf/validator-ajv8";
import type {
  RJSFSchema,
  FieldProps,
  ObjectFieldTemplateProps,
  DescriptionFieldProps,
} from "@rjsf/utils";
import Link from "next/link";
import { api } from "@/lib/api/client";
import type { PackageSetup, PackageRequirement } from "@/lib/api/agents";
import { useUiTranslations } from "@/providers/locale-provider";
import { Button } from "@/components/ui/button";
import { CAPABILITY_CONFIG_WIDGETS, FieldTemplate } from "./capability-settings-editor";
import { useAgentGitHub, useGitHubRepositories } from "@/hooks/use-agent-github";
import { ConnectGitHubButton } from "./connect-github-button";
import { Checkbox } from "@/components/ui/checkbox";
import { useTextPageFormDraft } from "@/components/chat-mode/use-text-page-form-draft";
import { Textarea } from "@/components/ui/textarea";
import { useAgents } from "@/hooks/use-agents";
import { useOrg } from "@/providers/org-provider";
import { queryKeys } from "@/lib/query-keys";
import { usePolicies } from "@/hooks/use-policies";
import {
  Select,
  SelectTrigger,
  SelectContent,
  SelectValue,
  SelectItem,
} from "@/components/ui/select";

interface SetupState {
  setup: PackageSetup;
  answers: Record<string, unknown>;
  revision: number;
  completed: boolean;
  started: boolean;
  provenance: {
    workers?: { id: string; name: string; service_identity_id?: string }[];
    linked_workers?: { id: string; name: string; service_identity_id?: string }[];
  };
  service_identity_id?: string;
  requirements: PackageRequirement[];
}

function SetupObjectTemplate({ properties, title, description }: ObjectFieldTemplateProps) {
  return (
    <div className="space-y-5">
      {title && <h3 className="font-medium">{title}</h3>}
      {description && <div className="text-sm text-muted-foreground">{description}</div>}
      {properties.map((property) => (
        <div key={property.name}>{property.content}</div>
      ))}
    </div>
  );
}

function SetupDescriptionTemplate({ id, description }: DescriptionFieldProps) {
  return description ? (
    <p id={id} className="text-sm text-muted-foreground">
      {description}
    </p>
  ) : null;
}

export function AgentPackageSetup({ agentId }: { agentId: string }) {
  const { currentOrg } = useOrg();
  // THREAT[TM-TENANT-001]: never reuse answers or form drafts across organizations.
  return currentOrg ? (
    <SetupForm
      key={`${currentOrg.public_id}:${agentId}`}
      agentId={agentId}
      orgId={currentOrg.public_id}
    />
  ) : null;
}

function SetupForm({ agentId, orgId }: { agentId: string; orgId: string }) {
  const ui = useUiTranslations();
  const { can } = usePolicies("agents");
  const canManage = can("agent.manage");
  const client = useQueryClient();
  const key = ["agent-package-setup", orgId, agentId];
  const route = `/v1/platform/agents/${encodeURIComponent(agentId)}/setup`;
  const { data, error, isLoading } = useQuery({
    queryKey: key,
    queryFn: async ({ signal }) => (await api.get<SetupState>(route, { signal })).data,
    retry: false,
  });
  const [draft, setDraft] = useState<Record<string, unknown> | null>(null);
  const [revision, setRevision] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [confirmed, setConfirmed] = useState(false);
  const form = useTextPageFormDraft({
    fields: ["answers_json"] as const,
    values: { answers_json: JSON.stringify(draft ?? data?.answers ?? {}) },
    apply: ({ answers_json }) => {
      const values: unknown = JSON.parse(answers_json);
      const properties = data?.setup.inputs.properties as Record<string, unknown> | undefined;
      if (
        !values ||
        typeof values !== "object" ||
        Array.isArray(values) ||
        answers_json.length > 64 * 1024 ||
        Object.keys(values).some((key) => !properties || !Object.hasOwn(properties, key))
      ) {
        throw new Error("Invalid setup answers");
      }
      setRevision(revision ?? data?.revision ?? null);
      setDraft(values as Record<string, unknown>);
    },
    entityId: agentId,
    entityType: "agent_setup",
    label: ui("Setup"),
    baseline: String(data?.revision ?? "loading"),
    dirty: draft !== null,
    writable: canManage && !busy && !data?.completed,
    enabled: !!data && !data.completed,
  });
  if (isLoading) return <p>{ui("Loading…")}</p>;
  if (error || !data)
    return <p role="alert">{ui("Unable to load setup. Reload and try again.")}</p>;
  const refresh = () =>
    Promise.all([
      client.invalidateQueries({ queryKey: queryKeys.agents.all }),
      client.invalidateQueries({ queryKey: queryKeys.agents.detail(agentId) }),
      client.invalidateQueries({ queryKey: queryKeys.agentChannels.all(agentId) }),
    ]);
  const save = async (finish: boolean) => {
    if (!canManage || form.blocked) return;
    setBusy(true);
    setFailure(null);
    try {
      const response = await api.put<SetupState>(route, {
        revision: revision ?? data.revision,
        answers: draft ?? data.answers,
        finish,
      });
      client.setQueryData(key, response.data);
      setDraft(null);
      setRevision(null);
      await refresh();
    } catch (caught) {
      setFailure(caught instanceof Error ? caught.message : ui("Unable to save setup."));
    } finally {
      setBusy(false);
    }
  };
  const start = async () => {
    if (!canManage) return;
    setBusy(true);
    setFailure(null);
    try {
      const result = await api.post<SetupState>(`${route}/start`, {
        revision: data.revision,
        confirm_unchecked: confirmed,
      });
      client.setQueryData(key, result.data);
      await refresh();
    } catch (caught) {
      setFailure(caught instanceof Error ? caught.message : ui("Unable to save setup."));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="space-y-4">
      {form.notice}
      {data.setup.guidance && <p className="whitespace-pre-wrap">{data.setup.guidance}</p>}
      {!data.completed && (
        <>
          <Link href={`/agents/${agentId}?tab=integrations`} className="block underline">
            {ui("Channels and triggers")}
          </Link>
          <Link href="/harnesses" className="block underline">
            {ui("Harnesses")}
          </Link>
          {canManage && data.requirements.some((r) => r.kind === "github_app") && (
            <GitHubSetup agentId={agentId} returnTo={`/agents/${agentId}/setup`} />
          )}
        </>
      )}
      {data.completed ? (
        <>
          <p>
            {data.started
              ? ui("Agent setup is complete.")
              : ui(
                  "Configuration saved. The agent is paused. Connect its channels and review its schedules before starting.",
                )}
          </p>
          <Link href={`/agents/${agentId}?tab=integrations`} className="underline">
            {ui("Channels and triggers")}
          </Link>
          {data.service_identity_id && (
            <Link href={`/virtual-users/${data.service_identity_id}`} className="block underline">
              {ui("Service account")}
            </Link>
          )}
          {!data.started && (
            <>
              {canManage && data.requirements.some((r) => r.kind === "github_app") && (
                <GitHubSetup agentId={agentId} returnTo={`/agents/${agentId}/setup`} />
              )}
              {[...(data.provenance.workers ?? []), ...(data.provenance.linked_workers ?? [])].map(
                (worker) => (
                  <div key={worker.id} className="space-y-2">
                    <Link className="underline" href={`/agents/${worker.id}`}>
                      {worker.name}
                    </Link>
                    {worker.service_identity_id && (
                      <Link
                        className="block underline"
                        href={`/virtual-users/${worker.service_identity_id}`}
                      >
                        {ui("Service account")}
                      </Link>
                    )}
                    {canManage &&
                      data.requirements.some(
                        (r) => r.kind === "github_app" && r.name.startsWith(`${worker.name}:`),
                      ) && (
                        <GitHubSetup agentId={worker.id} returnTo={`/agents/${agentId}/setup`} />
                      )}
                  </div>
                ),
              )}
              {data.requirements.some((r) => r.status === "unchecked") && (
                <label className="flex items-center gap-2">
                  <Checkbox
                    disabled={!canManage}
                    checked={confirmed}
                    onCheckedChange={(value) => setConfirmed(value === true)}
                  />
                  {ui("I configured the required secrets using secure setup.")}
                </label>
              )}
              <Button
                disabled={
                  busy ||
                  !canManage ||
                  data.requirements.some(
                    (r) => r.status === "missing" || (r.status === "unchecked" && !confirmed),
                  )
                }
                onClick={() => void start()}
              >
                {ui("Start agent")}
              </Button>
            </>
          )}
        </>
      ) : (
        <Form
          schema={data.setup.inputs as RJSFSchema}
          validator={validator}
          experimental_defaultFormStateBehavior={{ arrayMinItems: { populate: "never" } }}
          formData={draft ?? data.answers}
          disabled={!canManage || busy || form.blocked}
          showErrorList="top"
          widgets={CAPABILITY_CONFIG_WIDGETS}
          templates={{
            FieldTemplate,
            ObjectFieldTemplate: SetupObjectTemplate,
            DescriptionFieldTemplate: SetupDescriptionTemplate,
          }}
          fields={{ repositoryNames: RepositoryNamesField, agentNames: AgentNamesField }}
          formContext={{ agentId }}
          uiSchema={Object.fromEntries(
            Object.entries(
              (data.setup.inputs.properties ?? {}) as Record<string, Record<string, unknown>>,
            )
              .filter(([, property]) =>
                ["github.repositories", "agents"].includes(String(property?.["x-everruns-picker"])),
              )
              .map(([name, property]) => [
                name,
                {
                  "ui:field":
                    property["x-everruns-picker"] === "agents" ? "agentNames" : "repositoryNames",
                },
              ]),
          )}
          onChange={({ formData }) => {
            setRevision(revision ?? data.revision);
            setDraft(formData ?? {});
          }}
          onSubmit={() => void save(true)}
        >
          <div className="flex flex-wrap gap-2">
            <Button
              type="button"
              variant="outline"
              disabled={!canManage || busy || form.blocked}
              onClick={() => void save(false)}
            >
              {ui("Save for later")}
            </Button>
            <Button type="submit" disabled={!canManage || busy || form.blocked}>
              {ui("Finish setup")}
            </Button>
          </div>
        </Form>
      )}
      {data.requirements.length > 0 && (
        <ul className="space-y-2">
          {data.requirements.map((r) => (
            <li key={`${r.kind}:${r.name}`}>
              <span className="font-medium">{r.name}</span>: {r.status}
            </li>
          ))}
        </ul>
      )}
      {failure && (
        <p role="alert" className="text-destructive">
          {failure}
        </p>
      )}
    </div>
  );
}

function RepositoryNamesField({
  formData = [],
  onChange,
  fieldPathId,
  registry,
  disabled,
}: FieldProps) {
  const agentId = registry.formContext.agentId as string;
  const [input, setInput] = useState({ text: formData.join("\n"), values: formData });
  const { data: github } = useAgentGitHub(agentId);
  const { data: repositories } = useGitHubRepositories(github?.identity_id, !!github?.connected);
  if (!repositories?.length)
    return (
      <Textarea
        id={fieldPathId.$id}
        disabled={disabled}
        value={
          JSON.stringify(input.values) === JSON.stringify(formData)
            ? input.text
            : formData.join("\n")
        }
        placeholder="owner/repository"
        onChange={(event) => {
          const text = event.target.value;
          const values = text
            .split("\n")
            .map((line: string) => line.trim())
            .filter(Boolean);
          setInput({ text, values });
          onChange(values, fieldPathId.path);
        }}
      />
    );
  return (
    <div className="space-y-2">
      {[...new Set([...formData, ...repositories.map((repository) => repository.full_name)])].map(
        (name) => (
          <label key={name} className="flex items-center gap-2">
            <Checkbox
              disabled={disabled}
              checked={formData.includes(name)}
              onCheckedChange={(checked) =>
                onChange(
                  checked
                    ? [...formData, name]
                    : formData.filter((value: string) => value !== name),
                  fieldPathId.path,
                )
              }
            />
            {name}
          </label>
        ),
      )}
    </div>
  );
}

function AgentNamesField({ formData = [], onChange, fieldPathId, registry, disabled }: FieldProps) {
  const ui = useUiTranslations();
  const { data: agents = [] } = useAgents();
  return (
    <Select
      value={formData[0] ?? ""}
      disabled={disabled}
      onValueChange={(value) => onChange(value ? [value] : [], fieldPathId.path)}
    >
      <SelectTrigger id={fieldPathId.$id}>
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        <SelectItem value="">{ui("Default")}</SelectItem>
        {agents
          .filter(
            (agent) =>
              agent.id !== registry.formContext.agentId &&
              agent.status === "active" &&
              !agent.tags?.includes("setup:pending"),
          )
          .map((agent) => (
            <SelectItem key={agent.id} value={agent.name}>
              {agent.display_name || agent.name}
            </SelectItem>
          ))}
      </SelectContent>
    </Select>
  );
}

function GitHubSetup({ agentId, returnTo }: { agentId: string; returnTo: string }) {
  const { data: github } = useAgentGitHub(agentId);
  return <ConnectGitHubButton agentId={agentId} status={github} returnTo={returnTo} />;
}
