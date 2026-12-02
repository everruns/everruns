---
title: AWS Bedrock
description: Run Everruns agents on models hosted in Amazon Bedrock via the ConverseStream API, with AWS credential and region resolution.
sidebar:
  label: AWS Bedrock
---

<svg role="img" aria-label="AWS Bedrock logo" width="56" height="56" viewBox="0 0 24 24" fill="none" xmlns="http://www.w3.org/2000/svg" style="float: right; margin-left: 16px;"><path d="M12 2L2 7l10 5 10-5-10-5zM2 17l10 5 10-5M2 12l10 5 10-5" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>

Everruns runs agents on models hosted in
[Amazon Bedrock](https://aws.amazon.com/bedrock/) through the Bedrock Runtime
`ConverseStream` API, mapping its provider-neutral messages, tools, and reasoning
onto the Bedrock wire format.

## What you get

- **Bedrock Runtime `ConverseStream`** streaming.
- **Tool calls and reasoning** mapped to provider-neutral Everruns types.
- **AWS credential and region** resolution from explicit fields.

## Configure in Everruns

1. Go to **Settings** → **Providers** and click **Add provider**.
2. Choose **AWS Bedrock**.
3. Enter your AWS credentials as separate fields:
   - **Access key ID**
   - **Secret access key**
   - **Region** (e.g. `us-east-1`)
   - **Session token** (optional, for temporary credentials)
4. Save. Make sure the models you want are enabled in your Bedrock account.

Unlike most providers, Bedrock uses a multi-field credential rather than a single
API key, so each field has its own input.

## Models

Enable the model access you need in the
[Amazon Bedrock console](https://console.aws.amazon.com/bedrock/) first. Everruns
resolves Bedrock model ids to its built-in model profiles for capability and cost
metadata.

## Amazon Ergo 1.0

Use `global.amazon.ergo-1.0` for global cross-region inference, or
`us.amazon.ergo-1.0` to keep inference within US regions. The base model ID
`amazon.ergo-1.0` cannot be invoked directly. Your IAM identity needs
`bedrock:InvokeModel` and `bedrock:InvokeModelWithResponseStream` on the selected
inference profile and its foundation model.

Ergo supports text input, tool calls, JSON Schema output, a 1M-token context, and
up to 131,072 output tokens. It always reasons: choose **Low**, **Medium**, **High**, **Extra High**, or
**Max**. **Off** is not supported. Everruns sends the effort through Bedrock's
`outputConfig.effort` and omits temperature. Native Converse and streamed
ConverseStream calls preserve encrypted reasoning for subsequent tool turns.

When no output limit is supplied, the driver uses 8,192 tokens. Reasoning consumes
part of that limit; keep explicit limits at least that large for normal agent
work. Explicit smaller limits remain in force.

With [prompt caching](/capabilities/prompt-caching/) enabled, Everruns places cache
points on system instructions. Ergo uses its own 30-minute retention. Everruns
omits message and tool cache points, which the current Converse service rejects.
US inference costs 10% more
than global inference, including cache reads and writes.

For the Rust Framework, enable the `bedrock` Cargo feature:

```rust
use everruns::{Model, providers::bedrock::Bedrock};

let model = Model::new(
    "global.amazon.ergo-1.0",
    Bedrock::default_chain().region("us-east-1"),
);
```

Ergo is also available through OpenRouter as `amazon/ergo-1.0`. See
[AWS's Ergo model card](https://docs.aws.amazon.com/bedrock/latest/userguide/model-card-amazon-ergo-1-0.html)
for current regions, capabilities, and pricing.

## Links

- [Amazon Bedrock](https://aws.amazon.com/bedrock/)
- [Amazon Bedrock console](https://console.aws.amazon.com/bedrock/)
- [`everruns-drivers` on crates.io](https://crates.io/crates/everruns-drivers), feature `bedrock`
- [Migrate between providers](/how-to/migrate-providers/)
