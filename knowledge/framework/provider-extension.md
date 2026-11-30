---
type: Specification
title: "Framework Provider Extension Boundary"
description: "Why credential-free model identity is separate from open provider execution."
tags:
  - everruns
  - framework
  - providers
---

# Framework Provider Extension Boundary

## Intent

Model selection is application configuration; provider execution is an open
extension. The Framework therefore keeps model identity credential-free and
pairs a plain provider-visible model id with a provider assembly that supplies
protocol behavior, endpoint configuration, and authentication at the trusted
host boundary. An ordinary Framework agent accepts one provider; the facade
constructs the execution-facing `ModelSpec` internally when the agent builds.

This separation lets applications name, compare, store, and route models
without carrying secrets. It also lets a new provider integrate without adding
a closed model variant or teaching application code provider-specific
branches.

## Contract

- Model identity must be safe to log and move through application values.
- Provider configuration owns credentials and must redact them from diagnostic
  output.
- Application code selects a live model with `.provider(provider).model(id)`;
  it does not construct a `ModelSpec` or bundle provider configuration into a
  model value.
- An agent accepts exactly one provider until the Framework has a concrete
  application-level multi-provider routing contract. Missing or multiple
  providers fail during agent construction.
- Deterministic simulation may bundle its private offline provider because it
  has no endpoint or credential configuration.
- The simulator is a **test double**, and public documentation must present it
  as one. It runs no inference, so framing it as an "offline" mode of the
  product (rather than of a test) tells a reader Everruns can serve models
  without a vendor, which it cannot. Quickstarts may use it to prove wiring
  without an API key, and must say that is what they are doing.
- Request defaults travel in a credential-free `ModelBinding` beside the
  unchanged `ModelSpec` identity. Defaults are scoped to that exact account and
  wire model; they never enter provider options or the resolver's identity cache.
  Explicit message and live controls win. Provider default and explicit Off are
  distinct, including for arbitrary custom drivers.
- Built-in provider conveniences and custom providers converge on the same
  resolution and execution path.
- Provider-specific protocol differences remain behind the driver boundary.
- Request budgeting uses the driver's pure model/endpoint projection, shared with
  serialization. Custom provider keys require no core branch. Unmodified custom
  drivers keep conservative budgeting; opting in must describe the wire input.
- Provider wrappers preserve the configured endpoint and history-summarization
  refusal. Planning must not perform I/O, fetch credentials or run historical work.
- Unknown completion reasons cannot authorize summary installation. Runtime-only
  reduction observations are separate from provider options. See
  [Compaction](../runtime-resources/compaction.md).
- A driver owns the names of the environment variables it can be configured
  from, declared on its own credential fields and following that vendor's SDK
  convention. No central mapping keyed by driver id: it can express only one
  key, and a multi-field driver would silently resolve nothing. Declaring a name
  reads nothing, so the declaration is identical on every deployment, and a
  driver that declares none is configured only explicitly. Pairing declarations
  with a real lookup belongs to standalone/CLI/dev entrypoints, per the
  fail-closed Key Resolution Contract in
  [LLM drivers](../foundations/llm-drivers.md).

The exact driver trait, provider constructors, and stream events live in the
public API reference. Framework usage lives in the public [Models and
Providers](../../docs/framework/models-and-providers.md) guide, which includes
custom providers. Application versus
host ownership remains canonical in [Application API
Boundaries](application-api.md).
