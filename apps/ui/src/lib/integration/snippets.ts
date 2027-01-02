// Integration snippet generators.
//
// Everruns is a headless platform: people compose Agents / Harnesses / Apps in
// this management UI but invoke them from their own applications over the HTTP
// API. These pure functions turn a composed entity into copy-paste integration
// material (curl / TypeScript / Python) plus a ready-to-paste prompt for a
// coding agent. Keeping them pure (string in, string out) makes them trivially
// unit-testable and reusable across the Agent, Harness, and App surfaces.

export interface CodeSample {
  /** Tab label, e.g. "curl", "TypeScript", "Python". */
  label: string;
  /** Highlight hint / fenced-code language, e.g. "bash", "ts", "python". */
  language: string;
  code: string;
}

const FALLBACK_ORIGIN = "https://your-everruns-host";

function resolveOrigin(origin: string): string {
  return origin || FALLBACK_ORIGIN;
}

/** Platform REST base URL for account-scoped session operations. */
export function apiBaseUrl(origin: string): string {
  return `${resolveOrigin(origin)}/api/v1/platform`;
}

/** Make a possibly-relative endpoint absolute against the given origin. */
function absolutize(channelUrl: string, origin: string): string {
  if (channelUrl.startsWith("http://") || channelUrl.startsWith("https://")) {
    return channelUrl;
  }
  return `${resolveOrigin(origin)}${channelUrl.startsWith("/") ? "" : "/"}${channelUrl}`;
}

/** Code samples for invoking an App webhook channel. */
export function webhookSamples(opts: { origin: string; channelUrl: string }): CodeSample[] {
  const url = absolutize(opts.channelUrl, opts.origin);
  return [
    {
      label: "curl",
      language: "bash",
      code: [
        `curl -X POST "${url}" \\`,
        `  -H "Authorization: Bearer YOUR_WEBHOOK_TOKEN" \\`,
        `  -H "Content-Type: application/json" \\`,
        `  -d '{"example": "payload"}'`,
      ].join("\n"),
    },
    {
      label: "TypeScript",
      language: "ts",
      code: [
        `await fetch("${url}", {`,
        `  method: "POST",`,
        `  headers: {`,
        `    Authorization: "Bearer YOUR_WEBHOOK_TOKEN",`,
        `    "Content-Type": "application/json",`,
        `  },`,
        `  body: JSON.stringify({ example: "payload" }),`,
        `});`,
      ].join("\n"),
    },
    {
      label: "Python",
      language: "python",
      code: [
        `import requests`,
        ``,
        `requests.post(`,
        `    "${url}",`,
        `    headers={"Authorization": "Bearer YOUR_WEBHOOK_TOKEN"},`,
        `    json={"example": "payload"},`,
        `)`,
      ].join("\n"),
    },
    {
      label: "Rust",
      language: "rust",
      code: [
        `// reqwest = { version = "0.12", features = ["json"] }`,
        `reqwest::Client::new()`,
        `    .post("${url}")`,
        `    .bearer_auth("YOUR_WEBHOOK_TOKEN")`,
        `    .json(&serde_json::json!({ "example": "payload" }))`,
        `    .send().await?;`,
      ].join("\n"),
    },
  ];
}

/** Code samples for invoking an App A2A channel (JSON-RPC 2.0 message/send). */
export function a2aSamples(opts: { origin: string; channelUrl: string }): CodeSample[] {
  const url = absolutize(opts.channelUrl, opts.origin);
  const rpcJson = [
    `{`,
    `  "jsonrpc": "2.0",`,
    `  "id": "1",`,
    `  "method": "message/send",`,
    `  "params": {`,
    `    "message": {`,
    `      "role": "user",`,
    `      "parts": [{ "kind": "text", "text": "Hello!" }],`,
    `      "messageId": "msg-1"`,
    `    }`,
    `  }`,
    `}`,
  ].join("\n");

  return [
    {
      label: "curl",
      language: "bash",
      code: [
        `curl -X POST "${url}" \\`,
        `  -H "Authorization: Bearer YOUR_A2A_KEY" \\`,
        `  -H "Content-Type: application/json" \\`,
        `  -d '${rpcJson.replace(/\n/g, "")}'`,
      ].join("\n"),
    },
    {
      label: "TypeScript",
      language: "ts",
      code: [
        `await fetch("${url}", {`,
        `  method: "POST",`,
        `  headers: {`,
        `    Authorization: "Bearer YOUR_A2A_KEY",`,
        `    "Content-Type": "application/json",`,
        `  },`,
        `  body: JSON.stringify({`,
        `    jsonrpc: "2.0",`,
        `    id: "1",`,
        `    method: "message/send",`,
        `    params: {`,
        `      message: {`,
        `        role: "user",`,
        `        parts: [{ kind: "text", text: "Hello!" }],`,
        `        messageId: "msg-1",`,
        `      },`,
        `    },`,
        `  }),`,
        `});`,
      ].join("\n"),
    },
    {
      label: "Python",
      language: "python",
      code: [
        `import requests`,
        ``,
        `requests.post(`,
        `    "${url}",`,
        `    headers={"Authorization": "Bearer YOUR_A2A_KEY"},`,
        `    json={`,
        `        "jsonrpc": "2.0",`,
        `        "id": "1",`,
        `        "method": "message/send",`,
        `        "params": {`,
        `            "message": {`,
        `                "role": "user",`,
        `                "parts": [{"kind": "text", "text": "Hello!"}],`,
        `                "messageId": "msg-1",`,
        `            }`,
        `        },`,
        `    },`,
        `)`,
      ].join("\n"),
    },
    {
      label: "Rust",
      language: "rust",
      code: [
        `// reqwest = { version = "0.12", features = ["json"] }`,
        `reqwest::Client::new()`,
        `    .post("${url}")`,
        `    .bearer_auth("YOUR_A2A_KEY")`,
        `    .json(&serde_json::json!({`,
        `        "jsonrpc": "2.0",`,
        `        "id": "1",`,
        `        "method": "message/send",`,
        `        "params": { "message": {`,
        `            "role": "user",`,
        `            "parts": [{ "kind": "text", "text": "Hello!" }],`,
        `            "messageId": "msg-1"`,
        `        } }`,
        `    }))`,
        `    .send().await?;`,
      ].join("\n"),
    },
  ];
}

export type PromptKind = "agent" | "harness" | "webhook" | "a2a";

function promptData(value: string): string {
  return JSON.stringify(value);
}

/**
 * A ready-to-paste prompt handed to a coding agent (Claude Code, Cursor, ...) so
 * it can wire up the integration directly in the user's codebase. It states the
 * endpoint, auth, exact flow, and links the OpenAPI spec for precise schemas.
 */
export function codingAgentPrompt(opts: {
  origin: string;
  kind: PromptKind;
  id?: string;
  name?: string;
  channelUrl?: string;
}): string {
  const subject: Record<PromptKind, string> = {
    agent: "an Everruns agent",
    harness: "an Everruns harness",
    webhook: "an Everruns app (webhook channel)",
    a2a: "an Everruns app (A2A channel)",
  };
  const intro = [
    `I want to integrate ${subject[opts.kind]} into my application.`,
    ``,
    `Everruns is a headless agent platform that I call over its HTTP API.`,
    `- OpenAPI spec (authoritative schemas): ${resolveOrigin(opts.origin)}/api-doc/openapi.json`,
  ];

  if (opts.kind === "agent" || opts.kind === "harness") {
    const bindKey = opts.kind === "agent" ? "agent_id" : "harness_id";
    return [
      ...intro,
      `- Base URL: ${apiBaseUrl(opts.origin)}`,
      `- Auth: header \`Authorization: Bearer <token>\` (a personal access token, prefix \`evr_pat_\`).`,
      ``,
      `Target ${opts.kind}:`,
      `- ${bindKey}: ${opts.id ?? "<id>"}${opts.name ? `\n- name: ${promptData(opts.name)}` : ""}`,
      ``,
      `Integration flow:`,
      `1. POST /sessions with body {"${bindKey}": "${opts.id ?? "<id>"}"} -> returns a session; keep its "id".`,
      `2. POST /sessions/{id}/messages with body`,
      `   {"message": {"role": "user", "content": [{"type": "text", "text": "<user text>"}]}}`,
      `   to trigger a turn.`,
      `3. GET /sessions/{id}/sse (Server-Sent Events) to stream the response. Watch for`,
      `   "output.message.completed" (final agent message) and "session.idled" (turn done).`,
      `   Alternatively poll GET /sessions/{id}/messages.`,
      ``,
      `Official SDKs are available; prefer them if my project uses one of these:`,
      `- Rust: \`cargo add everruns-sdk\``,
      `- Python: \`pip install everruns-sdk\``,
      `- TypeScript: \`npm install @everruns/sdk\``,
      `They expose sub-clients (sessions, messages, events) and SSE streaming with`,
      `automatic reconnection. The SDK base URL is the \`/api\` root (it appends the`,
      `version). Otherwise call the REST API directly per the flow above.`,
      ``,
      `Please add a small typed client to my codebase that creates a session once,`,
      `sends a user message, waits for the final agent message, and returns it as a`,
      `string. Read the OpenAPI spec above for exact request/response schemas.`,
    ].join("\n");
  }

  if (opts.kind === "webhook") {
    return [
      ...intro,
      ``,
      `I have an Everruns App with a webhook channel:`,
      `- Channel: POST ${absolutize(opts.channelUrl ?? "", opts.origin)}`,
      `- Auth: header \`Authorization: Bearer <webhook-token>\` (or \`X-Everruns-Webhook-Token\`).`,
      ``,
      `Please add code to my application that POSTs a JSON payload to this endpoint`,
      `whenever <my trigger> happens. The payload fields are referenced by the app's`,
      `message template, so include the fields my template expects. The endpoint`,
      `returns 202 with a session id. Use my project's existing language and HTTP library.`,
    ].join("\n");
  }

  // a2a
  return [
    ...intro,
    ``,
    `I have an Everruns App exposed as an A2A (Agent2Agent) agent:`,
    `- JSON-RPC endpoint: POST ${absolutize(opts.channelUrl ?? "", opts.origin)}`,
    `- Auth: header \`Authorization: Bearer <api-key>\`.`,
    `- Protocol: A2A JSON-RPC 2.0, method "message/send" with a user message part.`,
    ``,
    `Please add an A2A client to my application that sends a text message to this`,
    `agent and reads the resulting task/message back. Use my project's existing`,
    `language and HTTP library.`,
  ].join("\n");
}
