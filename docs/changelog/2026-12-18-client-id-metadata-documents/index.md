---
title: MCP clients sign in with Client ID Metadata Documents, logos included
description: Everruns accepts and publishes OAuth Client ID Metadata Documents, so MCP clients connect without registration and show a verified host and logo.
date: 2026-12-18
kind: feature
significance: notable
products: [platform, cloud, framework]
surfaces: [api, ui]
links:
  docs: [/features/mcp/, /framework/mcp-authentication/]
---

An MCP client can now use an HTTPS URL as its OAuth client ID, the way the MCP authorization spec recommends. Everruns fetches the document behind it, accepts only the redirect URIs it lists, and shows where it came from ([MCP](/features/mcp/#client-trust-and-attribution)):

```json
{
  "client_id": "https://app.example.com/oauth/client.json",
  "client_name": "Example App",
  "redirect_uris": [
    "https://app.example.com/oauth/callback"
  ],
  "token_endpoint_auth_method": "none"
}
```

The authorization page and **Settings > AI clients** now show the client's logo and a link to its website, and name the host that served a document client's metadata ("Verified by app.example.com" in the list). Clients that register dynamically can send a logo and links too; theirs stay labeled self-declared. Confidential clients can authenticate with `private_key_jwt` against the keys in their document.

It works the other way as well. Everruns publishes its own document at `/v1/oauth/client-metadata.json` and uses it when it connects to an MCP server that supports it, so no registration step is needed. Framework apps can do the same with `OAuthLogin::begin_with_metadata_document` ([MCP authentication](/framework/mcp-authentication/#oauth)).
