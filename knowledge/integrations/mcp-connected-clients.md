---
type: Proposal
title: "Connected AI Clients"
description: "See, revoke, attribute and limit the external MCP clients (Claude, ChatGPT, Cursor, Grok) a user approved to act as them on /mcp."
tags:
  - everruns
  - integrations
  - mcp
  - security
---
# Connected AI Clients

> Status: **Accepted** (2026-10-09). Phases 1-3 built: grants and revoke (phase 1),
> inbound client provenance (phase 2), and permissions on consent and in Manage with
> `mcp:read` (phase 3, 2026-12-18). Organization control and the instance client
> policy were added with phase 3 (sections 6 and 7).

## The problem

A user connects Claude, ChatGPT, Cursor or Grok to `{root}/mcp`. The client
registers itself (RFC 7591), the user approves it once on `/oauth/authorize`,
and from then on the client acts as that user in every organization they
belong to. After that:

- **The user can't see it.** No screen lists the clients they approved.
  Settings > My agent experience covers the other direction only (MCP servers
  that Everruns agents call as the user, the My MCP servers list).
- **The user can't take it back.** Refresh tokens live 30 days
  (`MCP_REFRESH_TOKEN_LIFETIME_SECS` in `crates/server/src/auth/mcp_oauth/mod.rs`).
  The only cut-off is deleting the user.
- **Nobody can tell which client did something.** The `mcp_access` JWT carries
  user, roles and audience, but no client id (`generate_mcp_access_token` in
  `crates/server/src/auth/jwt.rs`). Change history records the MCP surface
  (`ChangeSurface::Mcp`) but not which client.
- **There is one level of access: everything.** The only scope is `mcp`, and
  the consent page says so: call any tool in any organization, as the user.

Products that let AI clients act for a person (Shipmail's Connections page, for
example) show each client with its owner, its permissions and when it was last
used, and let the person change or revoke it.

## What exists to build on

| Piece | Where | Use |
|---|---|---|
| `oauth_clients` (client name, redirect URIs) | `crates/server/migrations/legacy/009_v0.8.8.sql` | client identity |
| `oauth_refresh_tokens` (user, org, client, expiry) | same | today's only trace of an approval |
| Consent page | `oauth_authorize` in `crates/server/src/auth/mcp_oauth/mod.rs` | where permissions get chosen |
| Command `read_only()` | `crates/server/src/domains/common/mod.rs` | what read-only access may run |
| `ChangeIntent` | `crates/server/src/domains/change_history/` | where "via Cursor" gets recorded |
| `McpResolvedOrg`, per-call `organization_id` | `crates/server/src/api/mcp_endpoint/` | where an org limit is enforced |

## Proposal

### 1. A grant per approval

A new `oauth_grants` row is written when the user approves a client: client id,
user, access level, allowed orgs (none means all), `created_at`,
`last_used_at`, `revoked_at`. Re-approving the same client updates the same
grant instead of stacking a second one. Re-approving after a revoke replaces
the revoked row with a fresh grant id, so tokens that named the revoked grant
stay rejected. Refresh tokens point at their grant, and revoking a grant
deletes them.

Existing refresh tokens are backfilled into grants with full access and all
orgs, so nothing already connected stops working.

### 2. Tokens name their grant

`mcp_access` tokens gain `client_id` and `grant_id` claims. `/mcp` checks the
grant on each request through a short-lived cache, so a revoke takes effect
within about 30 seconds on every replica, not when the token expires. If the
lookup fails, the request is rejected. The same check updates `last_used_at`,
at most every few minutes per grant, so the list stays cheap to keep current.

### 3. Attribution

The authenticated server resolves the registered client only after checking
its audience-bound token and live grant. Registration names remain self-declared;
neither a name, a redirect domain, nor MCP `clientInfo` verifies a publisher.
Consent identifies the selected callback host and explains that a localhost
callback reaches software on the device without authenticating that software.

A session keeps its creator separately from each input message's client. The
input event identifies the start, steering, or resume of a turn; a later client
or the web UI never inherits the creator's identity. Background execution does
not retain ambient inbound request attribution. Legacy tokens, PATs and sessions
without recorded provenance stay unattributed rather than guessing from names.
Forks retain copied message history but record their own creator.

The immutable creator column is set inside the session creation service. Input
provenance lives in server-owned event metadata (`mcp_client`), never in caller-owned
message metadata. Lookalike legacy message keys remain untrusted. Command contexts
carry attribution through scripted MCP execution, and entity history and audit
record it alongside the human actor. Public conversation projections expose only
the reviewed client and grant identifiers and the self-declared name. No bearer
token, refresh token, secret, or callback query is copied into provenance.

Implementation: [request context](../../crates/server/src/auth/mcp_attribution.rs),
[message intake](../../crates/server/src/domains/messages/service/mod.rs), and
[session creation](../../crates/server/src/domains/sessions/service/create.rs).

### 4. Permissions

Consent and **Manage** offer two choices for the workspace resource (`/mcp`):

| Choice | Options | Enforced at |
|---|---|---|
| Access | **Read only**: `query`, `discover`, `me`, read-only commands, `resources/*`. **Read and run**: everything, including `execute` mutations, `agent_run` and `session_send_message` | A read-only grant gives the request the same read scope a read-only personal access token has, so tool listing, dispatch, tasks and resources apply one gate ([builtin.rs](../../crates/server/src/auth/builtin.rs) `limit_to_grant`) |
| Organizations | All my organizations, or selected ones | The request's organization list is narrowed to the grant's, and an explicit organization outside it reads as unknown (`AuthUser::may_use_org`) |

A client may request `mcp:read` instead of `mcp`. Consent then offers only Read
only; the person can lower a `mcp` request but never raise a `mcp:read` one.
Token responses report the grant's effective scope. Re-approving replaces the
grant's choices with the new consent; Manage only changes what the person picks,
and the guard cache is dropped so the change lands within a minute.

Personal access tokens keep their own page and their own scopes.

### 5. UI

**My AI clients** is **Settings > My AI clients**. Each row shows:

- the client name and icon (from the registered `logo_uri` when given, else
  its initial)
- the host it redirects to, which tells "Cursor" apart from a lookalike
- when it was approved and when it was last used
- access level and organizations, shown as badges, and the organizations
  whose admins refuse the client
- **Manage**, to change access or organizations
- **Revoke**, which confirms and then cuts the client off immediately

Registration starts accepting the optional RFC 7591 `logo_uri` and
`client_uri` (HTTPS only, never fetched by the server, rendered as an image
with a fallback) so rows aren't all letters.

### 6. Organization control

Admins open **Settings > AI clients** (organization section, admin only) to see
every client members use in the organization, who uses it, with which access and
when, and to decide which clients may act there:

| Mode | Admits |
|---|---|
| Any client (default) | every client a member approves |
| Verified clients only | clients identified by a Client ID Metadata Document |
| Approved clients only | clients an admin allowed |

Per client an admin can **Allow** or **Block** it for everyone, and in Manage
**Remove** one member's use of it. Precedence: a member removal, then block,
then allow, then the mode. A refusal only applies inside that organization: the
client keeps working in the member's other organizations, and the member sees a
"Blocked in ..." badge and a disabled checkbox on consent. Rules are soft-deleted
when changed (never purged) and every change is audited
(`auth.mcp_oauth.org_policy.*`). Storage:
[org_policy.rs](../../crates/server/src/storage/repositories/oauth_grants/org_policy.rs).

### 7. Instance client policy

Operators can refuse self-registered clients for the whole instance:
`MCP_OAUTH_CLIENT_POLICY=verified` admits only metadata-document clients, and
`MCP_OAUTH_TRUSTED_CLIENT_HOSTS` (comma-separated) narrows that to listed hosts
and their subdomains. An unknown policy value fails closed to `verified`. The
authorize page shows a refusal instead of consent, and `/mcp` rejects tokens of
a refused client even if they were issued before the policy changed
([mcp_client_policy.rs](../../crates/server/src/auth/mcp_client_policy.rs)).

### 8. Enterprise sign-in (ID-JAG)

Companies want their identity provider, not each member, to decide which AI
clients connect. Everruns accepts Identity Assertion JWT Authorization Grants
([draft-ietf-oauth-identity-assertion-authz-grant](https://datatracker.ietf.org/doc/draft-ietf-oauth-identity-assertion-authz-grant/),
used by the MCP enterprise-managed authorization extension): the client signs
the person in at the provider, gets an ID-JAG for Everruns from it (token
exchange at the provider), and sends it to `/oauth/token` as an RFC 7523
`jwt-bearer` grant. Server metadata advertises the
`urn:ietf:params:oauth:grant-profile:id-jag` profile.

- An organization admin trusts a provider in **Settings > AI clients >
  Enterprise sign-in**: issuer, optional `tenant`, optional keys URL (else the
  issuer's OpenID configuration), and the most access it may give. One active
  provider per issuer and tenant on the server, so an assertion names exactly
  one organization.
- The assertion must have `typ` `oauth-id-jag+jwt`, be signed by the provider,
  name this server as its only `aud`, name the authenticated client in
  `client_id`, and (if present) the `/mcp` resource. Each `jti` is used once.
- The client must authenticate (client secret, or `private_key_jwt` for a
  metadata-document client): a public client could replay an assertion it did
  not ask for. The instance and organization client policies still apply.
- The person is the member linked to the provider `sub`, else a current member
  with the assertion's `email` (then linked). Nobody joins an organization
  this way.
- The result is a grant beside the member's own consent grant (one per client,
  member and provider), limited to the provider's organization and the lower of
  the requested scope and the provider's ceiling. No refresh token: the client
  asks the provider again. The member sees it as "Managed by ..." and can
  revoke it but not widen it in Manage; it comes back on the next assertion.
- Removing the provider revokes its grants at once (soft removal, audited as
  `auth.mcp_oauth.identity_provider.*`).

Code: [id_jag.rs](../../crates/server/src/auth/mcp_oauth/id_jag.rs),
[identity_providers.rs](../../crates/server/src/storage/repositories/oauth_grants/identity_providers.rs).

## Phases

1. Grants, the client and grant claims in the token, revoke with the
   cached check, `last_used_at`, and the list and Revoke in the UI.
2. Attribution in change history and the audit log.
3. Permissions on the consent page and in Manage, plus `mcp:read`, organization
   control and the instance client policy.
4. Enterprise sign-in (ID-JAG).

Each phase is one PR and ships on its own.

## Threats

| Threat | Mitigation |
|---|---|
| A revoked client keeps working until its token expires | Per-request grant check, cache of about 30 seconds, rejected if the lookup fails |
| A lookalike client name ("Cursor") | The list and consent page show the redirect host next to the self-declared name |
| `logo_uri` used for tracking or SSRF | HTTPS only, the server never fetches it, and the UI loads it with `referrerpolicy=no-referrer` |
| A read-only grant escalates through a command that writes | Read-only means `read_only()` commands only, so a command that does not declare it is denied |
| A narrowed grant widens on refresh | Refresh reads the grant, not the original request; only a new consent or Manage changes it |
| A member's client acts in an organization that refused it | The org list is narrowed per request from the grant and the org's rules (cached about 30 s, rejected if the lookup fails) |
| A lookalike self-registered client | Organizations can require verified clients; operators can require them instance-wide |
| A stolen ID-JAG is replayed | Client authentication is required, `client_id` must match it, and each `jti` is used once |
| A provider asserts someone outside its organization | Matching is limited to current members of the provider's organization, and the grant to that organization |

## Decisions

- The consent page defaults to **Read and run**, today's behaviour. Read-only
  clients can't do most of what people connect them for; the user can lower it
  on the consent page or later in Manage.
- A new grant covers **all organizations** by default, with "selected
  organizations" as an option.

## Client ID Metadata Documents

Clients identified by a Client ID Metadata Document (CIMD) list like any
other: a grant keys on their URL `client_id`. The list adds the document host
as "Verified by", the cached logo and the home page link; see
[mcp.md](mcp.md#client-id-metadata-documents-cimd).
