"use client";

import { useUiTranslations } from "@/providers/locale-provider";
import { usePageFormDraft } from "@/components/chat-mode/use-page-form-draft";
import { harnessCreateDraftSchema } from "@/components/chat-mode/page-form-schemas";

import { HarnessDomainIcon } from "@/components/icons/facet-icons";
import { useState, useCallback } from "react";
import { useRouter } from "next/navigation";
import {
  useCreateHarness,
  useCapabilities,
  useHarnessNameAvailability,
  usePageTitle,
} from "@/hooks";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { TagInput } from "@/components/ui/tag-input";
import { PromptEditor } from "@/components/ui/prompt-editor";
import { Check, Loader2, X } from "lucide-react";
import { ModelPicker } from "@/components/models/model-picker";
import { CapabilitySelector } from "@/components/agents/capability-selector";
import { HarnessSelect } from "@/components/harnesses/harness-select";
import { InitialFilesEditor } from "@/components/initial-files-editor";
import { NetworkAccessEditor } from "@/components/network-access-editor";
import {
  BackLink,
  PageBreadcrumb,
  PageColumns,
  PageContainer,
  PageControlStrip,
  PageFooter,
  PageJumpNav,
  PageMain,
  PageMasthead,
  PageRail,
} from "@/components/layout";
import {
  getFieldErrors,
  harnessFormSchema,
  type FieldErrors,
  parseTagList,
} from "@/lib/form-validation";
import type { AgentCapabilityConfig, InitialFile, NetworkAccessList } from "@/lib/api/types";

/** Convert a display name to a slug: lowercase, non-alphanumeric → hyphens, deduplicate, trim. */
function slugify(value: string): string {
  return value
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .replace(/-{2,}/g, "-");
}

export default function NewHarnessPage() {
  const ui = useUiTranslations();
  usePageTitle(ui("New Harness"), ui("Harnesses"));
  const router = useRouter();
  const createHarness = useCreateHarness();
  const { data: allCapabilities = [] } = useCapabilities();

  const [formData, setFormData] = useState({
    display_name: "",
    name: "",
    description: "",
    system_prompt: "",
    parent_harness_id: "",
    default_model_id: "",
    tags: "",
  });

  // Track whether the user has manually edited the slug
  const [nameManuallyEdited, setNameManuallyEdited] = useState(false);

  const nameAvailability = useHarnessNameAvailability(formData.name);

  const handleDisplayNameChange = (value: string) => {
    const updates: Partial<typeof formData> = { display_name: value };
    // Auto-derive slug unless user has manually edited it
    if (!nameManuallyEdited) {
      updates.name = slugify(value);
    }
    setFormData((prev) => ({ ...prev, ...updates }));
    setFieldErrors((prev) => ({
      ...prev,
      display_name: undefined,
      ...(nameManuallyEdited ? {} : { name: undefined }),
    }));
  };

  const handleNameChange = (value: string) => {
    setNameManuallyEdited(true);
    setFormData((prev) => ({ ...prev, name: value }));
    setFieldErrors((prev) => ({ ...prev, name: undefined }));
  };

  const [selectedCapabilities, setSelectedCapabilities] = useState<AgentCapabilityConfig[]>([]);
  const [initialFiles, setInitialFiles] = useState<InitialFile[]>([]);
  const [networkAccess, setNetworkAccess] = useState<NetworkAccessList>({});
  const [fieldErrors, setFieldErrors] = useState<FieldErrors>({});

  const handleCapabilitiesChange = useCallback((capabilities: AgentCapabilityConfig[]) => {
    setSelectedCapabilities(capabilities);
  }, []);

  const chatDraft = usePageFormDraft({
    schema: harnessCreateDraftSchema,
    values: {
      ...formData,
      capabilities: selectedCapabilities,
      initial_files: initialFiles,
      network_access: networkAccess,
    },
    entityType: "harness",
    label: ui("New Harness"),
    baseline: "new",
    dirty: !!(
      Object.values(formData).some(Boolean) ||
      selectedCapabilities.length ||
      initialFiles.length ||
      Object.keys(networkAccess).length
    ),
    writable: !createHarness.isPending,
    apply: ({ capabilities, initial_files, network_access, ...fields }) => {
      setFormData(fields);
      if (fields.name !== formData.name || fields.display_name !== formData.display_name)
        setNameManuallyEdited(true);
      setSelectedCapabilities(capabilities);
      setInitialFiles(initial_files);
      setNetworkAccess(network_access);
      setFieldErrors({});
    },
  });

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (chatDraft.blocked) return;
    const parsed = harnessFormSchema.safeParse(formData);
    if (!parsed.success) {
      setFieldErrors(getFieldErrors(parsed.error));
      return;
    }

    try {
      const tags = parseTagList(parsed.data.tags);

      const harness = await createHarness.mutateAsync({
        name: parsed.data.name,
        display_name: parsed.data.display_name,
        description: parsed.data.description,
        system_prompt: parsed.data.system_prompt,
        parent_harness_id: parsed.data.parent_harness_id,
        default_model_id: parsed.data.default_model_id,
        tags: tags.length > 0 ? tags : undefined,
        capabilities: selectedCapabilities.length > 0 ? selectedCapabilities : undefined,
        initial_files: initialFiles.length > 0 ? initialFiles : undefined,
        network_access:
          networkAccess.allowed?.length || networkAccess.blocked?.length
            ? networkAccess
            : undefined,
      });

      router.push(`/harnesses/${harness.id}`);
    } catch (error) {
      console.error("Failed to create harness:", error);
    }
  };

  return (
    <PageContainer>
      <PageBreadcrumb
        items={[{ label: ui("Harnesses"), href: "/harnesses" }, { label: ui("New") }]}
      />

      <PageMasthead
        icon={<HarnessDomainIcon />}
        title={ui("New Harness")}
        description={ui("Define a reusable execution baseline for agents and sessions.")}
        actions={
          <>
            <Button type="submit" form="harness-create-form" disabled={createHarness.isPending}>
              <Check className="size-4" />
              {createHarness.isPending ? ui("Creating...") : ui("Create Harness")}
            </Button>
            <Button type="button" variant="outline" onClick={() => router.back()}>
              {ui("Cancel")}
            </Button>
          </>
        }
      />

      <PageControlStrip className="border-b">
        <PageJumpNav
          items={[
            { href: "#identity", label: ui("Identity") },
            { href: "#branding", label: ui("Branding") },
            { href: "#behavior", label: ui("Behavior") },
            { href: "#files", label: ui("Files") },
            { href: "#network", label: ui("Network") },
          ]}
          className="px-3.5"
        />
      </PageControlStrip>

      <form id="harness-create-form" onSubmit={handleSubmit}>
        {chatDraft.notice}
        <PageColumns>
          <PageMain>
            <Card id="identity" className="scroll-mt-6">
              <CardHeader>
                <CardTitle>{ui("Identity")}</CardTitle>
                <CardDescription>{ui("How the harness is named and found")}</CardDescription>
              </CardHeader>
              <CardContent className="space-y-6">
                <div className="space-y-2">
                  <Label htmlFor="name">{ui("Name")}</Label>
                  <Input
                    id="name"
                    placeholder={ui("my-harness")}
                    value={formData.name}
                    onChange={(e) => handleNameChange(e.target.value)}
                    aria-invalid={!!fieldErrors.name}
                    required
                  />
                  {fieldErrors.name && (
                    <p className="text-xs text-destructive">{fieldErrors.name}</p>
                  )}
                  {formData.name.length >= 2 && (
                    <div className="flex items-center gap-1.5 text-xs">
                      {nameAvailability.isChecking ? (
                        <>
                          <Loader2 className="w-3 h-3 animate-spin text-muted-foreground" />
                          <span className="text-muted-foreground">
                            {ui("Checking availability…")}
                          </span>
                        </>
                      ) : nameAvailability.available === true ? (
                        <>
                          <Check className="w-3 h-3 text-success" />
                          <span className="text-success">{ui("Name is available")}</span>
                        </>
                      ) : nameAvailability.available === false ? (
                        <>
                          <X className="w-3 h-3 text-destructive" />
                          <span className="text-destructive">
                            {ui("Name is already taken or invalid")}
                          </span>
                        </>
                      ) : null}
                    </div>
                  )}
                  <p className="text-xs text-muted-foreground">
                    {ui(
                      "Unique identifier used in URLs and API. Lowercase letters, numbers, and hyphens.",
                    )}
                  </p>
                </div>

                <div className="space-y-2">
                  <Label htmlFor="description">{ui("Description")}</Label>
                  <Textarea
                    id="description"
                    placeholder={ui("When to choose this harness")}
                    value={formData.description}
                    onChange={(e) => setFormData({ ...formData, description: e.target.value })}
                    rows={2}
                    aria-describedby="description-help"
                  />
                  <p id="description-help" className="text-xs text-muted-foreground">
                    {ui(
                      "Shown in the harness picker. Say when someone should choose this harness.",
                    )}
                  </p>
                </div>

                <div className="space-y-2">
                  <Label htmlFor="tags">{ui("Tags")}</Label>
                  <TagInput
                    id="tags"
                    placeholder={ui("Add a tag…")}
                    value={formData.tags}
                    onChange={(value) => setFormData((prev) => ({ ...prev, tags: value }))}
                    disabled={createHarness.isPending}
                    aria-describedby="tags-help"
                  />
                  <p id="tags-help" className="text-xs text-muted-foreground">
                    {ui("Press Enter or comma to add a tag. Backspace removes the last tag.")}
                  </p>
                </div>
              </CardContent>
            </Card>

            <Card id="branding" className="scroll-mt-6">
              <CardContent>
                <CardTitle className="mb-1 text-base font-semibold">{ui("Branding")}</CardTitle>
                <p className="mb-4 text-sm text-muted-foreground">
                  {ui("How the harness appears in the runtime catalog.")}
                </p>
                <div className="space-y-4">
                  <div className="space-y-2">
                    <Label htmlFor="display_name">{ui("Display Name")}</Label>
                    <Input
                      id="display_name"
                      placeholder={formData.name ? undefined : ui("My Harness")}
                      value={formData.display_name}
                      onChange={(e) => handleDisplayNameChange(e.target.value)}
                    />
                    <p className="text-xs text-muted-foreground">
                      {ui(
                        "Optional human-readable label shown in the UI. Defaults to name if empty.",
                      )}
                    </p>
                  </div>
                </div>
              </CardContent>
            </Card>

            <Card id="behavior" className="scroll-mt-6">
              <CardHeader>
                <CardTitle>{ui("Behavior")}</CardTitle>
                <CardDescription>{ui("Inheritance, model, and base instructions")}</CardDescription>
              </CardHeader>
              <CardContent className="space-y-6">
                <div className="grid gap-6 md:grid-cols-2">
                  <div className="space-y-2">
                    <Label htmlFor="parent-harness">{ui("Parent Harness")}</Label>
                    <HarnessSelect
                      id="parent-harness"
                      value={formData.parent_harness_id}
                      onValueChange={(value) =>
                        setFormData({ ...formData, parent_harness_id: value })
                      }
                      placeholder={ui("No parent harness")}
                      includeNoneOption
                      noneLabel="No parent harness"
                      disabled={createHarness.isPending}
                    />
                    <p className="text-xs text-muted-foreground">
                      {ui(
                        "Inherit system prompt, capabilities, initial files, and default model from another harness.",
                      )}
                    </p>
                  </div>

                  <div className="space-y-2">
                    <Label htmlFor="model">{ui("Model (optional)")}</Label>
                    <ModelPicker
                      value={formData.default_model_id}
                      onChange={(value) => setFormData({ ...formData, default_model_id: value })}
                      placeholder={ui("Use default model")}
                    />
                    <p className="text-xs text-muted-foreground">
                      {ui("Select a specific model or leave empty to use the default")}
                    </p>
                  </div>
                </div>

                <div className="space-y-2">
                  <Label htmlFor="system_prompt">{ui("System Prompt (optional)")}</Label>
                  <PromptEditor
                    id="system_prompt"
                    placeholder={ui("You are a helpful assistant...")}
                    value={formData.system_prompt}
                    onChange={(value) => {
                      setFormData({ ...formData, system_prompt: value });
                      setFieldErrors((prev) => ({ ...prev, system_prompt: undefined }));
                    }}
                  />
                  {fieldErrors.system_prompt && (
                    <p className="text-xs text-destructive">{fieldErrors.system_prompt}</p>
                  )}
                  <p className="text-xs text-muted-foreground">
                    {ui(
                      "Base instructions for the AI model (supports Markdown). Leave empty to contribute no base prompt; the parent harness, agent, session, and capabilities still apply.",
                    )}
                  </p>
                </div>
              </CardContent>
            </Card>

            <Card id="files" className="scroll-mt-6">
              <CardContent className="pt-6">
                <InitialFilesEditor
                  value={initialFiles}
                  onChange={setInitialFiles}
                  disabled={createHarness.isPending}
                  description={ui(
                    "Seed starter files into every session created from this harness.",
                  )}
                />
              </CardContent>
            </Card>

            <Card id="network" className="scroll-mt-6">
              <CardContent className="pt-6">
                <NetworkAccessEditor
                  value={networkAccess}
                  onChange={setNetworkAccess}
                  disabled={createHarness.isPending}
                  description={ui(
                    "Set the baseline network policy. Agents and sessions can only narrow it, never widen it.",
                  )}
                />
              </CardContent>
            </Card>
          </PageMain>

          <PageRail>
            <Card>
              <CardHeader>
                <CardTitle>{ui("Capabilities")}</CardTitle>
                <CardDescription>{ui("Tools and specialized behaviors")}</CardDescription>
              </CardHeader>
              <CardContent>
                <CapabilitySelector
                  capabilities={allCapabilities}
                  selected={selectedCapabilities}
                  onChange={handleCapabilitiesChange}
                  disabled={createHarness.isPending}
                />
              </CardContent>
            </Card>

            {createHarness.error && (
              <p className="text-sm text-destructive">
                {ui("Error:")} {createHarness.error.message}
              </p>
            )}
          </PageRail>
        </PageColumns>
      </form>

      <PageFooter>
        <BackLink href="/harnesses">{ui("Back to Harnesses")}</BackLink>
      </PageFooter>
    </PageContainer>
  );
}
