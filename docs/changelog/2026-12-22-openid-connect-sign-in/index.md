---
title: Sign in to Everruns with your own identity provider
description: Self-hosted Everruns accepts any OpenID Connect provider for sign-in, such as Keycloak, Okta or Auth0, next to passwords or in place of them.
date: 2026-12-22
kind: feature
significance: notable
products: [platform]
surfaces: [ui, operations]
links:
  docs: [/sre/runbooks/authentication/]
---

A self-hosted Everruns can now use your own identity provider for sign-in. Any
provider with an OpenID Connect discovery document works, including Keycloak,
Okta and Auth0. The sign-in page shows a button with the name you choose.

```bash
AUTH_MODE=full
AUTH_OIDC_ISSUER=https://id.example.com
AUTH_OIDC_CLIENT_ID=everruns
AUTH_OIDC_CLIENT_SECRET=your-client-secret
AUTH_OIDC_NAME="Example ID"
```

Register `https://your-host/api/v1/auth/callback/oidc` as the redirect URI at the
provider. Set `AUTH_DISABLE_PASSWORD=true` to make it the only way in, and
`AUTH_DISABLE_SIGNUP=true` to admit existing accounts only. The provider must
confirm the person's email address; organizations and roles stay in Everruns.
See [Authentication](/sre/runbooks/authentication/#openid-connect).
