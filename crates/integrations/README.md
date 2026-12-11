# everruns-integrations

> Vendor integrations for Everruns agents, selected independently by Cargo feature.

[Everruns](https://everruns.com) is an agentic runtime and control plane.

Vendor integrations for Everruns, grouped in one published crate. Enable only the vendor features your host needs. Every module implements `everruns-contracts`; the crate has no production dependency on `everruns-core`.

```toml
[dependencies]
everruns-integrations = { version = "0.53", default-features = false, features = ["filesystem", "bashkit"] }
```

```rust
#[cfg(feature = "filesystem")]
use everruns_integrations::filesystem::FileSystemCapability;

#[cfg(feature = "filesystem")]
let _ = std::any::type_name::<FileSystemCapability>();
```

## Features

| Feature | Module | Provides |
|---|---|---|
| `bashkit` | `bashkit` | Bashkit shell and hook execution |
| `boxd` | `boxd` | Boxd cloud sandboxes |
| `brave-search` | `brave_search` | Brave web search |
| `browserless` | `browserless` | Browserless cloud browser |
| `cursor` | `cursor` | Cursor cloud agent |
| `daytona` | `daytona` | Daytona sandboxes |
| `discord-channel` | `discord_channel` | Discord Gateway normalization and scoped text delivery through Channelkit |
| `duckduckgo` | `duckduckgo` | DuckDuckGo search |
| `e2b` | `e2b` | E2B sandboxes and computer use |
| `event-webhooks` | `standard_webhooks` | Standard Webhooks signing and verification |
| `floo` | `floo` | Floo sandboxes |
| `filesystem` | `filesystem` | Session filesystem tools |
| `github` | `github` | GitHub repository tools and the application-owned `GitHub` Framework adapter |
| `image-generation` | `image_generation` | Image generation (GPT Image, Muse, Gemini; stills, GIF, SVG) |
| `kubernetes-sandbox` | `kubernetes_sandbox` | Kubernetes pod sandboxes |
| `lua` | `lua` | Lua code mode |
| `modal` | `modal` | Modal sandboxes |
| `monty` | `monty` | Monty sandboxed Python code mode |
| `openai-decisions` | `openai_decisions` | OpenAI decision services |
| `openrouter` | `openrouter` | OpenRouter provider integration |
| `parallel` | `parallel` | Parallel search |
| `sandbox-guest` | `sandbox_guest` | Guest daemon and client for container sandboxes |
| `slack-channel` | `slack_channel` | Slack channel driver (Events API in, `chat.postMessage` out) |
| `typesafe` | `typesafe` | TypeSafe decisions |
| `web-fetch` | `web_fetch` | Authenticated web fetch |
| `web-search` | `web_search` | Unified web search capability |
| `webhook-channel` | `webhook_channel` | Generic JSON webhook channel driver |

Each module exports capability and connector types for direct registration, plus plugin descriptors for the hosted catalog. Fake/demo capabilities remain in `everruns-test-support`; they are not registered by this crate.

Use `everruns-integrations` for maintained integrations; opt-in AgentID lives in [`everruns-integrations-experimental`](https://docs.rs/everruns-integrations-experimental).

## Documentation

See the [integration guides](https://everruns.com/docs/integrations) and the [API reference](https://docs.rs/everruns-integrations). Each module README documents its vendor configuration.

## License

MIT. See the [repository license](https://github.com/everruns/everruns/blob/main/LICENSE).

## Discord live qualification

The opt-in `discord_channel_live` test sends a split reply to a designated fixture,
checks provider readback and removes only its own message IDs. Set
`DISCORD_APPLICATION_ID`, `DISCORD_GUILD_ID`, `DISCORD_BOT_USER_ID`,
`DISCORD_BOT_TOKEN`, `DISCORD_PUBLIC_KEY` and `DISCORD_TEST_CHANNEL`, then run:

```sh
cargo test -p everruns-integrations --no-default-features --features discord-live-tests --test discord_channel_live -- --nocapture
```

This proves API delivery, separately from native human-origin Gateway admission.
On Linux runners with slow dual-stack DNS, `RES_OPTIONS=single-request-reopen`
can avoid resolver timeouts; DNS pinning and egress checks remain enabled.
