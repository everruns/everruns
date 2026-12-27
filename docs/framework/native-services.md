---
title: Native services
description: Bind application-owned credentials to Cursor and Browserless tools, with optional image generation using the shared native integrations.
---

Enable each integration independently with `cursor` or `browserless`. These values install the existing native tool implementations on real Engine contexts. They do not require Server connection records or its account-selection UI.

```rust
use everruns::{Agent, Model, services::ApiKey};

let agent = Agent::builder()
    .instructions("Delegate coding tasks, inspect results, and clean up resources when done.")
    .model(Model::new("gpt-6.2-sol", everruns::OpenAI::from_env()?))
    .cursor(ApiKey::new(std::env::var("CURSOR_API_KEY")?))
    .browserless(ApiKey::new(std::env::var("BROWSERLESS_API_TOKEN")?))
    .build()?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

`ApiKey` redacts `Debug`; credentials are never serialized with agent configuration. Implement `services::Credentials` for vault-backed or rotating keys. Credential acquisition happens when a vendor tool executes; errors are sanitized, and an explicitly bound provider does not fall back to another application's account. These credentials grant access to the selected vendor account, so use scoped vendor keys and agent instructions appropriate to that account.

| Service | Native behavior |
| --- | --- |
| Cursor | Launch, inspect, follow up, list and delete Cloud Agents; inspect conversation/model/repository/key metadata |
| Browserless | Open/reconnect/close browser sessions, navigate, read, interact and capture results using the shared browser operations |

Browser state belongs to the Engine session's service storage. Use a durable Engine profile and protected secret storage when resources must survive process loss.

The [native services example](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/service_credentials.rs) uses a real model and one selected service:

```bash
cargo run -p everruns --features openai,cursor,browserless \
  --example service_credentials -- cursor
```

Replace `cursor` with `browserless` to run the browser task. The default Cursor task only lists models. The browser task opens a public page and closes the browser. Custom tasks can incur vendor costs.

Image generation is available independently through `images` and `everruns::images`. See the [image generation example](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/image_generation.rs) for real provider credentials and generated artifacts. Named agent delegation uses the existing [coordinator API](/framework/coordination/); members retain their own model, instructions and capabilities.
