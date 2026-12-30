import { render } from "@testing-library/react";
import { isDriverOffered, isPlatformProviderVisible } from "@/lib/api/provider-driver-types";
import {
  ProviderIcon,
  getProviderLabel,
  getProviderDescription,
} from "@/components/providers/provider-icon";
import { ModelIcon } from "@/components/models/model-icon";
import type { DriverId, ModelWithProvider, ModelVendor } from "@/lib/api/types";

function model(
  model_vendor: ModelVendor | undefined,
  provider_type: ModelWithProvider["provider_type"] = "openai_completions",
) {
  return { provider_type, model_vendor };
}

describe("isDriverOffered", () => {
  it("offers every platform driver, Mistral included", () => {
    expect(isDriverOffered("openai")).toBe(true);
    expect(isDriverOffered("anthropic")).toBe(true);
    expect(isDriverOffered("mistral")).toBe(true);
  });

  it("keeps the framework ChatGPT driver out of platform provider and model UI", () => {
    expect(isPlatformProviderVisible("openai")).toBe(true);
    expect(isPlatformProviderVisible("chatgpt")).toBe(false);
    expect(isDriverOffered("chatgpt")).toBe(false);
  });
});

describe("ProviderIcon", () => {
  it("uses the shared Facet provider fallback for an unknown provider type", () => {
    const { container } = render(<ProviderIcon providerType={"unknown" as DriverId} />);
    expect(container.querySelector("img")).not.toBeInTheDocument();
    expect(container.querySelector("svg")).toHaveAttribute("data-facet-icon", "provider");
  });
});

describe("getProviderLabel", () => {
  it("returns type string for unknown provider", () => {
    expect(getProviderLabel("unknown" as DriverId)).toBe("unknown");
  });
});

describe("getProviderDescription", () => {
  it("returns an empty string for an unknown provider", () => {
    expect(getProviderDescription("unknown" as DriverId)).toBe("");
  });
});

describe("ModelIcon vendor selection", () => {
  it("identifies Amazon models served through a gateway", () => {
    const ergo = render(<ModelIcon model={model("amazon", "openrouter")} />);
    expect(ergo.getByTitle("Amazon")).toBeInTheDocument();
    expect(ergo.queryByTitle("OpenRouter")).not.toBeInTheDocument();
  });

  it("falls back to the provider icon for first-party and unknown vendors", () => {
    // Claude Opus 4.8 (vendor anthropic) and Gemini (vendor google) use their
    // provider-type icons rather than a dedicated brand icon.
    const opus = render(<ModelIcon model={model("anthropic", "anthropic")} />);
    expect(opus.getByTitle("Anthropic")).toBeInTheDocument();
    opus.unmount();

    const gemini = render(<ModelIcon model={model("google", "gemini")} />);
    expect(gemini.getByTitle("Google Gemini")).toBeInTheDocument();
    gemini.unmount();

    const meta = render(<ModelIcon model={model("meta", "meta")} />);
    expect(meta.getByTitle("Meta")).toBeInTheDocument();
    meta.unmount();

    // No vendor tag at all → provider icon.
    const bare = render(<ModelIcon model={model(undefined, "openai")} />);
    expect(bare.getByTitle("OpenAI (Responses)")).toBeInTheDocument();
    bare.unmount();
  });
});
