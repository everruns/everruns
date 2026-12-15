---
type: Specification
title: "Providers Specification"
description: "Providers domain model: drivers, services, providers, models, model profiles."
tags:
  - everruns
  - foundations
---
# Providers Specification

## Abstract

Providers are configured AI services. The control plane persists org-scoped
provider records; execution composes each record into a non-serializable runtime
`Provider` containing its open identity, endpoint, headers, authentication, and
wire-protocol driver. Models name that provider through a credential-free
`ModelSpec`.

This spec replaces the "LLM providers" framing. The old name was wrong in a specific way: the database row was already a generic vendor account, but the code layer hard-wired it to exactly one service (chat completion), so every non-chat consumer grew a bypass. The runtime provider model is canonical; persisted HTTP shapes and the published `everruns-core` (`host` feature) model/driver setup adapt into it at the boundary.

## Motivation

Evidence the old model was straining:

1. **Voice realtime** resolved credentials by hardcoded provider-type string (`"openai"`) against `llm_providers` because there was no way to ask for "the realtime service of a configured provider" (`crates/server/src/channels/voice/mod.rs`).
2. **Bedrock** smuggled a JSON credential bundle (access key, secret, region, session token) through the single `api_key` field, the credential model was too narrow.
3. **Embeddings had no home**: knowledge-base hybrid retrieval (`knowledge/runtime-resources/knowledge-bases.md`) had no place to configure an embedding model, even though the same OpenAI/Gemini account already serves embeddings.
4. **Realtime models** (`gpt-realtime-2`) had to be hidden from chat pickers by special-casing because models had no service dimension.
5. **The same logical model** appeared as duplicate, unrelated rows per provider (`claude-sonnet-4-6` via Anthropic, `us.anthropic.claude-...` via Bedrock, `anthropic/claude-sonnet-4.6` via OpenRouter) with nothing connecting them, and bindings broke when a model was moved between providers.
6. **Naming collision**: integration connection plugins were also called "providers" (`ConnectionProviderPlugin`).

## Domain Model

```mermaid
graph LR
    Record["Provider record (org configuration)"] -->|composed at host boundary| Provider["Runtime Provider"]
    Driver["Protocol driver (wire only)"] --> Provider
    Provider -->|selected by open provider key| Spec["ModelSpec"]
    Spec -->|model name| Model["Provider model"]
    Profile["Model Profile (capabilities)"] -->|describes| Model
    Provider -->|offers| Service["Services: chat, embeddings, realtime, ..."]

    classDef code fill:#ffd6a5,stroke:#e07b39,color:#5a3000
    classDef org fill:#c7f0db,stroke:#2d6a4f,color:#1b4332
    classDef catalog fill:#bde0fe,stroke:#3a86a8,color:#023047

    class Driver,Service code
    class Record,Model org
    class Provider,Spec code
    class Profile catalog
```

| Entity | Scope | Meaning |
|---|---|---|
| **Protocol driver** | Code | Reusable wire implementation: request shape, endpoint path, mandated protocol headers, response/stream decoding, retries, and error classification. It has no service identity, hostname, or credentials. |
| **Service** | Code | A typed capability a driver exposes: `chat`, `embeddings`, `realtime`, `images`, `rerank`, ... Only `chat` is implemented today; the set is additive. |
| **Provider record** | Org | Persisted management entity: name, integration kind, encrypted credentials, endpoint/zone, settings, and status. Public HTTP/serde shapes stay stable. |
| **Runtime Provider** | Process | Open provider identity plus endpoint, service headers, async auth, and a protocol driver. Never serializable; debug output redacts values. Many instances may reuse one driver. |
| **ModelSpec** | Configuration | Credential-free provider key + model name. Safe to persist, serialize, include in events, and debug. |
| **Model** | Org | A specific model via a specific provider: provider FK + wire model id + operational flags. The unit that bindings reference. |
| **Model Profile** | Global | The model's identity and metadata: stable key, vendor, service kind, capabilities, limits, pricing. One profile describes N models (one per provider serving it). |

Connectors are the user-scoped sibling concept (see "Providers vs Connections" below): **Connector (code) → Connection (user instance)** mirrors **Driver (code) → Provider (org instance)**.

A shared profile key retains model identity across routes with different prices.
Canonical enumeration reports reference pricing; lookup by the provider and exact
wire ID applies routing-specific rates. See the
[Ergo routing contract](llm-drivers.md#amazon-ergo-on-bedrock).

### Protocol driver and runtime provider

`ChatDriver` is a wire protocol. Each request receives a `ProviderEndpoint`; the
driver appends its protocol path, serializes the exact body, asks the provider
to resolve headers/auth for that attempt, and decodes the wire response. It does
not select a vendor, own a default host, store credentials, or infer service
semantics from a hostname.

`ProviderKey` is an open normalized string. `ProviderRegistry` maps those keys
to runtime providers. Duplicate registration is an error; tests and host
overrides use the explicit replace operation. `ModelSpec::on(provider, model)`
resolves the provider independently and reports the requested key plus sorted
registered keys when missing. Thus two service identities can share one
protocol driver while differing in endpoint, auth, and headers, and downstream
code adds either a service or a new protocol without a central enum edit.

`DriverId`, `DriverDescriptor`, and `DriverRegistry` remain for the published
`everruns-core` (`host` feature) and the hosted provider-management integration. They are a
catalog adapter: descriptor factories compose the same
runtime `Provider`, and execution checks direct runtime providers first. They
must not acquire an independent resolution or execution algorithm. The
high-level `everruns` facade accepts a plain model id and one runtime `Provider`,
then constructs the canonical `ModelSpec` internally.

The `mai` integration is a first-party example layered on a generic protocol:
Microsoft MAI uses the OpenAI-compatible Chat Completions driver while its
runtime provider owns either static `api-key` auth or refreshable Microsoft
Entra auth. Bedrock uses the same provider boundary while retaining the AWS SDK
client in provider-owned auth so ConverseStream framing and SigV4 signing remain
unchanged.

The `meta` driver (`everruns_drivers::meta`) wraps `OpenResponsesProtocolChatDriver` for Meta Model API at `api.meta.ai`. It uses Meta's stateful Responses API, bearer API-key authentication, and host-gated `/models` discovery. Muse profiles keep the Standard and Contributor data-use/pricing tiers distinct. Ember versions retain separate profiles and rate cards; the small-model recommendation follows 1.1, while explicit 1.0 selections and the gateway's unversioned 1.0 alias keep their original costs. The [Meta guide](../../docs/providers/meta.md) documents the versions and official sources.

Each registered driver declares:

- **Identity and display metadata**: driver id, display name, icon.
- **Credential schema**: the fields a provider instance must supply (see "Credentials"). Builds on the `DriverConfig` factory input (api_key + base_url + `ProviderMetadata`, landed in EVE-561) by adding the *declared* shape: form fields for the UI and `validate()`; Bedrock's multi-field credentials become a declared schema instead of JSON smuggled through `api_key`.
- **Services**: which `ServiceKind`s this driver implements. Declared in code, never stored in the database (no drift).
- **Per-service factories**: `chat(&ProviderConnection) -> Arc<dyn ChatDriver>` today; `embeddings(...)`, `realtime(...)` added when those services land. `ChatDriver` is the renamed `LlmDriver` trait; its wire contract (streaming, error types, retry, thinking, prompt cache, compaction) is unchanged and specified in [llm-drivers.md](llm-drivers.md).
- **Model discovery**: `list_models` against the provider account, used by model sync.

`ProviderConnection` is the resolved runtime input to factories: decrypted typed credentials + base URL + settings.

### Service

```rust
enum ServiceKind { Chat, Embeddings, Realtime, Images, Rerank }
```

Adding a service is additive: a new driver trait, a new factory slot on the driver, a service-kind value on model profiles, and a resolver entry point. No speculative service traits are built before their first consumer. `Embeddings` is the first shipped addition: `EmbeddingsDriver` trait wired to `OpenAIEmbeddingsDriver`; knowledge-base hybrid retrieval configuration (`embedding_model_id` on `knowledge_bases`) uses it, see `knowledge/runtime-resources/knowledge-bases.md`.

### Provider

Org-scoped row in the `providers` table (renamed from `llm_providers`):

| Column | Notes |
|---|---|
| `id`, `org_id`, `name`, `status`, timestamps | As before. Public ID prefix stays `provider_`. |
| `driver` | Renamed from `provider_type`. String driver id, validated against the registry at the app layer. |
| `credentials_encrypted` | Replaces `api_key_encrypted` + `api_key_set`. AES-256-GCM envelope-encrypted JSON document matching the driver's credential schema (see `knowledge/security/encryption.md`). A derived `credentials_set` boolean is exposed via API; credential values are never returned. |
| `base_url` | Optional endpoint override, as before. |
| `settings` | JSONB, driver-specific settings, as before. |
| `last_synced_at` | Model-sync tracking, as before. |
| `managed` | Boolean, default false. Host-managed row (EVE-810): the OSS API rejects tenant `PATCH`/`DELETE` on it with `403`; only the host provisions or mutates it. |

Multiple providers per driver are first-class: two Azure OpenAI providers in different regions are two rows with `driver = 'azure_openai'`.

#### Host-managed providers (EVE-810)

An embedder that provisions a provider on an org's behalf, a built-in LLM
offering, a shared internal gateway, a compliance-mandated endpoint, marks the
row `managed = true` (written directly through storage, e.g. from an
`OrgInitializer`; never settable through the OSS create/update API). The OSS
providers service then enforces:

- `PATCH /v1/platform/providers/{id}` and `DELETE /v1/platform/providers/{id}` return `403` (a
  `PolicyError`) for a managed row, so a user with `provider.manage` cannot edit
  its credentials, repoint its `base_url`, or delete it.
- `GET`/`list` continue to work and expose the `managed` flag (credentials are
  never returned regardless).
- Model sync (`POST /v1/platform/providers/{id}/sync-models`) stays allowed: it is
  host-triggered and does not mutate provider configuration.
- Per-org model enablement (enable/disable, favorite) stays tenant-editable: the
  catalog is the host's, but which models an org turns on is a tenant preference.

The UI renders a managed provider read-only in Models → Providers (a "Managed"
badge, no credential form, no delete affordance).

#### Trace links

Providers may expose deep links from session chats to the vendor's
observability dashboard ("trace"/"logs"). The mechanism is provider-agnostic
and template-based:

- A driver declares best-effort default URL templates
  (`DriverId::default_trace_templates`); OpenRouter points at its **Logs** page
  (`https://openrouter.ai/logs`, gated behind the account's "Input & Output
  Logging" Observability setting). OpenRouter does not document a public
  per-generation deep link, so the generation template passes the id best-effort.
- An org stores a per-provider override in `settings.trace`
  (`ProviderTraceConfig`: `enabled`, `generation_url_template`,
  `session_url_template`). Templates support the `{response_id}`,
  `{session_id}`, `{turn_id}` and `{model}` placeholders, so the same mechanism
  works for third-party backends (Langfuse, Helicone, ...) via an override. The
  UI substitutes placeholders, then renders the link only if the result is a
  valid `http(s)` URL (rejecting `javascript:`/`data:` schemes, the templates
  are admin-controlled but rendered as clickable links).
- The Provider API response carries the **resolved** config (driver defaults
  overlaid with the override). `enabled` defaults `false`: vendors retain
  prompt/completion content only when logging is turned on, so the org opts in
  once that is set up, this is the answer to "what if logs are not enabled".

The chat UI renders three link affordances when the session's provider has
trace links enabled: a session-level link in the session header (OpenRouter's
Logs page; Everruns no longer forwards OpenRouter's `session_id`, because since
2026-12-08 a request carrying one goes through OpenRouter's router-side tool
deferral and loses parallel calls and their arguments), a per-turn link on the turn divider, and a
per-generation link beside each assistant message. The assistant message's
provider driver id and `response_id` are stamped onto the message metadata by
the reason atom so the UI can build the link without correlating events. Trace
config is keyed by driver id (the resolved model carries the driver, not the
provider instance id), so when an org runs multiple providers on one driver the
first trace-enabled provider for that driver supplies the templates.

#### Request options (custom headers, cache diagnostics)

A connection may add to every request it carries, beyond endpoint and
credentials. The org stores this in `settings.request_options`
(`ProviderRequestOptions`: `headers`, `cache_diagnostics`) and edits it under
Advanced on the provider page (Models → Providers).

This is connection-level, not agent-level, on purpose: a gateway header or a
diagnostics opt-in describes the *service* an org talks to, not one agent's
behavior, so it belongs beside `base_url` and credentials rather than on every
agent that happens to use the provider.

- **Headers** are merged over the driver's protocol headers and the connection's
  own headers by name, so a configured header replaces rather than duplicates
  one the driver sends. Headers the transport owns (`host`, `content-length`,
  `transfer-encoding`, `connection`, `upgrade`) are rejected at the API instead
  of being silently dropped later.
- **`cache_diagnostics`** asks the provider to report where a prompt prefix
  diverged when a cache read is unexpectedly missing. Honored today by Anthropic
  (`cache-diagnosis` beta); other drivers ignore it.

The options reach the wire generically: `create_chat_driver` wraps the
constructed driver in a decorator that stamps them onto each call's
`LlmCallConfig` (`extra_headers`, `cache_diagnostics`), so no driver has to know
that a connection can carry them, and diagnostics chain to the turn's previous
generation via `previous_response_id`. See
[llm-drivers.md](llm-drivers.md#per-request-headers). A malformed stored blob
resolves to "no options" rather than taking the provider offline.

### Model

Org-scoped row in the `models` table (renamed from `llm_models`). A model means **a specific model via a specific provider**: the concrete, callable unit:

| Column | Notes |
|---|---|
| `provider_id` | FK to `providers`. |
| `model_id` | Wire identifier sent to the provider API (Azure deployment name, Bedrock model id, OpenRouter slug). |
| `profile_key` | Explicit reference to the model profile (see below). Assigned at creation/sync; stored, visible, and correctable, never re-guessed at read time. |
| `enabled`, `is_favorite`, `source`, `last_seen_at`, `provider_metadata` | As before. |
| `display_name` | Optional override; defaults from the profile. |

Bindings (`session.model_id`, `agent.default_model_id`, model-router candidates) reference models. This is deliberate: model selection stays explicit and predictable, with no hidden "which provider serves this call" resolution step in the hot path. Cross-provider failover for the same logical model is expressed through Model Routers (`knowledge/integrations/model-router.md`) with candidates that share a profile, not through resolver magic.

Unique constraint `(provider_id, model_id)` stays. Where an API or UI needs to identify a model-through-a-provider pair, the language is "model X **via** provider Y"; there is no separate join entity or noun.

### Model Profile

The model's identity, promoted from a runtime-computed shadow type to a first-class public entity:

- **Stable key**: `"{vendor}/{model}"` (e.g. `anthropic/claude-sonnet-4.6`, `openai/gpt-5.5`, `openai/text-embedding-3-large`).
- **Service kind**: which service this model belongs to (`chat`, `embeddings`, `realtime`, ...). Pickers filter on it, chat pickers never show `gpt-realtime-2`; embedding configuration only shows embedding profiles. This removes the per-model special-casing the voice spec required.
- **Metadata**: vendor, default display name, capabilities (tools, vision, reasoning, structured output), limits, cost, modalities, reasoning-effort config, speed (service-tier) config, everything `LlmModelProfile` carries today (`crates/contracts/src/model.rs`), still sourced from models.dev cross-referenced with official provider docs (sourcing rules in `knowledge/foundations/models.md` apply unchanged).
- **Sources**: built-in code registry (as today) plus discovered profiles persisted from provider metadata (the OpenRouter `supported_parameters` path). Org-custom profiles are out of scope until self-hosted models need them.
- **Invariant**: every model row has a profile. Discovery that cannot match a known profile creates a minimal one (key derived from the wire id, service `chat`, no cost/limits data, never guessed).

Profile matching heuristics (version normalization, slug mapping) run at **sync/creation time** to assign `profile_key`; reads use the stored assignment.

**Model identity normalization.** One model has a different id at each provider
(`gpt-6.2-sol` at OpenAI, `openai/gpt-6.2-sol` at OpenRouter). Its normal form is
`vendor/model`: the profile key when the registry knows the model, otherwise derived
from the driver's spelling (a first-party driver's bare id is prefixed with its vendor;
a gateway's `vendor/model` id is kept). A custom endpoint's own names have no identity.
The inverse gives the id a provider calls the model by. Model sync compares identities,
so "no longer listed" means no spelling of the model was listed; a stored custom
`profile_key` the registry has since learned is replaced at the next sync. Moving a model
to another provider rewrites its id to that provider's spelling, and is refused when that
provider already has the model (one row per model and provider) or cannot serve it.
Source: `crates/server/src/domains/models/catalog.rs` (`identity`, `provider_spelling`).

Embedded consumers can enumerate the built-in registry for fresh-install menus
and offline fallback instead of maintaining model lists. The registry currently
is the curated selected set; selection does not introduce an independent preset
or promise the entire upstream catalog. Provider-filtered enumeration preserves
point lookup's capability masking. Identity-bearing entries keep variants and
service kinds distinct from model families; live discovery remains authoritative
for provider request ids and account availability. Registry order is deterministic,
not a recommendation or flagship ranking. See the [typed enumeration adapter](../../crates/contracts/src/model_profiles.rs) and
[registry implementation](../../crates/contracts/src/model_profile_data/profiles.rs).

## Resolution Contract

### Model-bound resolution (chat)

Resolution has two independent results:

1. binding → persisted model row → credential-free `ModelSpec` (provider public
   identity + wire model name);
2. exact org/provider identity → provider record → decrypt credentials → compose
   runtime `Provider` with the registered protocol implementation.

The worker model DTO carries only the model and provider identities. It fetches
provider configuration through the authenticated internal provider RPC, scoped
by the turn's org and exact provider id, then executes through the same runtime
provider registry used in-process. Credentials never ride in model DTOs.

The **fail-closed key resolution contract** in
[llm-drivers.md](llm-drivers.md) remains unchanged: tenant paths use database
credentials only and never fall through to environment values.

### Service-bound resolution (non-chat)

New entry point for consumers that need a service rather than a chat model:

```
resolve_service(org, ServiceKind, binding) -> (ProviderConnection, service client)
```

Selection: explicit `provider_id` on the consumer's binding (e.g. the voice connection's `provider_id` field) wins; otherwise an org-level default provider per service; otherwise the single active provider whose driver declares the service. "First active provider matching a type string", the old voice behavior, is removed. Resolution failures surface structured "no provider configured for {service}" errors, fail-closed.

All three tiers are implemented. The org-default-per-service tier reads an org-settings map (`organization_settings.default_provider_per_service`, `ServiceKind` → provider id) set via `PATCH /v1/platform/orgs/{org}` (`default_provider_per_service`). It is consulted only when no explicit binding is supplied, and it is fail-closed: a configured default that is missing, inactive, or whose driver does not declare the service errors rather than falling through to the active-provider scan. An unset default for a service falls through to that scan as before. Voice realtime plumbs the per-connection binding: the create/attach request bodies carry an optional `provider_id` (the realtime provider connection's public id), passed straight through as `resolve_service(org, Realtime, provider_id)`. When omitted it falls back to the org default (or the single realtime-capable provider); an unknown binding or one whose driver does not declare the realtime service is rejected with `400` rather than the generic provider `502`. The resolved provider id is persisted on the voice connection's leased-resource metadata.

Consumers and their paths:

| Consumer | Path |
|---|---|
| Agent chat turns | Model-bound resolution (above) |
| Voice realtime | `resolve_service(org, Realtime, voice_connection.provider_id)`, optional per-connection `provider_id` binding on the create/attach bodies; omitted falls back to the org default or the single realtime-capable provider; an unknown/non-realtime binding is a `400` |
| Knowledge-base embeddings (future) | `resolve_service` with an embedding model selection |
| Model sync | Per-provider, via the driver's `list_models` with the provider's connection |
| Utility LLM | **Not a provider consumer.** Stays system-owned and env-configured by design (`knowledge/operations/utility-llm.md`) |
| Usage tracking | Unchanged: records provider/model as event-sourced strings, not FKs (`knowledge/security/usage-tracking.md`) |

## Credentials

The credential schema is a shared primitive between drivers and connectors:

- **Schema**: named fields with a type (`password`, `text`, `url`), required flag, optional placeholder / help text / default value, and optional mutually-exclusive **group** label. Drivers and connectors declare schemas the same way (`crates/contracts/src/credential_schema.rs`); the Settings UI renders both with one form component that lays out discrete typed inputs (multi-field credentials, grouped alternatives), no hand-authored JSON.
- **Validation**: ungrouped required fields must be present; fields sharing a group label form one alternative method, and at least one group must be complete (`CredentialFormSchema::validate`). Connectors additionally declare async `validate()` against the upstream API.
- **Environment names**: a driver's credential field also declares the variables that driver's *vendor SDK* reads (`FormField::env`, plus alternates the vendor honors), and the driver declares its endpoint variable as `DriverDescriptor::base_url_env`. Same declaration, both front doors: env resolution walks it with the same group semantics `validate` enforces, so a half-populated alternative configures nothing. Connectors are user-scoped accounts and leave it empty. A driver that declares nothing is never configured from the environment. Declaring a name reads nothing — see the Key Resolution Contract in [llm-drivers.md](llm-drivers.md) for who may pair a declaration with a lookup.
- **Storage**: the submitted field map is assembled into one credential document (`assemble_credential_document`) and encrypted with the AES-256-GCM envelope (`knowledge/security/encryption.md`); values are never returned by any API. A lone `api_key` is stored as the raw key; multi-field credentials are stored as a JSON object keyed by field name. At driver-construction time the document is parsed back into the typed `DriverConfig::credentials` map (`parse_credential_document`), the single point where the stored string becomes typed fields for every path (server, worker, sync, dev).

Simple drivers declare a one-field schema (`api_key`). **Bedrock** declares `access_key_id`, `secret_access_key`, optional `region`, optional `session_token`. **MAI** declares two grouped methods, an Azure AI Foundry `api_key`, or first-class Microsoft Entra ID OAuth fields (`tenant_id`, `client_id`, `client_secret`, optional `scope`/`authority`). Their drivers read the typed `DriverConfig::credentials` fields rather than parsing JSON out of `api_key`. The provider's endpoint stays the first-class `base_url`, not a credential field.

Because the stored document is keyed by field name, existing Bedrock/MAI rows (which already hold such a JSON document) and existing single-key rows resolve unchanged, no re-encryption or data migration is required.

Env-var fallbacks for dev (`DEFAULT_*_API_KEY`, startup materialization into the default org) keep their existing semantics, mapped onto the credential document.

Driver crates do **not** read the process environment for credentials; they only declare which variables their vendor uses. Credentials reach a driver through its constructor or `DriverConfig` (resolved from the encrypted database on the server path). Env-based loading for standalone/dev/CLI use is the single, injectable `CredentialProvider`/`EnvCredentialProvider` boundary in `crates/contracts/src/credential_provider.rs`, which is the only place that pairs a declaration with a real lookup; the server never constructs an `EnvCredentialProvider`, and the provider isolation guard enforces that. See the Key Resolution Contract in [llm-drivers.md](llm-drivers.md).

### Credential check before storage

A key that the provider will reject must not be accepted silently. Stored
blind, it is encrypted into the org and only surfaces at the first agent run,
far from where the user entered it, which is exactly what org setup (a new
user's first key) can least afford.

`POST /v1/platform/providers/check-credentials` probes a *candidate* credential with a
read-only `list_models` call and persists nothing, so a rejected key never
reaches storage. It takes the credential inline rather than a provider id
precisely because the interesting moment is before any provider row exists.
`provider.manage` gates it, and a supplied `base_url` passes the same SSRF
validation as create, since the check makes a real outbound request.

The outcome is classified from the driver's `LlmErrorKind`, assigned at the
provider boundary where status and body are still available. Only an
authentication failure proves the key is bad and blocks the caller; a driver
without a discovery endpoint and an unreachable provider both say nothing about
the key, so setup proceeds rather than dead-ending a user behind an unprovable
check (offline, air-gapped, or provider outage). Response messages are fixed
strings: the provider's response body is logged server-side, never echoed.

The same probe backs every provider form in Settings, not just org setup, and
runs on input rather than behind a "test" button (`use-credential-check.ts`):
verification that needs a click is verification most people skip, so a bad key
is caught where it was pasted. A typing pause debounces it and a stale response
is dropped, so the cadence is bounded by pauses in typing, not by keystrokes.
Settings treats the verdict as **advisory** where setup treats it as a gate: a
rejection is surfaced but never blocks saving, because a key can be valid for an
org the probe cannot see, and a provider the user meant to add is worth more
than an unprovable check.

### OAuth provider connection

A driver may additionally declare an **interactive OAuth connect flow** so an org admin can connect a provider by authorizing in the browser instead of pasting a key. This is a second way to *populate* the credential document, not a second credential model: the flow always ends by writing a long-lived credential into `credentials_encrypted`, exactly where a hand-typed key lands. Runtime resolution is unchanged, and non-admin users are unaffected, they never authorize; they use models served by the org provider against the one stored credential, as before.

The capability is declared, not special-cased, mirroring services and credential schema:

- `DriverDescriptor::oauth: Option<DriverOAuthConfig>` (`crates/contracts/src/driver_registry.rs`). `Some` makes "Connect with {provider}" available; `None` means manual entry only. `DriverOAuthConfig` carries the authorize/token endpoints and a `DriverOAuthFlow` wire-flavor discriminator. Adding OAuth to another driver is filling in this field plus a `DriverOAuthFlow` variant, **no new endpoints**.
- Two org-scoped endpoints under the existing provider resource drive every OAuth driver: `GET /v1/platform/providers/{id}/oauth/authorize` (redirects to the provider with PKCE) and `GET /v1/providers/{id}/oauth/callback` (exchanges the code, stores the credential, redirects to Models → Providers). Both require `provider.manage`.

**OpenRouter** is the first driver to declare it (`DriverOAuthFlow::OpenRouterPkce`). OpenRouter's one-click PKCE flow returns a *user-controlled API key*; the admin authorizes once and the key is stored org-wide. The authorize redirect sets `key_label` to `Everruns <org name>` (capped at OpenRouter's 100-character limit) so the consent screen and the created key are named for this organization. PKCE uses a public client (no client id/secret or app registration). Note OpenRouter's callback URL must be HTTPS on port 443 or 3000 for non-localhost deployments.

**Security model.** The flow is CSRF-protected by an HttpOnly, `SameSite=Lax`, 10-minute state cookie bound to the provider id, org id, and the browser's PKCE verifier; the CSRF token also rides in the callback URL so it round-trips regardless of provider echo behavior. The callback re-checks `provider.manage` and validates the cookie before storing anything, so a forged callback cannot inject an attacker's credential. The token-exchange endpoint is driver-declared (not user input) and still passes SSRF validation as defense-in-depth.

**Return destination.** Authorize accepts only the bounded setup destination,
capturing the current resolved organization's public identity inside the signed
pending state. Success and cancellation return to that Configure step; ordinary
connections keep the Providers destination. Missing or invalid state falls back
to Providers, never a browser-supplied URL. Success feedback names the connected
account for model review, but the UI must confirm it against the current org's
inventory; query parameters confer no authority. Existing connections and model
defaults are unaffected by returning from sign-in.

## Providers vs Connections

Two deliberately separate front doors over shared plumbing:

| | **Provider** | **Connection** |
|---|---|---|
| Scope | Organization | User |
| Purpose | Infrastructure that runs agents; spends org money | User's identity on an external service, used by tools |
| Configured by | Org admins (Models → Providers) | Each user (Settings → Connections) |
| Resolution | Per LLM/service call, cached, **fail-closed** | Lazy at tool execution time |
| Visibility | Org-visible | Private to the owning user |
| Code unit | Driver (`DriverRegistry`) | Connector (plugin registry) |

They are not merged: merging would entangle the fail-closed billing invariant with the user-privacy model of connections. What they share is the descriptor layer, credential schema, validation, encryption, form rendering, so adding a new provider driver feels exactly like adding a new connector.

Terminology cleanup on the connector side: `ConnectionProviderPlugin` and "connection provider" become **connector** (`ConnectorPlugin`), eliminating the second meaning of "provider". See `knowledge/integrations/user-connections.md`.

## API Surface

Renames, no compatibility aliases:

| Old | New |
|---|---|
| `GET/POST /v1/llm-providers` | `GET/POST /v1/platform/providers` |
| `GET/PATCH/DELETE /v1/llm-providers/{id}` | `GET/PATCH/DELETE /v1/platform/providers/{id}` |
| `POST /v1/llm-providers/{id}/sync-models` | `POST /v1/platform/providers/{id}/sync-models` |
| `GET /v1/llm-providers/config` | `GET /v1/platform/providers/config` |
| `GET/POST /v1/llm-providers/{id}/models` | `GET/POST /v1/platform/providers/{id}/models` |
| `GET /v1/llm-models`, `/v1/llm-models/{id}` | `GET /v1/platform/models`, `/v1/platform/models/{id}` |
|, | `GET /v1/platform/model-profiles`, `GET /v1/platform/model-profiles/{vendor}/{model}` (read-only catalog; the key's two segments map to two path segments, so the embedded `/` never needs URL-encoding) |
|, | `GET /v1/platform/models/{id}/siblings` (models sharing the profile, powers "rebind via another provider") |

Request/response field renames follow: `provider_type` → `driver`, `api_key` → typed credential fields per schema, `api_key_set` → `credentials_set`. Model responses gain `profile_key` and embed the profile (as `LlmModelWithProvider.profile` does today).

## Refactor Inventory (no legacy left behind)

The acceptance bar for this refactor: `rg -i "llm_provider|llm-provider|LlmProvider|llm_model|llm-model|LlmModel|provider_type"` returns no hits outside migration history and CHANGELOG. Migrations rename in place (PostgreSQL `ALTER TABLE ... RENAME`); per `knowledge/operations/migrations.md`, no data is dropped.

| Area | Work |
|---|---|
| DB | Rename `llm_providers` → `providers`, `llm_models` → `models`; `provider_type` → `driver`; `api_key_encrypted` → `credentials_encrypted` (existing keys wrapped as `{"api_key": ...}` documents, re-encryption not required, the envelope is unchanged); add `models.profile_key` (backfilled via the existing normalization matcher); persisted discovered profiles table. FKs (`model_routers`, sessions/agents bindings) follow renames. |
| Core (`crates/core`) | `llm_models.rs` → `provider.rs`/`model.rs` types (`Provider`, `Model`, `ModelProfile`, `ServiceKind`); `driver_registry.rs`: `LlmDriver` → `ChatDriver`, registry keyed by string driver id, driver descriptor with credential schema + service factories; `provider_resolution.rs`: `LlmProviderStore` → `ProviderStore`; `llm_model_profiles.rs` → profile registry with stable keys. |
| Vendor modules in [`everruns-drivers`](../../crates/drivers/drivers/src/lib.rs) | Register as driver descriptors (credential schema, services, factories). Bedrock drops JSON-in-api_key parsing in favor of its schema. |
| Server | Storage layer, repositories, domains, `seed.rs`, `llm_resolver.rs` → `provider_resolver.rs` (+ `resolve_service`), `model_sync.rs`, API modules `llm_providers.rs`/`llm_models.rs` → `providers.rs`/`models.rs`, OpenAPI schema, voice credential resolution rerouted through `resolve_service`. |
| Worker / runtime / CLI / examples | Adapter types and gRPC contracts follow core renames. |
| UI (`apps/ui`) | `lib/api/llm-providers.ts` → `providers.ts`, hooks, Models → Providers pages (credential forms rendered from driver schemas), model pages grouped by profile with provider as secondary dimension, service-kind filtered pickers. |
| Connector side | `ConnectionProviderPlugin` → `ConnectorPlugin`; shared credential-schema/validation primitives extracted; `knowledge/integrations/user-connections.md` updated. |
| Specs & docs | `knowledge/foundations/llm-drivers.md` restructured to the ChatDriver wire contract (entity/resolution/key-management content moves here); `knowledge/foundations/concepts.md`, `knowledge/foundations/models.md`, `knowledge/operations/voice.md`, `knowledge/security/usage-tracking.md`, `knowledge/runtime-resources/knowledge-bases.md`, `docs/` (including `docs/how-to/migrate-providers.md`), `knowledge/test-cases/` updated to the new vocabulary. |
| Tests | Unit/integration/repository tests follow renames; new coverage: credential-schema validation, profile assignment at sync, `resolve_service` selection and fail-closed behavior, multi-provider-per-driver resolution. The fail-closed env-leak test is preserved under the new resolver name. |

## Phasing

PR-sized slices, each leaving the tree green and self-consistent (code + specs + tests move together):

1. **Core domain types and registry**: `ServiceKind`, driver descriptor with credential schema and service factories (building on `DriverConfig`/`External` from EVE-561), `ChatDriver` rename, profile keys. No DB change.
2. **DB + storage rename**: migrations, storage traits, repositories, seeds, resolver rename, `profile_key` backfill.
3. **API + UI rename**: routes, OpenAPI, UI pages/hooks/clients, profile catalog endpoint, picker grouping.
4. ✅ **Service resolution**: `resolve_service(org, ServiceKind, binding)` (all three tiers: explicit binding, org-level default-provider-per-service, and active-provider-declaring-service), voice realtime rerouted through it (`ServiceKind::Realtime`, fail-closed). The org default-per-service tier (EVE-569) is stored on `organization_settings.default_provider_per_service` and editable via the org PATCH API + Models → Defaults.
5. **Connector alignment**: shared credential primitives, `ConnectorPlugin` rename.
6. ✅ **First new service**: `EmbeddingsDriver` + knowledge-base hybrid retrieval configuration (closes the open question in `knowledge/runtime-resources/knowledge-bases.md`).

## Design Decisions

| Question | Decision | Rationale |
|---|---|---|
| Runtime registry? | `ProviderRegistry` | Execution selects configured service instances; `DriverRegistry` remains the descriptor-backed catalog adapter and delegates runtime-provider execution to the same registry. |
| Registry key: enum or string? | Open normalized string | Provider and driver ids accept downstream values without a central enum edit; built-in associated constants are conveniences only. |
| Where do services live? | Declared by the driver in code | DB storage would drift from what the code can actually do. |
| Separate join entity between model and provider? | No | A model *is* "a specific model via a specific provider", the join. `(provider_id, model_id)` is unique; "model X via provider Y" needs no third noun. |
| What do bindings reference? | Concrete models | Explicit and predictable; no hidden provider selection per call. Cross-provider failover is a Model Router concern (candidates sharing a profile). |
| Model identity layer? | Promote Model Profile | It already existed as a runtime-computed shadow; promotion (stable public key, stored assignment) beats inventing a new entity. |
| Merge providers and connections? | No | Different scope, trust model, and resolution path; share only the credential descriptor plumbing. |
| Utility LLM through providers? | No | Deliberate system-owned exception (`knowledge/operations/utility-llm.md` non-goals). |
| Descriptor-backed hosted catalog? | Adapter only | Stored `ResolvedModel` and descriptor inputs convert before execution into the same `ModelSpec` and runtime-provider registry path. No independent execution semantics exist. |

## Source Index

The refactor has landed; current implementations live at:

- `crates/contracts/src/provider.rs`, `Provider` entity + `DriverId`
- `crates/contracts/src/runtime_provider.rs`, runtime `Provider`, open
  `ProviderKey`, async/body-aware auth, endpoint redaction, and
  `ProviderRegistry`
- `crates/contracts/src/model_spec.rs`, credential-free execution model
  selection
- `crates/contracts/src/model.rs`, `Model` / `ModelWithProvider` entity types
  (re-exports `ModelProfile`/`ModelVendor`/etc. from `everruns-model-profiles`)
- `crates/contracts/src/model_profile_data/`, own crate: `ModelProfile`/`ModelVendor`/`ServiceKind`
  types (`types.rs`) and the built-in profile registry and lookup logic
  (`profiles.rs`), keyed by a plain provider wire-id string rather than
  `DriverId` so it does not depend on `everruns-provider`;
  `crates/contracts/src/model_profiles.rs` adapts the `DriverId`-typed API
  existing callers use
- `crates/contracts/src/model_discovery.rs`, host-side catalog presentation: driver `list_models` plus the OpenAI-compatible `GET <base>/models` fallback for endpoints the drivers decline, profile enrichment, and picker ranking (ported from yolop, which had reimplemented all of it), plus `search_provider_models`, a substring search across several providers' catalogs at once, returning provider-qualified exact ids. Partial results are the contract: a provider with no catalog is skipped, one that errors is reported in `provider_errors`, and the rest still return matches
- `crates/contracts/src/driver_registry.rs`, wire-only `ChatDriver`; transitional
  `0.17.x` descriptor/catalog adapter and typed credential configuration
- `crates/contracts/src/credential_schema.rs`, declared credential form schema (typed fields, groups, validation) + credential-document assemble/parse
- `crates/core/src/provider_resolution.rs`, `ProviderStore` + `ResolvedModel`
- `crates/server/src/services/provider_resolver/mod.rs`, fail-closed resolution (`resolve_service`)
- `crates/server/src/domains/models/sync.rs`, model discovery
- `crates/server/src/domains/providers/credential_check.rs`, pre-store credential probe + failure decision
- `crates/server/src/api/providers/`, `crates/server/src/api/models.rs`, REST API
- `crates/server/src/channels/voice/mod.rs`, realtime credential resolution (routed through `resolve_service`)
- `crates/contracts/src/connector.rs`, connector plugin trait
- `apps/ui/src/app/(main)/settings/providers/`, provider settings UI

## Personal ChatGPT plan connections

ChatGPT grants belong to a user and their exact personal runtime principal.
Management visibility does not imply runtime access: org administrators cannot
borrow another user's grant, and Playground and shared defaults cannot use it.
There is no feature flag: connecting the ChatGPT provider is the opt-in, and
the per-user grant already keeps it out of shared execution.

The shared [ChatGPT and Codex drivers](../../crates/drivers/drivers/src/chatgpt/mod.rs)
own OAuth validation, issuing-client binding, request shaping, streaming, and
refresh sequencing. Hosts own browser navigation and storage. Everruns uses an
encrypted [control-plane token store](../../crates/server/src/domains/user_connections/chatgpt/mod.rs)
and a database lease across replicas; workers get only access tokens through
session-scoped resolution. All connection mutations use that lease and an
attempt generation, so cancellation/deletion cannot be undone by a late callback.
Rotation persists the full token pair before using it. Disconnect revokes before
clearing; failure retains the grant. Registration survives reconnect.

The framework driver and server connection APIs remain available, but the
Platform UI hides ChatGPT Plan from provider setup, provider pages, and model
selection. Everruns has no registered web OAuth client and callback for this
flow. OpenAI's [open-source plan flow](https://developers.openai.com/siwc/token-sharing-open-source/sign-in)
requires a `127.0.0.1` callback; remote browser users cannot reach a server's
loopback listener. The framework's local helper and protected credential transfer
remain available to hosts, with validated installation, signature, nonce, issuing
client, and subject. See the [framework guide](../../docs/features/chatgpt.md).

Yolop consumes the same driver package and credential types. Its settings
adapter supplies a cross-process lease and an atomic compare-and-save so an
external login/logout cannot be overwritten by an in-flight refresh.

OAuth hosts assemble Codex and plan providers through one
[typed builder](../../crates/drivers/drivers/src/codex/driver.rs), so chat and
model discovery share the same authenticated provider and cannot drift. The
grant's route is a typed value, never a string parsed from provider metadata.
The upstream API is generic over a host token store, never a file path; file
persistence and locking stay in the host. There is no cross-driver auth enum:
each driver exposes only the auth it supports, and an impossible combination
fails at construction with a named error rather than at the first request.
Every chat driver implements `list_models` under its own auth policy, Codex
included, so discovery needs no provider allowlist.

## Decision model services

The same runtime provider may expose chat, decisions and embeddings using one authentication owner.
Decision protocol contracts live in contracts and concrete implementations in the existing drivers
crate. Tenant catalog rows persist their service and canonical profile identity at writes; model
namespaces are opaque during runtime account selection. See [Decision Service](../operations/decisions-service.md)
for authority, policy and accounting, and [catalog source](../../crates/server/src/domains/models/catalog.rs)
for assignment. The decision default is an exact model selection, independent of the chat default
and deployment utility decisions.
