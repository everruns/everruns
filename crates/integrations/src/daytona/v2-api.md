# Daytona v2 API routes

New sandboxes use the v2 API. Read the current [management OpenAPI](https://api.daytona.com/openapi.json)
and [toolbox OpenAPI](https://www.daytona.com/docs/toolbox-openapi.json) for schemas.

Use `daytona_create_sandbox`, `daytona_exec`, and `daytona_manage_sandbox` for
creation, execution, and deletion. These tools preserve session ownership,
leases, and provider-specific network settings. Raw create, migration, and
policy-changing v2 calls are not supported through the agent-facing raw tool.

For read-only inspection use `GET /sandboxes/search`, `GET /sandboxes/{id}`,
and `GET /images/search`. Sandbox collections are filtered to session-owned
resources. For in-sandbox operations use `/toolbox/{sandbox_id}/...` with the
v2 toolbox paths, such as `/files`, `/processes`, or `/computeruse/display/info`.

Legacy v0 sandboxes use `/sandbox/{id}` and the legacy OpenAPI file beside
this guide. Do not send API credentials, custom proxy URLs, or ownership
labels in raw requests.
