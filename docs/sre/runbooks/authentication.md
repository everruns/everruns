---
title: Authentication Configuration Runbook
description: Configure authentication modes, personal access tokens, OAuth providers, JWT secrets, token lifetimes, and sign-up controls.
sidebar:
  label: Authentication
---

## Overview

This runbook covers configuring and managing authentication for Everruns.

## Emergency revocation of a data-plane org signing key

Use this procedure when a control-plane key that signs data-plane org tokens
is compromised. Upgrade every control-plane replica, edge, and gateway to
a version that supports revocation before using the command. Use an operator
connection to the control plane database.

```bash
everruns-server dataplane revoke-org-signing-key "$COMPROMISED_KID"
```

Confirm that the key ID disappears from the control plane's
`/.well-known/jwks.json` and that newly issued tokens work. The next request
for signing keys or for a new token creates a replacement if necessary.
New verifications can keep accepting the old key until the gateway's
five-minute key cache expires. A gateway that cannot refresh then stops
admitting authenticated requests until its JWKS becomes available. Keep
intermediary caches disabled on the JWKS path. An already admitted stream
can continue until it reconnects.

## Authentication Modes

### 1. No Authentication (Development)

Use for local development when authentication isn't needed:

```bash
export DEPLOYMENT_GRADE=dev
export AUTH_MODE=none
```

All requests will be allowed with full admin access. `none` is refused outside the `dev` deployment grade; omitting `AUTH_MODE` does not enable unauthenticated production.

If you later restart the same database with `AUTH_MODE=admin` or `AUTH_MODE=full`,
startup revokes personal access tokens owned by the seeded anonymous admin user so
a token minted in no-auth development cannot remain privileged after authentication
is enabled.

### 2. Admin Mode (Simple Development)

Use for local development with basic access control:

```bash
export AUTH_MODE=admin
export AUTH_ADMIN_EMAIL=admin@example.com
export AUTH_ADMIN_PASSWORD=your-secure-password
export AUTH_JWT_SECRET=$(openssl rand -hex 32)
```

Only the admin user can authenticate.

### 3. Full Authentication (Production)

Use for production deployments:

```bash
export AUTH_MODE=full
export PUBLIC_APP_URL=https://your-domain.com
export AUTH_JWT_SECRET=$(openssl rand -hex 32)

# Optional: Configure OAuth
export AUTH_GOOGLE_CLIENT_ID=your-google-client-id
export AUTH_GOOGLE_CLIENT_SECRET=your-google-client-secret
export AUTH_GITHUB_CLIENT_ID=your-github-client-id
export AUTH_GITHUB_CLIENT_SECRET=your-github-client-secret
```

## Environment Variables Reference

### Core Settings

| Variable | Required | Description |
|----------|----------|-------------|
| `AUTH_MODE` | Required outside `dev` grade | `none`, `admin`, `full`, or `external`. Unset resolves to `none`, which is allowed only at `dev` grade. |
| `PUBLIC_APP_URL` | For OAuth | Public app origin used to derive auth callback URLs |
| `AUTH_BASE_URL` | No | Override callback base URL when it differs from `PUBLIC_APP_URL` + `API_PREFIX` |
| `AUTH_LOGIN_ORIGIN` | No | Trusted remote origin hosting `/login`; set identically for server and UI runtimes |
| `AUTH_JWT_SECRET` | For admin/full | JWT signing secret (min 32 chars recommended) |

### Admin Mode Settings

| Variable | Required | Description |
|----------|----------|-------------|
| `AUTH_ADMIN_EMAIL` | Yes (admin mode) | Admin user email |
| `AUTH_ADMIN_PASSWORD` | Yes (admin mode) | Admin user password |

### JWT Settings

| Variable | Required | Description |
|----------|----------|-------------|
| `AUTH_JWT_ACCESS_TOKEN_LIFETIME` | No | Access token lifetime in seconds (default: 900) |
| `AUTH_JWT_REFRESH_TOKEN_LIFETIME` | No | Refresh token lifetime in seconds (default: 2592000) |

### Device-bound sessions

Browser sign-ins support
[Device Bound Session Credentials](https://w3c.github.io/webappsec-dbsc/)
(DBSC) with no configuration. In a browser that implements it, currently
Chrome, the sign-in response offers registration, the browser creates a key
in its secure hardware, and the server stores the public key with the
session's refresh token. The browser then drops the 30-day `refresh_token`
cookie and renews the short-lived `access_token` cookie itself, through
`POST /v1/platform/auth/dbsc/refresh`, with a proof signed by that key.

A refresh token copied from such a browser is refused, and a copied access
token works only until it expires (`AUTH_JWT_ACCESS_TOKEN_LIFETIME`). Browsers
without DBSC keep the refresh cookie and `POST /v1/platform/auth/refresh` as before.

Requirements: HTTPS, and a reverse proxy that forwards
`Secure-Session-Registration`, `Secure-Session-Challenge`,
`Secure-Session-Response` and `Sec-Secure-Session-Id` unchanged. The
registration path is relative, so serving the API under a prefix such as
`/api` works. Signing out, or deleting the user's refresh tokens (see
[Force Logout User](#force-logout-user)), ends a device-bound session at its
next renewal.

### Feature Toggles

| Variable | Required | Description |
|----------|----------|-------------|
| `AUTH_DISABLE_PASSWORD` | No | Set to `true` to disable password login |
| `AUTH_DISABLE_SIGNUP` | No | Set to `true` to disable password registration and new accounts through OpenID Connect |

### Google OAuth

| Variable | Required | Description |
|----------|----------|-------------|
| `AUTH_GOOGLE_CLIENT_ID` | For Google OAuth | Google OAuth client ID |
| `AUTH_GOOGLE_CLIENT_SECRET` | For Google OAuth | Google OAuth client secret |
| `AUTH_GOOGLE_REDIRECT_URI` | No | Custom redirect URI |
| `AUTH_GOOGLE_ALLOWED_DOMAINS` | No | Comma-separated allowed email domains |

### GitHub OAuth

| Variable | Required | Description |
|----------|----------|-------------|
| `AUTH_GITHUB_CLIENT_ID` | For GitHub OAuth | GitHub OAuth client ID |
| `AUTH_GITHUB_CLIENT_SECRET` | For GitHub OAuth | GitHub OAuth client secret |
| `AUTH_GITHUB_REDIRECT_URI` | No | Custom redirect URI |

### OpenID Connect

Sign in with any provider that publishes an OpenID Connect discovery document,
such as Keycloak, Okta, Auth0 or your own identity service. Works in full mode, next
to password, Google and GitHub sign-in or instead of them.

| Variable | Required | Description |
|----------|----------|-------------|
| `AUTH_OIDC_ISSUER` | For OpenID Connect | Issuer URL. The server reads `{issuer}/.well-known/openid-configuration`. HTTPS, except on localhost |
| `AUTH_OIDC_CLIENT_ID` | For OpenID Connect | Client ID registered at the provider |
| `AUTH_OIDC_CLIENT_SECRET` | For OpenID Connect | Client secret |
| `AUTH_OIDC_NAME` | No | Name on the sign-in button, "Continue with ..." (default: `SSO`) |
| `AUTH_OIDC_REDIRECT_URI` | No | Custom redirect URI |
| `AUTH_OIDC_PROVIDER_ID` | No | Key that accounts are linked under in the database (default: `oidc`). Don't change it once people have signed in |

Register `{AUTH_BASE_URL}/v1/auth/callback/oidc` as the redirect URI, for example
`https://everruns.example.com/api/v1/auth/callback/oidc`. Then:

```bash
export AUTH_MODE=full
export AUTH_OIDC_ISSUER=https://id.example.com
export AUTH_OIDC_CLIENT_ID=everruns
export AUTH_OIDC_CLIENT_SECRET=your-client-secret
export AUTH_OIDC_NAME="Example ID"
export AUTH_DISABLE_PASSWORD=true   # optional: the provider is the only way in
export AUTH_DISABLE_SIGNUP=true     # optional: only existing accounts can sign in
```

- The provider must send the `email` claim with `email_verified: true`. A sign-in
  without it is refused.
- A first sign-in creates an account, or links to an existing one with the same
  verified email. An account that already belongs to another provider is not
  linked.
- The provider decides who the person is. Organizations and roles stay in Everruns.
- ID tokens must be signed with a public key (RS, PS, ES or EdDSA). The flow always
  uses PKCE.

## Common Tasks

### Generate JWT Secret

```bash
# Using OpenSSL
openssl rand -hex 32

# Using Python
python3 -c "import secrets; print(secrets.token_hex(32))"
```

### Verify Authentication is Working

```bash
# Check auth config endpoint
curl http://localhost:9300/api/v1/platform/auth/config

# Should return:
# {"mode":"none","password_auth_enabled":false,"oauth_providers":[],"signup_enabled":false}

# For admin mode:
curl -X POST http://localhost:9300/api/v1/platform/auth/login \
  -H "Content-Type: application/json" \
  -d '{"email":"admin@example.com","password":"your-password"}'
```

### Create Personal Access Token

```bash
# Login first to get access token
TOKEN=$(curl -s -X POST http://localhost:9300/api/v1/platform/auth/login \
  -H "Content-Type: application/json" \
  -d '{"email":"user@example.com","password":"password"}' | jq -r '.access_token')

# Create personal access token
curl -X POST http://localhost:9300/api/v1/platform/auth/personal-access-tokens \
  -H "Authorization: Bearer $TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"name":"my-token"}'

# Read-only token: add "scopes": ["read"]
curl -X POST http://localhost:9300/api/v1/platform/auth/personal-access-tokens \
  -H "Authorization: Bearer $TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"name":"ci-reader","scopes":["read"]}'

# Response includes the full token - save it, it's shown only once
```

Omitting `scopes` creates a full-access token (`["*"]`). A read-only token
gets `403 insufficient_scope` on anything outside read access. See
[Token access](/features/ui/#token-access).

### Revoke Personal Access Token

```bash
curl -X DELETE http://localhost:9300/api/v1/platform/auth/personal-access-tokens/{token_id} \
  -H "Authorization: Bearer $TOKEN"
```

### Force Logout User

Delete their refresh tokens from database:

```sql
DELETE FROM refresh_tokens WHERE user_id = 'user-uuid-here';
```

## Troubleshooting

### "Authentication required" when AUTH_MODE=none

- Verify `AUTH_MODE` environment variable is set correctly
- Restart the server after changing environment variables

### JWT Validation Fails

- Ensure `AUTH_JWT_SECRET` hasn't changed
- Check token hasn't expired
- Verify the token is for the correct environment

### OAuth Redirect Fails

- Verify `AUTH_BASE_URL` matches the OAuth app configuration, or that `PUBLIC_APP_URL` derives the expected `{PUBLIC_APP_URL}/api` base
- Check that redirect URI in provider matches `{AUTH_BASE_URL}/v1/auth/callback/{provider}` or `{PUBLIC_APP_URL}/api/v1/auth/callback/{provider}`
- If you set `AUTH_BASE_URL`, ensure it already includes your REST API prefix (default: `/api`)
- Ensure client ID and secret are correct
- For OpenID Connect, the server log names the step that failed: discovery, token exchange, or ID token checks. The issuer in the discovery document must match `AUTH_OIDC_ISSUER`

### Password Login Returns Unauthorized

- In admin mode: check `AUTH_ADMIN_EMAIL` and `AUTH_ADMIN_PASSWORD` match
- In full mode with password disabled: check `AUTH_DISABLE_PASSWORD` isn't set
- Verify user exists and password is correct

## Database Migration

Authentication tables are included in the base schema and **auto-applied on server startup**.

No manual migration step is required. To check migration status:

```bash
# Via admin container
docker run --rm -e DATABASE_URL="$DATABASE_URL" everruns-admin migrate-info
```

## Health Check

The `/health` endpoint shows current auth mode:

```bash
curl http://localhost:9300/health
# {"status":"ok","version":"0.2.0","auth_mode":"None"}
```

## Agent Discovery Endpoints

The server publishes public documents so an AI agent that only knows the
origin can find the MCP endpoint and work out how to authenticate before it has
any credentials:

| Path | Contents |
| --- | --- |
| `/llms.txt` | What the server offers and where to start: MCP endpoint, auth.md, REST API, OpenAPI, docs |
| `/auth.md` | How to obtain credentials: OAuth 2.1 with dynamic client registration for the MCP endpoint, and personal access tokens for the REST API |
| `/.well-known/mcp/server-card.json` | MCP Server Card (SEP-1649): server identity, transport, capabilities, and where its OAuth metadata lives |
| `/.well-known/api-catalog` | API catalog (RFC 9727): the REST API with its OpenAPI document, and the MCP endpoint |
| `/.well-known/oauth-protected-resource` | Root copy of the MCP endpoint's protected resource metadata (RFC 9728), for clients that probe the bare path |
| `/robots.txt`, `/sitemap.xml` | Keep crawlers out of the console, allow the documents above, declare Content Signals |

All are generated from the running configuration rather than hardcoded, so a
self-hosted deployment describes itself:

- URLs come from `AUTH_BASE_URL` / `BASE_URL` (or `PUBLIC_APP_URL` plus
  `API_PREFIX`), the same value used for OAuth callbacks and the MCP resource
  binding. Set them to the public origin, not an internal container address,
  or the documents will advertise URLs an agent cannot reach.
- Content follows `AUTH_MODE`. Under `AUTH_MODE=none` the documents state that
  no credentials are required instead of describing an OAuth flow that is not
  enforced.
- The server card `version` and `serverInfo.version` are the running server's
  release version, the same value `/health` reports. A release updates them
  with the binary.

### Reverse proxy configuration (required)

`/auth.md`, `/llms.txt`, `/robots.txt`, and `/sitemap.xml` sit at the server
root, so a deployment that puts the UI on `/` must route these paths to the
server explicitly. Without the rule the request falls through to the UI and
returns its 404, and the document is unreachable even though the server serves
it. The proxy also owns two behaviours of `/` itself: a `Link` header pointing
at the discovery documents, and `Accept: text/markdown` answered with
`/llms.txt`, since the console renders nothing without JavaScript.

The bundled [local proxy](https://github.com/everruns/everruns/blob/main/local/Caddyfile) and
[Docker Compose stack](https://github.com/everruns/everruns/blob/main/infra/docker-compose/docker-compose.yaml)
already include it. For a custom proxy,
add these rules next to wherever `/.well-known/*` is routed:

```caddyfile
handle /.well-known/* {
	reverse_proxy server:9000
}
@agent_docs path /auth.md /llms.txt /robots.txt /sitemap.xml
handle @agent_docs {
	reverse_proxy server:9000
}
@agent_markdown {
	path /
	header Accept *text/markdown*
}
handle @agent_markdown {
	header Vary Accept
	rewrite * /llms.txt
	reverse_proxy server:9000
}
handle {
	header / +Link "</.well-known/api-catalog>; rel=\"api-catalog\", </llms.txt>; rel=\"describedby\"; type=\"text/markdown\""
	reverse_proxy ui:9305
}
```

nginx (documents only):

```nginx
location ~ ^/(auth\.md|llms\.txt|robots\.txt|sitemap\.xml)$ {
    proxy_pass http://server:9000;
}
```

Verify after deploying:

```bash
curl -fsS https://your-host/auth.md | head -1        # expect "# auth.md"
curl -fsS -H 'Accept: text/markdown' https://your-host/ | head -1   # expect "# Everruns"
curl -fsSI https://your-host/ | grep -i '^link'      # expect rel="api-catalog"
curl -fsS https://your-host/.well-known/mcp/server-card.json
```

A response of `text/html` rather than `text/markdown` means the UI answered and
the proxy rule is missing.

## Security Best Practices

1. **Never commit secrets**: Use environment variables or secret management
2. **Rotate JWT secret**: Change `AUTH_JWT_SECRET` periodically (invalidates all tokens)
3. **Use HTTPS**: Always use HTTPS in production for OAuth callbacks
4. **Limit OAuth domains**: Use `AUTH_GOOGLE_ALLOWED_DOMAINS` to restrict access
5. **Monitor personal access token usage**: Track `last_used_at` for suspicious activity
6. **Set token expiration**: Use shorter `AUTH_JWT_ACCESS_TOKEN_LIFETIME` for higher security
