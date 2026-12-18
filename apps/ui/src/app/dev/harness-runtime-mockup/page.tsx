"use client";

/**
 * Dev page: harness + runtime mockup (design review only, not wired).
 *
 * Shows the proposed agent configuration with code-only harnesses
 * (Conversation, Worker, Coding), the system capabilities hidden behind a
 * collapsed Advanced → Runtime section, and a capability picker that no longer
 * lists system capabilities. Static data: the Housekeeping agent.
 */

import { useState } from "react";
import { DevPageShell } from "@/app/dev/_components/dev-page-shell";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { ChevronDown, ChevronRight, Lock, Pencil, Plus, Search, Check } from "lucide-react";
import { cn } from "@/lib/utils";

const HARNESSES = [
  { name: "Conversation", work: "Talks with a person", sandbox: "Optional" },
  { name: "Worker", work: "Carries out a task on its own", sandbox: "Optional" },
  { name: "Coding", work: "A Worker for code", sandbox: "Required" },
];

const INCLUDED_WORKER = [
  "Files",
  "Memory",
  "Dreaming",
  "Todo list",
  "Session tasks",
  "Web search",
  "Web fetch",
  "Bashkit shell",
];

const AGENT_ADDED = [
  "Threads",
  "Coordinator",
  "Schedules",
  "Shell code mode",
  "Reactions",
  "Guardrails",
  "Web citations",
  "GitHub",
];

type RuntimeItem = {
  name: string;
  value: string;
  on: boolean;
  locked?: boolean;
  changed?: boolean;
  model?: boolean;
};

const RUNTIME: { group: string; items: RuntimeItem[] }[] = [
  {
    group: "Context",
    items: [
      { name: "Compaction", value: "Auto · 64k budget · cost control", on: true, changed: true },
      { name: "Prompt caching", value: "Provider default", on: true },
      { name: "Tool output persistence", value: "Over 20 KB saved to files", on: true },
      { name: "Tool output distillation", value: "On", on: true },
      { name: "Output truncation", value: "Retry with notice", on: true },
    ],
  },
  {
    group: "Tool handling",
    items: [
      { name: "Tool-call repair", value: "Up to 2 reprompts", on: true, locked: true },
      { name: "Error disclosure", value: "Show tool errors to the model", on: true, locked: true },
      { name: "Loop detection", value: "Warn after 3 repeats", on: true },
      { name: "Progress guard", value: "Off", on: false },
      { name: "Parallel tool calls", value: "Prefer", on: true },
      { name: "Tool search", value: "Auto (hosted when the model has it)", on: true },
    ],
  },
  {
    group: "Model specific",
    items: [
      { name: "Claude message threads", value: "Claude models only", on: true, model: true },
      { name: "Native async tools", value: "Claude models only", on: true, model: true },
      { name: "Gemini stateless", value: "Gemini models only", on: false, model: true },
      {
        name: "Provider server tools",
        value: "OpenAI and OpenRouter only",
        on: false,
        model: true,
      },
    ],
  },
  {
    group: "Budgets and limits",
    items: [
      { name: "Budgeting", value: "Show remaining budget", on: true },
      { name: "Self budget", value: "On", on: true },
      { name: "Auto-continue after usage limit", value: "On", on: true },
    ],
  },
  {
    group: "Session context",
    items: [
      { name: "Message timestamps", value: "On", on: true },
      { name: "Current time", value: "America/Chicago", on: true },
      { name: "Channel thread context", value: "Slack sessions", on: true },
      { name: "Tool narration", value: "On", on: true },
      { name: "Automatic session titles", value: "On", on: true },
    ],
  },
  {
    group: "Loaders and commands",
    items: [
      { name: "AGENTS.md", value: "Workspace instructions", on: true },
      { name: "Skills", value: "From workspace and plugins", on: true },
      { name: "Plugins", value: "All approved", on: true },
      { name: "System commands", value: "/compact, /btw", on: true },
    ],
  },
];

const PICKER: {
  group: string;
  items: { name: string; note?: string; included?: boolean; added?: boolean }[];
}[] = [
  {
    group: "Tools",
    items: [
      { name: "Files", included: true },
      { name: "Bashkit shell", included: true },
      { name: "Web search", included: true },
      { name: "Web fetch", included: true },
      { name: "Shell code mode", added: true },
      { name: "Schedules", added: true },
      { name: "Ask user" },
      { name: "SQL database" },
      { name: "Storage" },
      { name: "Browser", note: "Needs a sandbox" },
      { name: "Computer use", note: "Needs a sandbox" },
    ],
  },
  {
    group: "Agents it can call",
    items: [
      { name: "Threads", added: true },
      { name: "Coordinator", added: true },
      { name: "Spawn agents" },
      { name: "Sibling messages" },
      { name: "A2A delegation" },
    ],
  },
  {
    group: "Policies",
    items: [
      { name: "Guardrails", added: true },
      { name: "Soft approval" },
      { name: "Tool approval" },
      { name: "Roles" },
      { name: "Completion check" },
    ],
  },
  {
    group: "Integrations",
    items: [
      { name: "GitHub", added: true },
      { name: "Web citations", added: true },
      { name: "Slack" },
      { name: "Knowledge" },
      { name: "Image generation", note: "Plugin" },
    ],
  },
];

function Panel({
  title,
  children,
  className,
}: {
  title: string;
  children: React.ReactNode;
  className?: string;
}) {
  return (
    <section className={cn("flex min-w-0 flex-col gap-2", className)}>
      <h2 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
        {title}
      </h2>
      <div className="border bg-muted/30">{children}</div>
    </section>
  );
}

function Chips({ names, muted }: { names: string[]; muted?: boolean }) {
  return (
    <div className="flex flex-wrap gap-1">
      {names.map((name) => (
        <Badge
          key={name}
          variant={muted ? "secondary" : "outline"}
          className={cn(muted && "text-muted-foreground")}
        >
          {name}
        </Badge>
      ))}
    </div>
  );
}

function ConfigColumn({ runtimeOpen, onToggle }: { runtimeOpen: boolean; onToggle: () => void }) {
  const [includedOpen, setIncludedOpen] = useState(false);
  return (
    <div className="flex flex-col gap-4 p-4">
      <div className="flex flex-col gap-1.5">
        <Label className="text-xs font-medium text-muted-foreground">Harness</Label>
        <button className="flex h-8 w-full items-center justify-between border bg-background px-2 text-left text-[13px]">
          <span>
            Worker <span className="text-muted-foreground">· Carries out a task on its own</span>
          </span>
          <ChevronDown className="size-3.5 text-muted-foreground" />
        </button>
        <button
          className="flex items-center gap-1 text-left text-xs text-muted-foreground hover:text-foreground"
          onClick={() => setIncludedOpen(!includedOpen)}
        >
          {includedOpen ? <ChevronDown className="size-3" /> : <ChevronRight className="size-3" />}
          Includes 8 tools
        </button>
        {includedOpen && <Chips names={INCLUDED_WORKER} muted />}
      </div>

      <div className="flex flex-col gap-1.5">
        <Label className="text-xs font-medium text-muted-foreground">Sandbox</Label>
        <button className="flex h-8 w-full items-center justify-between border bg-background px-2 text-left text-[13px]">
          <span>
            None <span className="text-muted-foreground">· Bashkit shell over session files</span>
          </span>
          <ChevronDown className="size-3.5 text-muted-foreground" />
        </button>
      </div>

      <div className="flex flex-col gap-1.5">
        <div className="flex items-center gap-2">
          <span className="flex-1 text-xs font-medium text-muted-foreground">Capabilities</span>
          <Button variant="outline" size="sm" className="h-6 px-1.5 text-xs">
            <Pencil className="size-3" />
            Edit
          </Button>
        </div>
        <Chips names={AGENT_ADDED} />
      </div>

      <div className="flex flex-col gap-1.5">
        <Label className="text-xs font-medium text-muted-foreground">Plugins</Label>
        <span className="text-[13px]">All approved from organization (4)</span>
      </div>

      <div className="border-t pt-3">
        <button
          className="flex w-full items-center gap-1.5 text-left text-xs font-medium text-muted-foreground hover:text-foreground"
          onClick={onToggle}
        >
          {runtimeOpen ? (
            <ChevronDown className="size-3.5" />
          ) : (
            <ChevronRight className="size-3.5" />
          )}
          <span className="flex-1">Advanced · Runtime</span>
          <Badge variant="accent">1 changed</Badge>
        </button>
        {!runtimeOpen && (
          <p className="mt-1 pl-5 text-xs text-muted-foreground">
            Loop behaviour every harness includes: compaction, caching, tool handling, limits.
          </p>
        )}
      </div>
    </div>
  );
}

function RuntimeSection() {
  return (
    <div className="flex flex-col">
      <div className="flex items-center gap-2 border-b px-4 py-3">
        <div className="flex-1">
          <div className="text-[13px] font-medium">Runtime</div>
          <div className="text-xs text-muted-foreground">
            Included in every harness. Change a setting or switch one off for this agent.
          </div>
        </div>
        <Button variant="ghost" size="sm" className="h-6 px-1.5 text-xs">
          Reset all
        </Button>
      </div>
      {RUNTIME.map((group) => (
        <div key={group.group} className="border-b px-4 py-2.5 last:border-b-0">
          <div className="mb-1.5 text-[11px] font-semibold uppercase tracking-wide text-muted-foreground">
            {group.group}
          </div>
          <ul className="flex flex-col">
            {group.items.map((item) => (
              <li key={item.name} className="flex items-center gap-2 py-1">
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-1.5 text-[13px]">
                    {item.name}
                    {item.changed && <Badge variant="accent">Changed</Badge>}
                    {item.locked && (
                      <Lock className="size-3 text-muted-foreground" aria-label="Always on" />
                    )}
                  </div>
                  <div className="truncate text-xs text-muted-foreground">{item.value}</div>
                </div>
                {!item.locked && !item.model && (
                  <Button
                    variant="ghost"
                    size="sm"
                    className="h-6 px-1.5 text-xs text-muted-foreground"
                  >
                    <Pencil className="size-3" />
                  </Button>
                )}
                <Switch
                  checked={item.on}
                  disabled={item.locked || item.model}
                  aria-label={item.name}
                />
              </li>
            ))}
          </ul>
        </div>
      ))}
    </div>
  );
}

function Picker() {
  return (
    <div className="flex flex-col">
      <div className="flex items-center gap-2 border-b px-3 py-2">
        <Search className="size-3.5 text-muted-foreground" />
        <Input
          className="h-7 border-0 bg-transparent px-0 text-[13px] shadow-none"
          placeholder="Search capabilities"
        />
      </div>
      {PICKER.map((group) => (
        <div key={group.group} className="border-b px-3 py-2 last:border-b-0">
          <div className="mb-1 text-[11px] font-semibold uppercase tracking-wide text-muted-foreground">
            {group.group}
          </div>
          <ul>
            {group.items.map((item) => (
              <li key={item.name} className="flex items-center gap-2 py-1 text-[13px]">
                <span className={cn("flex-1", item.included && "text-muted-foreground")}>
                  {item.name}
                </span>
                {item.note && <span className="text-xs text-muted-foreground">{item.note}</span>}
                {item.included ? (
                  <Badge variant="secondary" className="text-muted-foreground">
                    In Worker
                  </Badge>
                ) : item.added ? (
                  <Check className="size-3.5 text-success" aria-label="Added" />
                ) : (
                  <Plus className="size-3.5 text-muted-foreground" aria-label="Add" />
                )}
              </li>
            ))}
          </ul>
        </div>
      ))}
      <p className="px-3 py-2 text-xs text-muted-foreground">
        Runtime capabilities are not listed here. They are in Advanced · Runtime.
      </p>
    </div>
  );
}

function HarnessMenu() {
  return (
    <ul className="flex flex-col">
      {HARNESSES.map((h) => (
        <li
          key={h.name}
          className={cn(
            "flex items-start gap-2 border-b px-3 py-2 last:border-b-0",
            h.name === "Worker" && "bg-background",
          )}
        >
          <div className="flex-1">
            <div className="text-[13px] font-medium">{h.name}</div>
            <div className="text-xs text-muted-foreground">{h.work}</div>
          </div>
          <span className="text-xs text-muted-foreground">Sandbox {h.sandbox.toLowerCase()}</span>
          {h.name === "Worker" && <Check className="size-3.5" />}
        </li>
      ))}
    </ul>
  );
}

export default function HarnessRuntimeMockupPage() {
  const [runtimeOpen, setRuntimeOpen] = useState(true);
  return (
    <DevPageShell
      eyebrow="Mockup"
      title="Harness and runtime"
      description="Proposed agent configuration: three code-only harnesses, system capabilities behind Advanced · Runtime, and a picker without them. Data: Housekeeping."
      widthClassName="max-w-7xl"
    >
      <div className="grid grid-cols-1 gap-6 lg:grid-cols-3">
        <div className="flex flex-col gap-6">
          <Panel title="1 · Agent page, configuration column">
            <ConfigColumn runtimeOpen={runtimeOpen} onToggle={() => setRuntimeOpen(!runtimeOpen)} />
          </Panel>
          <Panel title="Harness menu">
            <HarnessMenu />
          </Panel>
        </div>
        <Panel title="2 · Advanced · Runtime, expanded">
          <RuntimeSection />
        </Panel>
        <Panel title="3 · Edit capabilities picker">
          <Picker />
        </Panel>
      </div>
    </DevPageShell>
  );
}
