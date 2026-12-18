---
title: Claude async tools can compact history between turns
description: Explicit local compaction can now reduce completed Claude async history between turns, retaining original result IDs and fenced journal recovery.
date: 2026-12-17
kind: fix
significance: minor
products: [framework]
surfaces: [code]
links:
  docs: [/capabilities/native-async-tools/]
---

Claude [native async tools](/capabilities/native-async-tools/) can now use explicit
local compaction between completed turns. Running jobs, held waits and staged
answers retain their full protocol history. Summary requests use an ordinary
tool-free driver, and reopening a host retains the journal lineage and completed
call identities.

Configure both capabilities with the Framework's `anthropic` and `web-fetch`
Cargo features:

```rust
use everruns::{Agent, Anthropic, CapabilityRef};
use serde_json::json;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _agent = Agent::builder()
        .provider(Anthropic::from_env()?)
        .model("claude-sonnet-5-5")
        .instructions("Fetch sources and answer questions while they load.")
        .capability("web_fetch")
        .capability(CapabilityRef::with_config(
            "native_async_tools", json!({"tools":{"web_fetch":null}}),
        ))
        .capability(CapabilityRef::with_config(
            "compaction", json!({"strategy":"summarization"}),
        ))
        .build()?;
    Ok(())
}
```

Implicit compaction remains disabled for native async sessions. Native/provider-managed
compaction and other history reducers retain their existing restrictions. The
new cut and recovery behavior is covered by offline mocked-host tests.
