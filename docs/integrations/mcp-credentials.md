---
title: Secure MCP Credentials
description: Configure write-only credentials with scoped ownership and explicit access for MCP tools that require a secret parameter.
---

Use an Agent credential binding when an MCP tool requires a secret in its input,
such as Visti's `visti_send.channel_key`. Do not paste the value into chat,
Agent instructions, memory, or session storage.

1. Attach the MCP server capability to the Agent.
2. Open the Agent and select **Credentials**.
3. Add or open the exact server, tool, and parameter binding.
4. Enter the value in the masked form and save it.

The value is encrypted and is never shown again. Everruns removes the bound
parameter from the model-visible tool schema and injects the value only when it
sends the MCP request. The same Agent binding works for a shared session and
for triggers that create a new session per invocation.

Use **Replace** to replace a value. Use the revoke action to delete the binding;
future calls then return a setup-required result with a link back to the
agent's Credentials settings.

Session Storage has a separate encrypted secret lifecycle for session-local
workflows. Those secrets do not follow per-invocation sessions and are not
injected into MCP tool calls, so they are not a substitute for an MCP credential
binding.

## OAuth connections

For an MCP attachment that acts as a user, connect the provider from **Settings → Connections**. The grant belongs to your current organization's virtual user and is used only for turns you initiate. Scheduled execution does not borrow the last speaker's grant.

For an attachment that acts as a service, select the responding agent's service virtual user and connect the provider on that account's **Connections** tab. Agent behavior and service credentials remain separate.

External integrations can exchange verified channel authentication at `POST /v1/channels/{channel_id}/runtime-auth` for a short-lived runtime bearer token. The token allows virtual-user self-service and authenticated ingress for that channel. It cannot administer organizations, agents, or other users. Use `GET /v1/actors/me` to discover the account, and the canonical `/v1/platform/actors/{id}/connections` routes for its grants. To start browser OAuth with bearer authentication, POST to the provider's `authorize` subresource and navigate to the returned `authorization_url` while retaining its setup cookie. Setup captures the account and revalidates authority at callback.

Credential bindings also support session, virtual-user, and organization owners.
Select personal credentials explicitly through an MCP attachment acting as the
verified user; service attachments use their service identity. Session ownership
and organization membership do not grant personal access. Organization bindings
require explicit access grants. Two matching authorized bindings fail as
ambiguous rather than selecting one silently.

Secure entry uses the revision of the target
you reviewed, so a stale form cannot provision a changed target. See
[write-only HTTP credentials](/capabilities/web-fetch/#write-only-credentials) for
HTTP form/header bindings and response capture.

## Workload identity for remote MCP

Self-hosted operators can enable experimental [Workload Authorization Grants](https://datatracker.ietf.org/doc/html/draft-carleton-workload-authz-grant-02)
for agents that run under their own service identity. Each operation exchanges
a new signed grant for a short-lived bearer token. The control plane calls the
MCP server and returns the tool result to the data plane. No browser login or
refresh token is required.

### Check the partner first

The partner must trust your HTTPS issuer and its public keys. It must advertise
the [MCP workload federation profile](https://github.com/modelcontextprotocol/ext-auth/blob/main/specification/experimental/workload-identity-federation.mdx)
and JWT bearer grant type. The protected resource must match the exact MCP
endpoint. Use HTTPS URLs without embedded credentials, queries or fragments.

Ask the partner to authorize only the registered issuer and agent subject
for the intended account, resource and read scopes. The subject is the
agent's service virtual user ID. Require replay rejection and a bearer
lifetime of at most 300 seconds. The server rejects a different set of
returned scopes. Keep personal connections on user OAuth when access should
follow the person making the request.

### Manage access in Organization settings

Use a deployment with signed data-plane session tokens, interactive JWT
login and a stable `SECRETS_ENCRYPTION_KEY`. Choose managed or file-based
configuration for the deployment. For managed access, leave
`EVERRUNS_WORKLOAD_ISSUERS` unset. Configure every control-plane replica
with the same public API base. This makes the option available to every
organization. Each organization decides whether to use it. No organization
list or advance registration with the operator is needed.

```bash
export EVERRUNS_WORKLOAD_PUBLIC_BASE=https://app.example.org/api/v1
```

1. Set the public API address for your deployment and restart the control plane once.
2. Sign in as an organization admin. Under **Settings → Organization → MCP workload identity**, choose **Create signing key** and confirm. Register the displayed issuer and JWKS URL with the partner. Keep the issuer URL stable.
3. Select **Approve agent access**. Choose an agent with a service identity and enter the revision you reviewed in its history. Check who can start sessions. Every eligible caller can exercise the approved rights.
4. Enter the exact resource, authorization server and token endpoint. Separate scopes and tool names with spaces. Choose API or scheduled sessions. For a trigger-owned schedule enter its trigger UUID.
5. Approve and test a read-only tool in a new session. Search **Workload activity** for the agent ID or session UUID. A signed grant records issuance, and a separate event records the MCP outcome.

The same controls appear under **Settings → MCP catalog** for administrators
with catalog access. After creating a key, you can also review, grant or revoke
access for one agent in its service account settings.

To change a binding, revoke the old approval and review its replacement.
Revocation takes effect on the next operation. Already issued bearer tokens
can remain valid until expiry. An organization that never creates a key
gets no workload approvals, workload activity records or public keys. Removing
the deployment setting suspends managed access for every organization and
retains existing approvals. Revoke approvals before disabling the setting if
they should remain inactive when the feature returns.

The server stores the private P-256 key encrypted. The first signing-key
request after 90 days rotates it automatically. Admins may rotate after
five minutes. Old public keys remain discoverable for ten minutes. Configure
the partner to refresh JWKS when it sees an unknown key ID. Rotation alone
does not invalidate cached keys or previously issued tokens.

Activity includes user or session IDs, event names, agent revisions and tool
names when available. It excludes credentials, arguments and tool results.
Records remain in the organization database until explicitly removed or the
organization is deleted. Plan retention before enabling a high-volume workload.

#### Management API

The organization admin's login session authorizes these routes under
`/v1/platform/orgs/{org}/workload`. Personal access tokens and MCP tokens
are excluded.

| Request | Result |
| --- | --- |
| `GET` | Feature availability, public keys, approvals and the last 50 activity records. Filter activity with `?search=` and an agent, session, user, tool or event. |
| `POST /rotate` | Create or rotate the signing key. |
| `POST` | Create an approval. Send a single object from the binding example below. Existing approvals cannot be overwritten. |
| `DELETE /{agent}` | Revoke the agent's approval. |

### Configure the control plane with files

Use an installation with signed data-plane session tokens and a distinct
P-256 key and issuer for each organization and environment. Mount a private
PKCS#8 DER signing key and the following manifest on each control-plane
replica. Keep them outside the agent workspace.

```json
[
  {
    "org": "org_00000000000000000000000000000001",
    "issuer": "https://identity.example/issuers/acme",
    "kid": "acme-1",
    "private_key": "/run/secrets/acme.der",
    "bindings": "/etc/everruns/acme-bindings.json"
  }
]
```

Set `EVERRUNS_WORKLOAD_ISSUERS` to the manifest path and restart the control
plane. Start with an empty JSON array in the bindings file. Register the
public JWKS at `/v1/workload-issuers/{org}/jwks` under your public API root
with the partner. Verify the key ID before enabling a binding. Issuer and
key changes require a restart. Coordinate key changes and JWKS cache
refresh with the partner.

### Approve one agent

Use the agent's public `id` and `identity_id` and the revision you reviewed
in agent history. This example approves one tool for direct API sessions.

```json
[
  {
    "agent": "agent_01933b5a000070008000000000000001",
    "actor": "identity_01933b5a000070008000000000000002",
    "revision": 7,
    "source": "api",
    "resource": "https://tickets.example/mcp",
    "authorization_server": "https://auth.example",
    "token_endpoint": "https://auth.example/token",
    "scopes": ["tickets:read"],
    "tools": ["read_ticket"]
  }
]
```

Use one rule per agent. For scheduled sessions set `source` to `schedule`
and include the matching `trigger_id` UUID when a trigger owns the session.
An omitted trigger matches only a session with no trigger. Set
`target_account` if the partner requires a signed `aud_tenant`.

Review who can invoke this agent. **Every eligible caller can exercise
the agent's approved rights.** Restrict API access and trigger management
accordingly. Use the agent's own harness without session overrides. Child
sessions and other ingress sources are excluded. Start a fresh session on
the approved revision after publishing the agent. The tool appears with
the `mcp_workload_` prefix. Use a read-only operation to test the setup.

Replace the bindings file atomically on all replicas to revoke access.
Each operation reads the current approval. A cached tool listing can
remain visible after revocation, but its call must pass authorization
again. In-flight calls and previously issued tokens may remain valid until
the partner revokes them or they expire. Check control-plane logs for
`workload MCP discovery` and `workload MCP call` outcomes.
