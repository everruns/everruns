import { tracingAuthHeaders, tracingProviders } from "@/components/tracing/provider-config";
import { effectiveDestinations } from "@/lib/api/tracing";
import { formResource, resourceWrite } from "@/components/chat-mode/page-resource-history";

jest.mock("@/lib/api/client", () => ({ api: {} }));

const org = "org_00000000000000000000000000000001";
const agent = "agent_01933b5a000070008000000000000001";

describe("tracing provider config", () => {
  it("offers explicit native receiver endpoints", () => {
    expect(tracingProviders.langfuse.endpoint).toBe(
      "https://cloud.langfuse.com/api/public/otel/v1/traces",
    );
    expect(tracingProviders.langsmith.endpoint).toBe(
      "https://api.smith.langchain.com/otel/v1/traces",
    );
  });

  it("builds Langfuse Basic authentication without storing keys in config", () => {
    expect(tracingAuthHeaders("langfuse", " sk-example ", " pk-example ", "X-API-Key")).toEqual({
      Authorization: `Basic ${btoa("pk-example:sk-example")}`,
    });
  });

  it("uses LangSmith API key header irrespective of a previous provider selection", () => {
    expect(tracingAuthHeaders("langsmith", " ls-example ", "", "Authorization")).toEqual({
      "x-api-key": "ls-example",
    });
  });

  it("preserves Braintrust Bearer handling and generic OTLP headers", () => {
    expect(tracingAuthHeaders("braintrust", " Bearer bt-example ", "", "Api-Key")).toEqual({
      Authorization: "Bearer bt-example",
    });
    expect(tracingAuthHeaders("otlp", "Bearer ot-example", "", "Authorization")).toEqual({
      Authorization: "Bearer ot-example",
    });
    expect(tracingAuthHeaders("otlp", "", "", "Authorization")).toEqual({});
  });
});

describe("tracing routing", () => {
  it.each([
    ["inherit", [], ["default"]],
    ["add", ["extra", "default"], ["default", "extra"]],
    ["replace", ["extra"], ["extra"]],
    ["off", [], []],
  ] as const)("resolves %s without duplicate exports", (mode, selected, expected) => {
    expect(effectiveDestinations({ mode, destination_ids: [...selected] }, ["default"])).toEqual(
      expected,
    );
  });

  it("binds routing review to the correct organization or agent", () => {
    expect(resourceWrite("PUT", "/v1/platform/tracing/defaults", org)).toMatchObject({
      kind: "tracing_policy",
      id: org,
    });
    expect(resourceWrite("PUT", `/v1/platform/agents/${agent}/tracing`, org)).toMatchObject({
      kind: "tracing_policy",
      id: agent,
    });
    expect(formResource("tracing_policy", agent)).toMatchObject({
      kind: "tracing_policy",
      id: agent,
    });
    expect(resourceWrite("POST", "/v1/platform/tracing/destinations", org)).toBeUndefined();
    expect(
      resourceWrite(
        "POST",
        "/v1/platform/tracing/destinations/00000000-0000-0000-0000-000000000001/test",
        org,
      ),
    ).toBeUndefined();
  });
});
