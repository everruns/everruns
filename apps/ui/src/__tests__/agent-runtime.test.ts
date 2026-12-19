import {
  isTurnedOff,
  resetRuntime,
  runtimeState,
  setRuntimeConfig,
  setRuntimeEnabled,
} from "@/lib/agent-runtime";

const harness = [
  { ref: "compaction", config: { strategy: "auto" } },
  { ref: "loop_detection", config: {} },
];

describe("agent runtime", () => {
  it("inherits the harness until the agent writes its own ref", () => {
    expect(runtimeState("compaction", [], harness)).toEqual({
      on: true,
      changed: false,
      inHarness: true,
      config: { strategy: "auto" },
    });
    expect(runtimeState("prompt_caching", [], harness).on).toBe(false);
  });

  it("switches a harness capability off with the marker and back on by dropping it", () => {
    const off = setRuntimeEnabled([], "compaction", false, true);
    expect(off).toEqual([{ ref: "compaction", config: { enabled: false } }]);
    expect(isTurnedOff(off[0].config)).toBe(true);
    const state = runtimeState("compaction", off, harness);
    expect(state.on).toBe(false);
    expect(state.changed).toBe(true);
    expect(setRuntimeEnabled(off, "compaction", true, true)).toEqual([]);
  });

  it("adds a capability the harness lacks and removes it again", () => {
    const on = setRuntimeEnabled([], "prompt_caching", true, false);
    expect(on).toEqual([{ ref: "prompt_caching", config: {} }]);
    expect(setRuntimeEnabled(on, "prompt_caching", false, false)).toEqual([]);
  });

  it("writes configs and resets only system entries", () => {
    const agent = setRuntimeConfig([{ ref: "github", config: {} }], "compaction", {
      strategy: "manual",
    });
    expect(runtimeState("compaction", agent, harness).config).toEqual({
      strategy: "manual",
    });
    expect(resetRuntime(agent, new Set(["compaction"]))).toEqual([{ ref: "github", config: {} }]);
  });
});
