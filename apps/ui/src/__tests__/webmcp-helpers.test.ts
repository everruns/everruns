import { webMcpPermissionsPolicy } from "../../next.config";
import { registerWebMcpTool } from "@/lib/webmcp/register-tool";
import type { WebMcpModelContext, WebMcpToolDefinition } from "@/lib/webmcp/types";

describe("webMcpPermissionsPolicy", () => {
  it.each([undefined, "internal", "adoption", "prod"])(
    "allows same-origin tools for %s",
    (value) => {
      expect(
        webMcpPermissionsPolicy({ feature: value, deploymentGrade: "prod", devMode: undefined }),
      ).toBe("tools=(self)");
    },
  );

  it.each(["preview", "dev", "off", "true", "false", "", "PROD"])(
    "denies tools in production for %s",
    (value) => {
      expect(
        webMcpPermissionsPolicy({ feature: value, deploymentGrade: "prod", devMode: undefined }),
      ).toBe("tools=()");
    },
  );

  it("dev is local only and off overrides local availability", () => {
    expect(
      webMcpPermissionsPolicy({ feature: undefined, deploymentGrade: undefined, devMode: "true" }),
    ).toBe("tools=(self)");
    expect(
      webMcpPermissionsPolicy({ feature: "off", deploymentGrade: "dev", devMode: undefined }),
    ).toBe("tools=()");
    expect(
      webMcpPermissionsPolicy({ feature: "dev", deploymentGrade: "preview", devMode: "true" }),
    ).toBe("tools=()");
    expect(webMcpPermissionsPolicy({ feature: "dev", deploymentGrade: "", devMode: "true" })).toBe(
      "tools=()",
    );
  });
});

const tool: WebMcpToolDefinition = {
  name: "everruns_test",
  description: "Test tool",
  execute: () => ({ ok: true }),
};

function documentWithModelContext(modelContext?: WebMcpModelContext): Document {
  return { modelContext } as Document;
}

describe("registerWebMcpTool", () => {
  it("is a no-op when the browser does not support WebMCP", async () => {
    const registered = await registerWebMcpTool(
      tool,
      new AbortController().signal,
      documentWithModelContext(),
    );
    expect(registered).toBe(false);
  });

  it("registers with the supplied lifecycle signal", async () => {
    const registerTool = jest.fn().mockResolvedValue(undefined);
    const modelContext = Object.assign(new EventTarget(), { registerTool });
    const controller = new AbortController();

    const registered = await registerWebMcpTool(
      tool,
      controller.signal,
      documentWithModelContext(modelContext),
    );

    expect(registered).toBe(true);
    expect(registerTool).toHaveBeenCalledWith(tool, { signal: controller.signal });
  });
});
