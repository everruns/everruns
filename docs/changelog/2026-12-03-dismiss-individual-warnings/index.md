---
title: Dismiss individual health warnings
description: Acknowledge individual warnings across Overview, Agents and Health, review or restore them later, and keep blocking errors visible.
date: 2026-12-03
kind: fix
significance: notable
products: [platform, cloud]
release: "0.54.0"
surfaces: [ui]
cloud: 2026-12-04
---

An MCP server needing sign-in now appears as a warning. It explains the affected
integration without marking the whole agent as failed.

Dismiss individual warnings from Overview, Agents or Health. The choice follows
you across devices for that organization. Review and restore acknowledged
warnings from the collapsed list; new health episodes appear again.

Dismissal leaves shared issue state and other members' views intact. Blocking
errors remain visible, and sign-in repairs stay available.

![An MCP sign-in warning with a personal dismissal action](./warnings@2x.png)
