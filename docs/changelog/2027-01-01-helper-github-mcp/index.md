---
title: The GitHub MCP server of a helper agent uses the starting agent's App
description: GitHub MCP calls of a helper agent now go through the same GitHub App as its other GitHub tools, so re-running CI no longer fails with a 403.
date: 2027-01-01
kind: fix
significance: minor
products: [platform]
surfaces: [api]
links:
  docs: [/capabilities/github/#authentication]
---

A helper started by another agent [acts through that agent's GitHub App](/capabilities/github/#authentication). Its built-in GitHub tools did, but its GitHub MCP server used the helper's own connection. When that was the shared App, pushing and merging worked while an MCP call such as re-running failed CI jobs got `403 Resource not accessible by integration`.

Both now act through the starting agent's App, and the token still holds only what the helper itself may do. A helper set to use its own GitHub keeps doing so everywhere.
