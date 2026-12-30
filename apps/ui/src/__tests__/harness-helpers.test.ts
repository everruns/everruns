import { HarnessDomainIcon } from "@/components/icons/facet-icons";
import { isHarnessDeprecated } from "@/lib/harness-deprecation";
import { getHarnessIcon } from "@/lib/harness-icons";

describe("harness deprecation", () => {
  it("uses managed metadata without treating custom tags as platform policy", () => {
    expect(isHarnessDeprecated({ is_built_in: true, tags: ["deprecated"] })).toBe(true);
    expect(isHarnessDeprecated({ is_built_in: false, tags: ["deprecated"] })).toBe(false);
    expect(isHarnessDeprecated({ is_built_in: true, tags: [] })).toBe(false);
  });
});

describe("getHarnessIcon", () => {
  it("falls back to the neutral harness glyph when no icon is set", () => {
    expect(getHarnessIcon()).toBe(HarnessDomainIcon);
    expect(getHarnessIcon(null)).toBe(HarnessDomainIcon);
  });

  it("falls back for an icon name the UI does not know", () => {
    expect(getHarnessIcon("not-a-real-icon")).toBe(HarnessDomainIcon);
  });

  it("resolves the icons Platform Chat starters name", () => {
    for (const name of ["zap", "bot", "activity"]) {
      expect(getHarnessIcon(name)).not.toBe(HarnessDomainIcon);
    }
  });
});
