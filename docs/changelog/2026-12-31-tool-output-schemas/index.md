---
title: "Code mode shows what a tool returns before calling it"
description: "Shell and Python code mode now show a tool's output schema, so an agent can write a script that picks the right fields without a trial call first."
date: 2026-12-31
kind: improvement
significance: notable
products: [platform, framework]
surfaces: [agent, code]
links:
  docs: [/capabilities/shell-code-mode/, /capabilities/python-code-mode/, /framework/code-mode/]
---

Agents that call tools from scripts can now see what each tool returns. In
[Shell Code Mode](/capabilities/shell-code-mode/), `--help` prints an output
schema below the input schema. In
[Python Code Mode](/capabilities/python-code-mode/), `tools()` lists it as
`output_schema`. The schema comes from the MCP server's `outputSchema`, or from
the output type of a Framework capability tool:

```bash
tools billing list-invoices --help
tools billing list-invoices '{"status":"overdue"}' | jq '.invoices[].total'
```

A script now also gets the structured result such a tool returns, instead of the
text the server wrote for reading. In the Framework it needs no new code; turn
on [code mode](/framework/code-mode/) with the `bashkit` and `openai` features:

```rust
use everruns::{Agent, BashkitShell, CapabilityRef, OpenAI};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let agent = Agent::builder()
    .provider(OpenAI::from_env()?)
    .model("gpt-6.2-sol")
    .capability(BashkitShell::new())
    .capability(CapabilityRef::new("shell_code_mode"))
    .build()?;
# let _ = agent;
# Ok(())
# }
```
