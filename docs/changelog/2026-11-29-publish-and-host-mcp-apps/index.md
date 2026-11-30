---
title: "Publish Applications and Work Chat as MCP Apps"
description: "Connect a published Application or Work Chat to an MCP Apps host, and use connected servers’ interactive widgets inside both consumer experiences."
date: 2026-11-29
kind: feature
significance: notable
products: [platform, cloud]
surfaces: [ui, agent]
visual: "Work Chat showing a connected MCP App chart under its tool call, with a source label and an Expand app control."
links:
  docs: [/features/applications/#connect-an-application-as-an-mcp-app]
---

Publish an Application or Work Chat and copy its **MCP App** address into an
MCP Apps host. People can start conversations, answer questions, review tool
approvals and see the Agent's published view. Sign-in follows the publication's
audience; its token cannot open another publication or the management API.

Connected MCP servers can also draw their interactive widgets inside Application
chats and Work Chat. Widgets run in an opaque sandbox, identify their source and
ask before running tools that require confirmation. Suggested messages appear
as drafts for review. Work Chat now declares question-card support so the
runtime waits for an answer instead of silently using defaults.

![A connected MCP App in Work Chat](consumer-app.png)

See [Applications](/features/applications/#connect-an-application-as-an-mcp-app).
