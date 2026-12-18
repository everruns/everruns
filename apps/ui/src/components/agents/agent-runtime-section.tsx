"use client";

// Advanced · Runtime on the agent page: the system capabilities the harness
// supplies (compaction, tool search, repair, limits), collapsed by default.
// Each row can be reconfigured or switched off for this agent, except locked
// ones; model-specific ones follow the model and are read-only. The state
// lives in the agent's own capability list (see lib/agent-runtime.ts).

import { useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { ChevronDown, ChevronRight, Lock, Pencil } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { previewAgent } from "@/lib/api/agents";
import type { AgentCapabilityConfig, Capability } from "@/lib/api/types";
import {
  RUNTIME_GROUPS,
  isSystemCapability,
  resetRuntime,
  runtimeState,
  setRuntimeConfig,
  setRuntimeEnabled,
} from "@/lib/agent-runtime";
import {
  localizedCapabilityName,
  capabilitySummary,
  localizedCapabilityDescription,
} from "@/lib/capability-localization";
import { useLocale, useUiTranslations } from "@/providers/locale-provider";
import { CapabilitySettingsEditor, hasCapabilitySettings } from "./capability-settings-editor";

interface AgentRuntimeSectionProps {
  capabilities: Capability[];
  /** The agent's own capability list (draft). */
  selected: AgentCapabilityConfig[];
  /** The harness preset (name) the agent runs on; its capabilities are the inherited state. */
  harness?: string | null;
  readOnly: boolean;
  onChange: (next: AgentCapabilityConfig[]) => void;
}

export function AgentRuntimeSection(props: AgentRuntimeSectionProps) {
  // Nothing to show (and nothing to fetch) when the catalog marks no system
  // capabilities, as with servers older than the tier field.
  if (!props.capabilities.some((capability) => isSystemCapability(capability))) return null;
  return <RuntimeSection {...props} />;
}

function RuntimeSection({
  capabilities,
  selected,
  harness,
  readOnly,
  onChange,
}: AgentRuntimeSectionProps) {
  const ui = useUiTranslations();
  const { displayLocale } = useLocale();
  const [open, setOpen] = useState(false);
  const [editing, setEditing] = useState<string | null>(null);

  const harnessPreview = useQuery({
    // Harness ids are global, so the key needs no organization.
    queryKey: ["agent-runtime-harness", harness],
    queryFn: () =>
      previewAgent({
        harness: harness ?? undefined,
        system_prompt: "",
        capabilities: [],
      }),
    enabled: open && !!harness,
    staleTime: 60_000,
    retry: false,
  });
  const harnessCapabilities = harnessPreview.data?.harness_capabilities ?? [];

  const system = useMemo(
    () => capabilities.filter((capability) => isSystemCapability(capability)),
    [capabilities],
  );
  const systemIds = useMemo(() => new Set(system.map((capability) => capability.id)), [system]);
  const changedCount = selected.filter((entry) => systemIds.has(entry.ref)).length;
  const groups = useMemo(() => {
    const byId = new Map(system.map((capability) => [capability.id as string, capability]));
    const listed = new Set(RUNTIME_GROUPS.flatMap((group) => group.ids));
    const result = RUNTIME_GROUPS.map((group) => ({
      label: group.label,
      items: group.ids.flatMap((id) => byId.get(id) ?? []),
    }));
    const rest = system.filter((capability) => !listed.has(capability.id));
    if (rest.length) result.push({ label: "Other", items: rest });
    return result.filter((group) => group.items.length > 0);
  }, [system]);

  return (
    <div className="border-t pt-3">
      <button
        type="button"
        className="flex w-full items-center gap-1.5 text-left text-xs font-medium text-muted-foreground hover:text-foreground"
        onClick={() => setOpen(!open)}
        aria-expanded={open}
      >
        {open ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
        <span className="flex-1">{ui("Advanced · Runtime")}</span>
        {changedCount > 0 && (
          <Badge variant="accent">{ui("{value0} changed", { value0: changedCount })}</Badge>
        )}
      </button>
      {!open && (
        <p className="mt-1 pl-5 text-xs text-muted-foreground">
          {ui("Loop behaviour every harness includes: compaction, caching, tool handling, limits.")}
        </p>
      )}
      {open && (
        <div className="mt-2 flex flex-col border bg-background">
          <div className="flex items-center gap-2 border-b px-3 py-2">
            <p className="flex-1 text-xs text-muted-foreground">
              {ui("Included in every harness. Change a setting or switch one off for this agent.")}
            </p>
            {!readOnly && changedCount > 0 && (
              <Button
                variant="ghost"
                size="sm"
                className="h-6 px-1.5 text-xs"
                onClick={() => onChange(resetRuntime(selected, systemIds))}
              >
                {ui("Reset all")}
              </Button>
            )}
          </div>
          {groups.map((group) => (
            <div key={group.label} className="border-b px-3 py-2 last:border-b-0">
              <div className="mb-1 text-[11px] font-semibold uppercase tracking-wide text-muted-foreground">
                {ui(group.label)}
              </div>
              <ul className="flex flex-col">
                {group.items.map((capability) => {
                  const state = runtimeState(capability.id, selected, harnessCapabilities);
                  const name = localizedCapabilityName(capability, displayLocale);
                  const fixed = Boolean(capability.locked || capability.follows_model);
                  const editable = !readOnly && !fixed && hasCapabilitySettings(capability);
                  return (
                    <li key={capability.id} className="flex flex-col py-1">
                      <div className="flex items-center gap-2">
                        <div className="min-w-0 flex-1">
                          <div className="flex items-center gap-1.5 text-[13px]">
                            <span className="truncate">{name}</span>
                            {state.changed && <Badge variant="accent">{ui("Changed")}</Badge>}
                            {capability.locked && (
                              <Lock
                                className="size-3 text-muted-foreground"
                                aria-label={ui("Always on")}
                              />
                            )}
                          </div>
                          <div className="truncate text-xs text-muted-foreground">
                            {capability.follows_model
                              ? ui("Follows the model")
                              : capabilitySummary(
                                  localizedCapabilityDescription(capability, displayLocale),
                                )}
                          </div>
                        </div>
                        {editable && state.on && (
                          <Button
                            variant="ghost"
                            size="sm"
                            className="h-6 px-1.5 text-xs text-muted-foreground"
                            aria-label={ui("Edit {value0}", { value0: name })}
                            onClick={() =>
                              setEditing(editing === capability.id ? null : capability.id)
                            }
                          >
                            <Pencil className="size-3" />
                          </Button>
                        )}
                        <Switch
                          checked={capability.locked ? true : state.on}
                          disabled={readOnly || fixed}
                          aria-label={name}
                          onCheckedChange={(checked: boolean) =>
                            onChange(
                              setRuntimeEnabled(selected, capability.id, checked, state.inHarness),
                            )
                          }
                        />
                      </div>
                      {editing === capability.id && state.on && (
                        <div className="mt-1 border-t pt-2">
                          <CapabilitySettingsEditor
                            capability={capability}
                            config={state.config}
                            onChange={(config) =>
                              onChange(setRuntimeConfig(selected, capability.id, config))
                            }
                          />
                        </div>
                      )}
                    </li>
                  );
                })}
              </ul>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
