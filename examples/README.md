# Framework examples

Start here for complete, readable agent workflows. Each folder owns its prompt,
tools/capabilities, test data, README, and recording scripts. Clone the whole
repository: these Cargo packages depend on local workspace crates.

| Example | Learn | Run from repository root |
| --- | --- | --- |
| [Custom Data Agent Worker](custom-data-agent/) | Run private database tools behind the Platform worker protocol | `cargo run -p everruns-custom-data-agent` |
| [Support](support-agent/) | Combine account facts and policy | `cargo run -p everruns-support-agent` |
| [Everruns Support](everruns-support-agent/) | Search and read a citable docs corpus | `cargo run -p everruns-framework-support-agent` |
| [Code Review](coding-review-agent/) | Execute a fixed reproduction before reporting a defect | `cargo run -p everruns-coding-review-agent` |
| [Research](research-agent/) | Search and fetch primary sources | `cargo run -p everruns-research-agent` |
| [Incident Commander](incident-commander-agent/) | Investigate evidence and persist a safe update | `cargo run -p everruns-incident-commander-agent` |
| [Bashkit Repo](bashkit-repo-agent/) | Modify and verify a repository through a sandboxed shell | `cargo run -p everruns-bashkit-repo-agent` |
| [Code Mode MCP](code-mode-mcp-agent/) | Call a 1,000-tool MCP server from Bashkit scripts, with none of its schemas in the prompt | `cargo run -p everruns-code-mode-mcp-agent` |
| [Poppy Personal Agent](poppy-personal-agent/) | Ask a company's agent for the person over the Personal Agent Protocol | `cargo run -p everruns-poppy-personal-agent -- <company-domain>` |
| [Attached CLI](attached-cli/) | Drive a running session from a second terminal: list, attach, send, cancel | `cargo run -p everruns-attached-cli -- host` |
| [agentd on its own](agentd-standalone/) | Use agentd as your app's backend: push agents and keys, group sessions per customer, read the stream | `python3 examples/agentd-standalone/controller.py` |
| [agentd: tools your app runs](agentd-client-tools/) | The agent calls tools that live in your app; the turn waits for their results | `python3 examples/agentd-client-tools/app.py` |
| [agentd in your own binary](agentd-assistant/) | Embed agentd with a model provider and a tool of your own | `cargo run -p everruns-agentd-example-assistant -- serve --dev` |
| [Foreman](foreman-agent/) | Supervise a coding agent — a session, Codex, or yolop — with a decision service | `cargo run -p everruns-foreman-agent --bin foreman -- demo` |

Each README lists credentials, contrasting scenarios, expected outcomes, and
limits. Support Agent, Everruns Support Agent, Bashkit Repo Agent, and Foreman
use the reference layout: crate metadata and the README stay at the root, executable
code and bundled resources live in `src/`, and recording collateral lives in
`demo/`. Live runs incur provider/search charges.
Offline tests exercise tool behavior, not model quality. The default engine is
in-memory, not durable storage.

Each reference example keeps session execution in `src/main.rs`, its definition
in `src/agent.rs`, and its editable prompt under `src/resources/`. Shared
terminal presentation lives in `demo-support`; it does not change agent behavior.

[Public walkthroughs](https://everruns.com/docs/framework/examples/) explain the code.
[Weekend Concierge Host](weekend-concierge-host/) is a standalone host application:
it answers the agent's `ask_user` questions from a real terminal, which is the
half of that capability an embedding host owns.
[Focused Framework API examples](../crates/everruns/examples/) cover persistence,
session history, workspaces, cancellation, structured questions, and other
individual features.
[Desktop X review](desktop-x-review/) runs against a Platform server: an agent
reads an X profile on a Daytona, E2B or Isolated sandbox desktop.
[Portable agent folders](agents/) use TOML instructions and asset definitions
that import into the Platform or load in Framework and serve hosts.
[Serve examples](serve/) run agents as HTTP services with `everruns-serve`:
[hello](serve/hello/) is the smallest app, [ag-ui](serve/ag-ui/) streams to
AG-UI clients, and [a2a](serve/a2a/) has two agents talking over A2A, one served
and one delegating to it (`cargo run -p serve-example-a2a --bin researcher`), and
[voice](serve/voice/) is a front desk people call from the browser.

[Durable multiplayer chat](cloudflare-durable-chat/) runs the Everruns kernel inside a
Cloudflare Durable Object, with shared conversations, forks, scheduled
follow-ups, and a recoverable history-search child. It is an experimental
advanced host example; see its README for build and Wrangler commands.

## More examples

| Directory | Focus |
| --- | --- |
| [agent-packages](agent-packages/) | Portable agent package bundles |
| [celld-engine](celld-engine/) | Running the Framework Engine on `celld` |
| [cloudflare-data-agent](cloudflare-data-agent/) | Data-analysis agent hosted on Cloudflare |
| [coding-cli](coding-cli/) | Interactive coding CLI host built on the Framework |
| [coordinator-agent](coordinator-agent/) | Multi-agent coordinator workflow |
| [durable-object-agent](durable-object-agent/) | Shared Durable Object application for Cloudflare and `celld` |
| [framework-cli-host](framework-cli-host/) | Minimal terminal CLI host for the Framework |
| [hackernews-reader](hackernews-reader/) | Python SDK agent reading Hacker News |
| [hook-bundles](hook-bundles/) | Lifecycle hook bundles and policy examples |
| [host-shell-agent](host-shell-agent/) | Agent running against a local host shell |
| [mcp-url-elicitation](mcp-url-elicitation/) | MCP URL-mode elicitation flow |
| [openai-steering](openai-steering/) | Mid-turn steering prototype on OpenAI Responses |
| [skills](skills/) | Sample skill archives for testing and discovery |
