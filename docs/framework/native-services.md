---
title: Native services
description: Bind application-owned credentials to Browserless tools, with optional image generation using the shared native integrations.
---

Enable the `browserless` Cargo feature and bind a credential. The binding installs the existing native tool implementation on real Engine contexts. It does not require Server connection records or its account-selection UI.

```rust
use everruns::{Agent, Model, services::ApiKey};

let agent = Agent::builder()
    .instructions("Research on the web and close browser sessions when done.")
    .model(Model::new("gpt-6.2-sol", everruns::OpenAI::from_env()?))
    .browserless(ApiKey::new(std::env::var("BROWSERLESS_API_TOKEN")?))
    .build()?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

`ApiKey` redacts `Debug`; credentials are never serialized with agent configuration. Implement `services::Credentials` for vault-backed or rotating keys. Credential acquisition happens when a vendor tool executes; errors are sanitized, and an explicitly bound provider does not fall back to another application's account. These credentials grant access to the selected vendor account, so use scoped vendor keys and agent instructions appropriate to that account.

| Service | Native behavior |
| --- | --- |
| Browserless | Open/reconnect/close browser sessions, navigate, read, interact and capture results using the shared browser operations |

Browser state belongs to the Engine session's service storage. Use a durable Engine profile and protected secret storage when resources must survive process loss.

The [native services example](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/service_credentials.rs) uses a real model:

```bash
cargo run -p everruns --features openai,browserless \
  --example service_credentials
```

The default task opens a public page and closes the browser. Custom tasks can incur vendor costs.

Image generation is available independently through `images` and `everruns::images`. See the [image generation example](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/image_generation.rs) for real provider credentials and generated artifacts. Named agent delegation uses the existing [coordinator API](/framework/coordination/); members retain their own model, instructions and capabilities.
