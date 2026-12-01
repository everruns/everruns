"use client";

import { useUiTranslations } from "@/providers/locale-provider";
import { useChatPageFilters } from "@/components/chat-mode/page-view-state";

import { useState, useCallback, useMemo } from "react";
import { useAgentExamples, useImportAgentExample, useCapabilities, usePageTitle } from "@/hooks";
import { useRouter } from "next/navigation";
import { importedExampleLanding } from "@/lib/agent-template-setup";
import { LinkButton } from "@/components/ui/button";
import { SearchInput } from "@/components/ui/search-input";
import { ArrowLeft } from "lucide-react";
import { QueryStateWrapper } from "@/components/query-state-wrapper";
import { ExampleCard } from "@/components/agents";

export default function AllExamplesPage() {
  const ui = useUiTranslations();
  usePageTitle(ui("Examples"), ui("Agents"));
  const router = useRouter();
  const [exampleSearch, setExampleSearch] = useState("");
  useChatPageFilters({ search: exampleSearch });
  const { data: allCapabilities } = useCapabilities();
  const { data: examples, isLoading, error } = useAgentExamples();
  const importExample = useImportAgentExample();
  const [importingName, setImportingName] = useState<string | null>(null);

  const handleImport = useCallback(
    async (name: string) => {
      setImportingName(name);
      try {
        const agent = await importExample.mutateAsync(name);
        router.push(
          agent.tags?.includes("setup:pending")
            ? `/agents/${agent.id}/setup`
            : importedExampleLanding(examples, name, agent.id),
        );
      } catch (err) {
        console.error("Failed to import example:", err);
      } finally {
        setImportingName(null);
      }
    },
    [importExample, router, examples],
  );

  const filteredExamples = useMemo(() => {
    if (!examples || !exampleSearch.trim()) return examples;
    const query = exampleSearch.toLowerCase();
    return examples.filter(
      (ex) =>
        ex.display_name.toLowerCase().includes(query) ||
        ex.name.toLowerCase().includes(query) ||
        ex.description.toLowerCase().includes(query) ||
        ex.tags.some((tag) => tag.toLowerCase().includes(query)),
    );
  }, [examples, exampleSearch]);

  return (
    <div className="container mx-auto p-6">
      <div className="flex items-center justify-between mb-6">
        <div className="flex items-center gap-3">
          <LinkButton
            variant="ghost"
            size="icon"
            className="h-8 w-8"
            aria-label={ui("Back to agents")}
            href="/agents"
          >
            <ArrowLeft className="w-4 h-4" />
          </LinkButton>
          <h1 className="text-2xl font-bold">{ui("Example Agents")}</h1>
        </div>
        <SearchInput
          containerClassName="w-64"
          placeholder={ui("Search examples...")}
          value={exampleSearch}
          onChange={(e) => setExampleSearch(e.target.value)}
        />
      </div>

      <QueryStateWrapper
        isLoading={isLoading}
        error={error}
        data={filteredExamples}
        errorMessagePrefix="Failed to load examples"
        emptyState={
          <div className="text-center py-12">
            <p className="text-muted-foreground">
              {exampleSearch.trim()
                ? ui("No examples match your search")
                : ui("No examples available")}
            </p>
          </div>
        }
      >
        {(items) => (
          <div className="grid gap-4 md:grid-cols-2 lg:grid-cols-3">
            {items.map((example, index) => (
              <ExampleCard
                key={example.name ?? `example-${index}`}
                example={example}
                allCapabilities={allCapabilities}
                onImport={handleImport}
                adopting={importingName === example.name}
              />
            ))}
          </div>
        )}
      </QueryStateWrapper>
    </div>
  );
}
