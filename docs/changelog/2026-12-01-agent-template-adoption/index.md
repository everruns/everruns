---
title: Adopt agent templates with guided setup
description: Agent packages can declare setup inputs and requirements, with resumable configuration, GitHub snapshot adoption, and a separate activation step.
date: 2026-12-01
kind: feature
significance: major
products: [platform, cloud, framework]
release: "0.54.0"
cloud: 2026-12-02
surfaces: [ui, api, cli, agent, code]
links:
  docs: [/reference/agent-package/]
---

Agent authors can now publish packages with a `setup` contract. Import opens a
form for the package's inputs, saves progress, and checks the destination's
requirements. The agent stays paused while its channels and credentials are
configured. **Start agent** publishes its channels and enables its schedules.

![Housekeeping setup with repositories, owner, Slack channel and timezone](./setup@2x.png)

GitHub previews offer **Adopt template** for a reviewed snapshot, keeping source
provenance without synchronizing local customization back to the template.
Setup inspection, save and activation are also available through CLI and MCP.
See the [agent package reference](/reference/agent-package/) for the contract.

```toml
[setup]
version = 1
[setup.inputs]
type = "object"
required = ["owner"]
[setup.inputs.properties.owner]
type = "string"
title = "Maintenance owner"
```

The public Everruns skill includes authoring and adoption guidance, with a
complete Housekeeping example containing a worker, Slack channel and schedules.

Framework hosts resolve inputs before building an agent (`everruns` with its
default features, plus `serde_json`):

```rust
use everruns::{AgentPackage, PackageError};

fn adopt(template: &AgentPackage) -> Result<AgentPackage, PackageError> {
    template.configure(&serde_json::json!({"owner": "maintenance-team"}))
}
```
