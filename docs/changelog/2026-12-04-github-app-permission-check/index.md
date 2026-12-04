---
title: Health tells you when an agent's GitHub App lacks a permission
description: Everruns now checks each agent's GitHub App against what the agent does, and opens a Health issue with a link to the App's settings before a run hits a 403.
date: 2026-12-04
kind: improvement
significance: notable
products: [platform, cloud]
surfaces: [ui, api]
links:
  docs: [/features/mcp/]
---

A housekeeping agent was given the GitHub MCP server's Dependabot tools and
told to patch alerts. Its GitHub App had never been asked for Dependabot
alerts, so the first run would only have found out from a 403. The same agent
already had one merge refused because the App could not touch workflow files.

Everruns now works out what each agent's App needs from what the agent does:
Workflows write when it may merge, and Dependabot, code scanning or secret
scanning reads when a GitHub MCP server acting as the agent exposes those
tools. New Apps ask for exactly that. For existing Apps, every 6 hours (or when
you press **Check again**) Everruns reads the installation's permissions from
GitHub and opens a Health issue naming what is missing, in the words GitHub's
settings use:

> Housekeeping's work needs Dependabot alerts: Read-only, Workflows: Read and
> write, which its GitHub App was never granted.

**Open App settings** goes straight to the App's permissions page. The issue
closes on its own once the installation accepts the change.
