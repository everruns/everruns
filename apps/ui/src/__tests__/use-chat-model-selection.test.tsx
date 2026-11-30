import { act, renderHook } from "@testing-library/react";
import { useChatModelSelection } from "@/hooks/use-chat-model-selection";
import type { ModelWithProvider, ModelRequestDefaults } from "@/lib/api/types";

const RECENT_KEY = "everruns:chat:recent-models";

function makeModel(id: string, overrides: Partial<ModelWithProvider> = {}): ModelWithProvider {
  return {
    id,
    provider_id: "provider-1",
    model_id: id,
    display_name: id.toUpperCase(),
    capabilities: ["chat"],
    enabled: true,
    is_favorite: false,
    created_at: "2025-01-01T00:00:00Z",
    updated_at: "2025-01-01T00:00:00Z",
    provider_name: "OpenAI",
    provider_type: "openai",
    healthy: true,
    ...overrides,
  };
}

function renderSelection(
  models: ModelWithProvider[],
  {
    defaultModel,
    defaultRequestDefaults,
    defaultModelLoading = false,
    modelsLoading = false,
  }: {
    defaultModel?: ModelWithProvider;
    defaultRequestDefaults?: ModelRequestDefaults;
    defaultModelLoading?: boolean;
    modelsLoading?: boolean;
  } = {},
) {
  return renderHook(() =>
    useChatModelSelection({
      agentId: "agent-1",
      sessionId: "session-1",
      models,
      defaultModel,
      defaultRequestDefaults,
      defaultModelLoading,
      modelsLoading,
      reasoningEffort: "",
      setReasoningEffort: () => undefined,
      verbosity: "",
      setVerbosity: () => undefined,
    }),
  );
}

describe("useChatModelSelection recent models", () => {
  beforeEach(() => {
    window.localStorage.clear();
  });

  it("shows the bound default effort only for its own model", () => {
    const profile = {
      reasoning: true,
      reasoning_effort: {
        values: [
          { value: "low", name: "Low" },
          { value: "medium", name: "Medium" },
        ],
        default: "medium",
      },
    } as ModelWithProvider["profile"];
    const selected = makeModel("default", { profile });
    const other = makeModel("other", { profile });
    const { result } = renderSelection([selected, other], {
      defaultModel: selected,
      defaultRequestDefaults: { reasoning_effort: "low" },
    });
    expect(result.current.defaultEffortName).toBe("Low");
    act(() => result.current.handleModelChange("other"));
    expect(result.current.defaultEffortName).toBe("Medium");
    act(() => result.current.handleModelChange("default"));
    expect(result.current.defaultEffortName).toBe("Low");
  });

  it("records the selected model on persist, most recent first, capped at two", () => {
    const models = [makeModel("a"), makeModel("b"), makeModel("c")];
    const { result, rerender } = renderSelection(models);

    for (const id of ["a", "b", "c"]) {
      act(() => result.current.handleModelChange(id));
      act(() => result.current.persistSelection());
      rerender();
    }

    expect(result.current.recentModels.map((m) => m.id)).toEqual(["c", "b"]);
    expect(JSON.parse(window.localStorage.getItem(RECENT_KEY) ?? "[]")).toEqual(["c", "b"]);
  });

  it("does not record the Default (empty) selection", () => {
    const { result, rerender } = renderSelection([makeModel("a")]);

    act(() => result.current.handleModelChange(""));
    act(() => result.current.persistSelection());
    rerender();

    expect(result.current.recentModels).toHaveLength(0);
    expect(window.localStorage.getItem(RECENT_KEY)).toBeNull();
  });

  it("drops recents that no longer exist or are disabled", () => {
    window.localStorage.setItem(RECENT_KEY, JSON.stringify(["gone", "disabled", "ok"]));
    const models = [makeModel("disabled", { enabled: false }), makeModel("ok")];

    const { result } = renderSelection(models);

    // "gone" is missing entirely, "disabled" is not enabled — only "ok" survives.
    expect(result.current.recentModels.map((m) => m.id)).toEqual(["ok"]);
  });
});

describe("useChatModelSelection labels", () => {
  beforeEach(() => {
    window.localStorage.clear();
  });

  it("shows the resolved model while following Default", () => {
    const model = makeModel("gpt-5.4", { display_name: "GPT-5.4" });
    const { result } = renderSelection([model], { defaultModel: model });

    expect(result.current.modelTriggerLabel).toBe("Default · GPT-5.4");
    expect(result.current.defaultModelOptionLabel).toBe("Default · GPT-5.4");
  });

  it("updates the label when the resolved default changes", () => {
    const first = makeModel("first", { display_name: "First" });
    const second = makeModel("second", { display_name: "Second" });
    const { result, rerender } = renderHook(
      ({ defaultModel }: { defaultModel: ModelWithProvider }) =>
        useChatModelSelection({
          agentId: "agent-1",
          sessionId: "session-1",
          models: [first, second],
          defaultModel,
          defaultModelLoading: false,
          modelsLoading: false,
          reasoningEffort: "",
          setReasoningEffort: () => undefined,
          verbosity: "",
          setVerbosity: () => undefined,
        }),
      { initialProps: { defaultModel: first } },
    );

    expect(result.current.modelTriggerLabel).toBe("Default · First");
    rerender({ defaultModel: second });
    expect(result.current.modelTriggerLabel).toBe("Default · Second");
  });

  it("distinguishes loading and unavailable defaults", () => {
    const loading = renderSelection([], { defaultModelLoading: true });
    expect(loading.result.current.modelTriggerLabel).toBe("Default · Loading…");
    loading.unmount();

    const unavailable = renderSelection([]);
    expect(unavailable.result.current.modelTriggerLabel).toBe("Default · Unavailable");
  });

  it("shows an explicit model without the Default prefix", () => {
    const defaultModel = makeModel("default", { display_name: "Default Model" });
    const explicitModel = makeModel("explicit", { display_name: "Explicit Model" });
    const { result } = renderSelection([defaultModel, explicitModel], { defaultModel });

    act(() => result.current.handleModelChange(explicitModel.id));

    expect(result.current.modelTriggerLabel).toBe("Explicit Model");
  });
});
