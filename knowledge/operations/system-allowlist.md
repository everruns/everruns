---
type: Specification
title: "System-wide Outbound Allowlist"
description: "System-wide outbound allowlist (\"green list\")."
tags:
  - everruns
  - operations
---
# System-wide Outbound Allowlist

## Intent

An optional, host-owned global allowlist ("green list") of well-known public
resources that the egress boundary permits for tenant/agent-directed outbound
traffic. It is a deployment-wide safety net that constrains capability, MCP,
integration, and generic runtime HTTP traffic to a curated set of trusted public
services, independently of per-agent/session `NetworkAccessList`.

Unlike `NetworkAccessList`, this is **not** end-user or agent configuration. It
is an internal, maintainer-curated list shipped with the binary. Operators turn
it on or off; they do not edit it per deployment.

## Data Model

Source of truth is an embedded TOML file, `crates/contracts/src/runtime/system_allowlist.toml`,
organized into named groups so it stays manageable instead of one flat list:

```toml
[groups.package_registries]
description = "Language and package manager registries (npm, crates, pypi, ...)."
allowed = ["*.npmjs.org", "*.crates.io", "*.pypi.org", ...]

[groups.ai_providers]
description = "LLM and AI provider APIs."
allowed = ["*.openai.com", "*.anthropic.com", "*.googleapis.com", ...]
```

Each group has an optional `description` and a list of `allowed` host patterns.
Patterns use the same format and matching rules as `NetworkAccessList` (see
`knowledge/operations/network-access.md`):

- `example.com`, exact domain
- `*.example.com`, domain and all subdomains (apex included)
- `https://example.com/api/`, URL prefix

Groups cover developer infrastructure (registries, source hosting, toolchains,
OS mirrors, containers), AI providers and vector stores, cloud control planes,
observability, identity providers, productivity suites and trackers,
engineering and construction platforms, commerce and payments (including
Ukrainian marketplaces, delivery and banks), search, reference and news,
social networks, and government registries (`*.gov`, `*.gov.ua`,
`*.europa.eu`, `*.int`, and other national government domains). The TOML
header states the inclusion rule.

Inclusion rule. In `curated-writes` the list decides where an agent may send
data, so an entry is a judgement about the receiver. A reputable vendor whose
subdomains it runs itself, or that hosts its customers' authenticated
instances, gets in; an attacker can still sign up with that vendor and receive
data with their own credentials, which the threat model accepts. Anything that
runs or serves a customer's own code or pages (static hosting, functions, app
platforms, workflow webhooks), services that fetch or act on arbitrary URLs for
the caller (hosted browsers, sandboxes, crawlers with page actions), dedicated
anonymous form, paste and shortener services, and storage buckets stay out,
even under a listed vendor: such vendors are listed by exact API host rather
than by wildcard (Google, Microsoft, Zoho, HubSpot, AWS). Tests in
`system_allowlist.rs` pin examples on both sides of the rule. The `approved_exceptions` group holds
receivers approved despite the rule (`*.edu`, Substack, Supabase, Firebase,
Zapier, Make, and AWS Bedrock per region); a new exception of that kind needs
the same explicit owner approval.

Matching. `SystemAllowlist` compiles the patterns of every group into hash sets
of exact hosts and wildcard suffixes, and matches a host by looking up the host
and each parent domain, so a check costs one lookup per host label however long
the list grows (URL-prefix patterns stay a short scan). Semantics are the
`NetworkAccessList` ones, plus one trailing dot is dropped from the request
host so `host.` cannot slip past the deny list, which is compiled the same way.
An allowlist with no patterns (empty/misconfigured TOML) **fails closed**: it
matches nothing. See `crates/contracts/src/runtime/system_allowlist.rs`.

## Modes

The allowlist is one part of the deployment's system egress policy
(`SystemEgressPolicy` in `crates/contracts/src/runtime/system_allowlist.rs`),
selected by one environment variable:

```
EVERRUNS_EGRESS_POLICY=open | curated-writes | curated-all
```

| Mode | Reads (GET/HEAD, no body) | Writes (any other request, plus all MCP and integration traffic) |
|---|---|---|
| `open` (default) | any public host | any public host |
| `curated-writes` | any public host not on the deny list | deny list, then allowlist |
| `curated-all` | deny list, then allowlist | deny list, then allowlist |

When `EVERRUNS_EGRESS_POLICY` is unset, the legacy
`EVERRUNS_SYSTEM_ALLOWLIST_ENABLED=true` (or `1`) selects `curated-all`. An
unrecognized `EVERRUNS_EGRESS_POLICY` value fails closed to `curated-all`.

Why reads are open in `curated-writes`: the set of pages an agent usefully
reads is unbounded, so an allowlist for reads is always wrong and became the
main source of friction on hosted. The allowlist's real job on an open-signup
deployment is stopping tenants from pushing data to, or relaying through,
arbitrary hosts, which only requests that carry data can do. A read can still
carry data in its URL, so open reads are bounded:

- **Deny list.** `crates/contracts/src/runtime/system_denylist.toml` names hosts
  whose purpose is to receive data (request bins, out-of-band testing domains,
  public tunnels). It applies in both curated modes, before the allowlist, and
  nothing overrides it.
- **Domain reputation.** With `EVERRUNS_EGRESS_REPUTATION=cloudflare-security`,
  the boundary asks Cloudflare's malware-blocking resolver
  (`security.cloudflare-dns.com`, the 1.1.1.2 service, over DNS-over-HTTPS)
  about a host before its first open read, and refuses hosts it sinkholes.
  Only the hostname leaves the deployment; verdicts are cached for an hour; a
  lookup failure fails open, because reputation narrows open reads rather than
  being what makes them safe. Off by default. Decision: a free filtering
  resolver over a paid URL-reputation API (Google Web Risk, Cloudflare
  categories), which can be added behind the same check if abuse warrants it;
  an LLM classifier was rejected because the URL it would judge is attacker
  controlled and every read would pay a model call.
  The lookup runs concurrently with DNS-pinning resolution, so a first read of
  an unknown host pays one round trip rather than two; allowlisted hosts skip
  it entirely, which is one reason to list frequently read sites.
- **Deny feeds.** With `EVERRUNS_EGRESS_DENY_FEEDS`, the boundary also
  refuses domains on public threat-intelligence lists (preset
  `hagezi-tif-mini`, or operator URLs), with their subdomains, for every
  request the allowlist does not admit, open grant included. Unlike the
  curated deny list, a curated allowlist entry wins over a feed: a feed is a
  third party's judgement and lists shared platforms. Fetched once per process
  at start and every 6 hours; a failed fetch keeps the last list, and the
  process allows traffic until the first fetch lands. Decision: a refreshed
  list over a per-request lookup, because the long tail of phishing and C2
  hosts churns daily and a set lookup costs nothing per request; it
  complements the reputation resolver rather than replacing it. Source:
  `crates/core/src/host/egress_deny_feeds.rs`.
- **URL length.** An open read's URL is capped at 2048 characters.
- **Hostnames only.** An open read to an IP literal is refused, since it would
  bypass any domain-based reputation.
- **Per-org rate limit.** `DirectEgressService` admits at most
  `EVERRUNS_EGRESS_OPEN_READS_PER_MINUTE` (default 120) open reads per org per
  minute per process; `0` disables open reads. Allowlisted requests are not
  metered. The browser path does not go through this meter.
- **Audit log.** Every request is logged with its policy outcome
  (`knowledge/operations/egress.md`).

`DirectEgressService::for_runtime_traffic_from_env()` resolves the policy once
per process. Host-owned system transports do not construct or call
`EgressService`, so they do not read this setting.

The env var is read by every process that builds an egress service, so it
applies uniformly across the **control plane** and **workers**:

- `crates/server/src/platform.rs`, control-plane / in-process platform.
- `crates/server/src/worker_runtime/platform.rs`, distributed worker platform.
- `crates/server/src/domains/mcp_servers/service/mod.rs`, MCP server egress.

Each runtime/agent egress surface must construct egress via
`DirectEgressService::for_runtime_traffic_from_env()` (not `::default()`) so the
setting is honored everywhere. The list contents are *not* env-configurable,
they are the curated embedded TOML; only the mode is environmental.

## Enforcement

The `EgressService` is the tenant/agent runtime outbound boundary (see
`knowledge/operations/egress.md`). When a curated mode is active, `DirectEgressService`
denies tenant/agent-directed requests the policy refuses, with
`EgressError::NetworkAccessDenied`.

This check applies to `capability`, `integration`, `mcp`, and generic `other`
requests, independent of the per-request `network_access`. Both the system
allowlist (if active) and the per-request `NetworkAccessList` (if present) must
permit a URL for those requests to proceed.

Host-owned system transports are intentionally outside the tenant/agent policy:
system email, utility LLM, LLM provider/model-discovery transports, Daytona
provider APIs, and similar fixed deployment-owned clients are configured by the
deployment, keep their credentials in platform services, and do not route
through `EgressService`. They must not require adding provider endpoints such as
`api.resend.com` to the tenant/agent allowlist.

### Maximum priority (hard ceiling)

The system policy is a separate, AND-ed gate, it is **never merged into**
the harness/agent/session `NetworkAccessList`. Those layers can only narrow
within it (intersection on `allowed`, union on `blocked`); they can **never
widen past it or override it**. When a curated mode is active, a session that
explicitly allows a host still cannot write to it through tenant/agent egress
unless the system allowlist also lists it, and cannot reach a denied host at
all. The system policy always wins for the request kinds it governs.

### fetchkit / web_fetch

When `ToolContext.egress_service` is present (always true in the runtime),
`web_fetch` injects the egress boundary as fetchkit's HTTP transport
(`crates/integrations/src/web_fetch/egress_transport.rs`), so the allowlist is
enforced at the boundary for every hop like any other egress traffic.

On both paths the tool pre-checks the initial URL and returns the distinct
"Endpoint blocked by system policy: …" error, naming which rule refused it,
before any request is made
(`crates/integrations/src/web_fetch/mod.rs`). A denial raised at the egress
boundary itself (e.g. a redirect hop) surfaces as "Outbound request blocked by
network policy: …". On the direct path (contexts without an egress service,
e.g. embedded hosts) the pre-flight check is the only enforcement.

### Operator responsibility

Because enforcement covers tenant/agent runtime traffic, an operator enabling
a curated mode must ensure endpoints reachable through capabilities,
integrations, MCP, plugin fetches, and similar runtime HTTP paths are covered by
a group. Self-hosted or uncommon runtime endpoints not present in the curated
groups will be blocked while the allowlist is enabled. Host-owned system
transports such as email, utility LLM, LLM providers, and Daytona are configured
separately by deployment environment and are not governed by this list.

## Org extensions

A curated mode blocks an organization's writes to its own APIs and MCP servers
unless the curated groups happen to list them. An org extension lets that org
add hosts to the allowlist for its own traffic only.

- **Who grants.** A platform user (`Rule::IsPlatformUser`) turns the right on or
  off per org. It is off by default. The grant is a trust decision about the
  tenant: a granted org can name hosts it controls. Granting needs a view across
  orgs, so the API is driven from the host's admin console (the hosted super
  admin app); the org's own settings page only edits the list and shows
  whether it is granted.
- **Who edits.** The org's admins (`OrgSettingsManage`, the same role that can
  change org settings), and only while granted. Writing without a grant is a 403.
  Revoking keeps the stored list but stops enforcing it; a re-grant restores it.
- **Validation on write.** At most 50 patterns, in `NetworkAccessList` syntax.
  Each must name a public hostname: no IP literals, no `localhost` or non-public
  TLD, nothing the static SSRF checks of `validate_safe_url` refuse, no bare `*`,
  and no wildcard directly over a public suffix (`*.com`, `*.co.uk`; a heuristic
  over common two-letter registries, not the full public suffix list). URL
  prefixes carry no credentials, query, or fragment.
- **Enforcement.** `SystemEgressPolicy::check` takes the extension as
  `extra_allowed`. `DirectEgressService` asks for it only when the policy alone
  would deny a request as not allowlisted and the request's scope names an org,
  so allowlisted traffic, open reads and deny-list hits never trigger a lookup.
  The deny list, the per-request `NetworkAccessList` and DNS-pinned SSRF checks
  still apply. Reads of an org's own hosts in `curated-writes` stay open reads
  and are metered like any other.
- **Resolution and cache.** The resolver is the `OrgEgressAllowlist` contract.
  The server installs a database resolver and the gRPC worker one over the
  internal command `worker_get_org_egress_allowlist`, each process-wide
  (`install_runtime_org_egress_allowlist`), so every runtime egress service
  built with `for_runtime_traffic_from_env()` sees it. Answers are cached per org
  for 60 seconds (`ORG_EGRESS_ALLOWLIST_CACHE_TTL`): an edit or revoke takes
  effect within that window. A failed lookup counts as no extension (fail
  closed) and is not cached.
- **Audit.** A request admitted only by the extension is logged with
  `policy=allowlisted_org`. Grants and edits emit `management.settings.updated`
  audit events.

Storage is two columns on `organization_settings` (migration
`198_org_egress_allowlist_extension.sql`); the API is
`/v1/platform/orgs/{org}/egress-allowlist` and its `/grant` subpath, defined in
`crates/server/src/domains/organizations/egress_allowlist/`. Threat model:
TM-AGENT-036.

## Open egress grant

A curated mode is the right default for tenants nobody vouches for, and the
wrong one for tenants the host does vouch for: their agents need to post to
any API, not only listed ones. An open grant gives one org the `open` mode for
its own traffic.

- **Who grants.** Only a platform user, through the same `/grant` endpoint
  (`{"open": true}`); org admins cannot open their own org. The host decides
  what earns it. Hosted Everruns grants it automatically to orgs that paid with
  a card and takes it back when its abuse rules trip; a self-hosted operator
  grants it by hand.
- **What it lifts.** Everything the curated policy adds except the deny list:
  writes to unlisted hosts, the open-read meter, the URL length cap and the
  hostname-only rule. The deny list, DNS-pinned SSRF checks, the reputation
  check (it runs for every request admitted this way) and the per-request
  `NetworkAccessList` still apply.
- **Enforcement.** Part of the same `OrgEgressGrant` the resolver returns with
  the extension, cached the same 60 seconds. The org is looked up for any
  request the policy alone would not allow outright (an open read or a
  refusal other than the deny list). Requests admitted by it are audit-logged
  as `policy=open_org`.
- **Bounding volume.** The grant does not bound volume by itself. A host that
  hands it out runs the tenant egress proxy below, which limits and meters per
  org.

Storage: `organization_settings.egress_open` (migration `216_org_egress_open.sql`).
Threat model: TM-AGENT-037.

## Tenant egress proxy

`EVERRUNS_EGRESS_PROXY_URL` and `EVERRUNS_EGRESS_PROXY_SECRET` (32+ bytes) send
tenant traffic (capability, integration, MCP and `other` kinds) through an HTTP
forward proxy; host-owned transports (LLM providers, system email, the utility
LLM) never use it. Two reasons:

- **Separate addresses.** The proxy egresses from addresses the platform's own
  calls never use, so a tenant that gets them blocklisted cannot break model
  calls, email or billing, and the host can rotate them.
- **Per-org limits and metering.** Each proxied request carries
  `Proxy-Authorization: Bearer v1.<org>.<session>.<exp>.<hmac>`: org and session
  public ids (`-` when missing), a unix expiry five minutes out, and a hex
  HMAC-SHA256 over everything before the last dot with the shared secret. The
  scope comes from `ScopedEgressService`, never from the tool. Control-plane
  requests made outside a turn for an org (MCP icons and event delivery, MCP
  OAuth discovery, client registration, code exchange and token refresh) carry
  the org with no session, so they count against the same limits.

With a proxy, the proxy opens the connection, so it must re-resolve the target
and refuse non-public addresses itself; the in-process checks still run first.
A proxy URL with a missing or short secret fails closed: tenant requests error
instead of leaving directly. `crates/core/src/host/egress_proxy.rs` owns the
token on both sides (mint and verify), so the format cannot drift between them.

The proxy is `everruns-egress-proxy` (`crates/server/src/egress_proxy/`), in
the server image. It is OSS because nothing in forwarding, token checks, the
SSRF floor, per-org caps or usage counting depends on who pays: a self-hosted
operator needs the same separate address and caps. What a host builds on top
plugs in through two traits: `LimitsSource` (per-org caps, suspension) and
`UsageSink` (where counts go), both also spoken over HTTP to an optional
control endpoint. Without one, caps come from env and are off unless set,
because on a self-hosted deployment the operator owns the traffic; usage goes
to the log. Hosted Everruns keeps only its commercial layer in the SaaS
repository: trust tiers tied to payment, the operator kill switch, and booking
usage into the org ledger.

The proxy also reports **abuse signals** per org and minute with the usage
batch (`crates/server/src/egress_proxy/signals.rs`): blocked-port (SMTP)
attempts, private-address refusals, cap refusals, and distinct hosts reached.
It counts and never acts on them: deciding that a pattern is abuse needs
history and account state the proxy does not hold, and the response (warn,
throttle, suspend) is the host's policy. Distinct hosts are counted per
org-minute, not per session, so many sessions using the same few APIs do not
add up to a fan-out.

### Sandboxes through the proxy

E2B can tunnel a sandbox's own outbound TCP to a SOCKS5 proxy we name
("bring your own proxy"), set per sandbox through its API, invisible to and
unbypassable from inside the sandbox, and fail-closed when the proxy is down.
`EVERRUNS_EGRESS_PROXY_SOCKS_ADDRESS` turns that on: every E2B sandbox that may
reach the network gets `network.egressProxy` pointing at the proxy's SOCKS5
listener (`EGRESS_PROXY_SOCKS_ADDR`). Decisions:

- **Same checks.** After authentication the SOCKS5 listener runs the HTTP
  listener's code path (`Proxy::open`, `Proxy::relay`): port policy, org
  limits and suspension, caps, the non-public refusal, byte counting per org
  and session. Sandbox traffic and tool traffic share one set of limits.
- **E2B filters first.** The template rule and the session access list stay in
  `allowOut`/`denyOut`, so the proxy needs no session list of its own.
- **A credential per sandbox, not per request.** E2B holds the credential for
  the sandbox's life, so it is `s1.<org>.<session>.<exp>.<hmac>`, valid for the
  sandbox timeout plus an hour (at most two days) and replaced on every resume.
  The version is inside the signed claims, so a request token never opens a
  tunnel and a sandbox credential never rides the HTTP listener. It always
  names an org, goes to E2B's API only and never into the sandbox; E2B never
  returns the password.
- **TLS by default.** E2B can speak TLS to the proxy, so the SOCKS address
  needs a TLS terminator in front of it; `EVERRUNS_EGRESS_PROXY_SOCKS_TLS=false`
  is for a proxy reached over a private network only.
- **Fail closed.** A configured address with an unusable secret stops E2B
  sandboxes from starting; an expired credential cuts egress rather than
  falling back to direct. A blocked sandbox gets no proxy.

Limits: UDP, including DNS, is not tunneled and leaves from E2B. Tool-created
sandboxes (`e2b_create_sandbox`) get a two-day credential because `e2b_exec`
keeps extending them; one busy for longer loses egress until resumed. Daytona,
Modal has no equivalent hook; routing it means locking its
egress to the proxy's address and setting proxy variables inside, not built
yet. Threat model: TM-E2B-005, TM-E2B-008.

## Relationship to other controls

| Control | Scope | Configured by |
|---------|-------|---------------|
| System allowlist | Tenant/agent runtime egress | Maintainers (curated), operator toggles via env |
| Org extension | One org's runtime egress, widening the allowlist only | Platform user grants, org admins edit |
| Open egress grant | One org's runtime egress, `open` mode except the deny list | Platform user or the host's own rules |
| Deny feeds | All runtime egress the allowlist does not admit | Operator (`EVERRUNS_EGRESS_DENY_FEEDS`) |
| Tenant egress proxy | All tenant runtime egress: separate addresses, per-org limits | Deployment |
| `NetworkAccessList` | Per harness/agent/session, agent-authored URLs | Users/agents |
| Future Egress Gateway | Network component owning outbound policy | Deployment |

The system allowlist is a precursor to the Egress Gateway's outbound allowlist
described in `knowledge/operations/egress.md`: it gives a single deployment-wide allowlist
today, in-process, ahead of the remote gateway.

## Threat Model

Reinforces **TM-AGENT-018** (outbound URL filtering) with a deployment-wide
backstop that does not depend on per-agent configuration being set correctly,
and is the control for **TM-AGENT-035** (open-signup tenants relaying abuse
through the deployment). SSRF to internal addresses is handled separately and
in every mode (TM-API-008, TM-TOOL-018). The allowlist is a weak exfiltration
control on its own: several allowed hosts accept writes with attacker-supplied
credentials, so per-agent `NetworkAccessList` remains the precise control.
