"use client";

import { useCallback, useMemo } from "react";
import { isSystemCapability } from "@/lib/agent-runtime";
import type { Capability, CapabilityId, AgentCapabilityConfig } from "@/lib/api/types";
import { useCapabilityDependencies } from "./use-capability-dependencies";
import { CapabilityDialog } from "./capability-dialog";
import { SelectedCapabilityList } from "./selected-capability-list";

interface CapabilitySelectorProps {
  /** All available capabilities */
  capabilities: Capability[];
  /** Currently selected capabilities with configs (order matters) */
  selected: AgentCapabilityConfig[];
  /** Callback when selection changes */
  onChange: (selected: AgentCapabilityConfig[]) => void;
  /** Whether the selector is disabled */
  disabled?: boolean;
  /** Label for the component */
  label?: string;
  /** Tighter rows for the agent page's narrow column. */
  compact?: boolean;
  /**
   * Leave system capabilities out of the picker and the list (the agent page
   * edits them in Advanced · Runtime). Their entries stay in `selected`.
   */
  hideSystem?: boolean;
}

/**
 * A searchable, category-grouped capability selector designed for hundreds of capabilities.
 * Selected capabilities can be reordered. Uses a dialog for selection.
 * Automatically handles capability dependencies.
 */
export function CapabilitySelector({
  capabilities: allCapabilities,
  selected: allSelected,
  onChange: onAllChange,
  disabled,
  label = "Capabilities",
  compact = false,
  hideSystem = false,
}: CapabilitySelectorProps) {
  const systemIds = useMemo(
    () =>
      new Set(
        hideSystem
          ? allCapabilities.filter((cap) => isSystemCapability(cap)).map((cap) => cap.id as string)
          : [],
      ),
    [allCapabilities, hideSystem],
  );
  const capabilities = useMemo(
    () =>
      systemIds.size ? allCapabilities.filter((cap) => !systemIds.has(cap.id)) : allCapabilities,
    [allCapabilities, systemIds],
  );
  const selected = useMemo(
    () => (systemIds.size ? allSelected.filter((cap) => !systemIds.has(cap.ref)) : allSelected),
    [allSelected, systemIds],
  );
  const onChange = useCallback(
    (next: AgentCapabilityConfig[]) =>
      onAllChange(
        systemIds.size ? [...next, ...allSelected.filter((cap) => systemIds.has(cap.ref))] : next,
      ),
    [onAllChange, allSelected, systemIds],
  );
  const { selectedIds, getCapability, getAllDependencies, getDependents, canRemove } =
    useCapabilityDependencies({ capabilities, selected });

  // Handle toggling a capability (with automatic dependency handling)
  const handleToggle = useCallback(
    (capabilityId: CapabilityId, checked: boolean) => {
      if (checked) {
        // Add capability and its dependencies with empty configs
        const deps = getAllDependencies(capabilityId);
        const existingIds = new Set(selected.map((c) => c.ref));
        const toAdd: AgentCapabilityConfig[] = [];

        // Add dependencies first
        for (const depId of deps) {
          if (!existingIds.has(depId)) {
            toAdd.push({ ref: depId, config: {} });
          }
        }
        // Add the capability itself
        if (!existingIds.has(capabilityId)) {
          toAdd.push({ ref: capabilityId, config: {} });
        }

        onChange([...selected, ...toAdd]);
      } else {
        // Remove capability if no dependents require it
        if (canRemove(capabilityId)) {
          onChange(selected.filter((c) => c.ref !== capabilityId));
        }
      }
    },
    [selected, onChange, getAllDependencies, canRemove],
  );

  const handleRemove = useCallback(
    (capabilityId: CapabilityId) => {
      if (canRemove(capabilityId)) {
        onChange(selected.filter((c) => c.ref !== capabilityId));
      }
    },
    [selected, onChange, canRemove],
  );

  const handleConfigChange = useCallback(
    (capabilityId: CapabilityId, newConfig: Record<string, unknown>) => {
      onChange(selected.map((c) => (c.ref === capabilityId ? { ...c, config: newConfig } : c)));
    },
    [selected, onChange],
  );

  const moveUp = useCallback(
    (index: number) => {
      if (index === 0) return;
      const newSelected = [...selected];
      [newSelected[index - 1], newSelected[index]] = [newSelected[index], newSelected[index - 1]];
      onChange(newSelected);
    },
    [selected, onChange],
  );

  const moveDown = useCallback(
    (index: number) => {
      if (index === selected.length - 1) return;
      const newSelected = [...selected];
      [newSelected[index], newSelected[index + 1]] = [newSelected[index + 1], newSelected[index]];
      onChange(newSelected);
    },
    [selected, onChange],
  );

  return (
    <div className={compact ? "space-y-1.5" : "space-y-3"}>
      <div className="flex items-center justify-between gap-2">
        <span
          className={compact ? "text-xs font-medium text-muted-foreground" : "text-sm font-medium"}
        >
          {label}
        </span>
        <CapabilityDialog
          capabilities={capabilities}
          selectedIds={selectedIds}
          disabled={disabled}
          getCapability={getCapability}
          getDependents={getDependents}
          onToggle={handleToggle}
        />
      </div>

      <SelectedCapabilityList
        selected={selected}
        disabled={disabled}
        getCapability={getCapability}
        getDependents={getDependents}
        onRemove={handleRemove}
        onConfigChange={handleConfigChange}
        onMoveUp={moveUp}
        onMoveDown={moveDown}
        compact={compact}
      />
    </div>
  );
}
