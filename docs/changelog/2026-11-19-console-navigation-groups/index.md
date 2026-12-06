---
title: "Console navigation regrouped into Build, Activity and Blocks"
description: "Overview now sits under the chats, and the sidebar groups pages as Build, Activity, Blocks and Quality instead of Building, Operational and Library."
date: 2026-11-19
cloud: 2026-11-29
kind: improvement
significance: minor
products: [platform, cloud]
release: "0.54.0"
surfaces: [ui]
links:
  docs: [/features/ui/]
---

**Overview** sits under Main chat and Side chats, without a group header.
**Build** holds authoring and testing. **Activity** holds Sessions, Rooms and
Monitoring. **Blocks** holds reusable agent components and provider accounts.
Quality and Settings keep their places.

![Original regrouping: Building, Operational and Library become Build, Activity and Blocks](./sidebar@2x.png)

Breadcrumbs, Cmd-K search and the Chat first navigation rail follow the same
groups. URLs stay unchanged. See [UI](/features/ui/).

## Update 2026-11-20

**Activity** is now called **Observability**.

## Update 2026-11-29

**Build** now lists Agents, Applications, then Playground, followed by Extractions
when adopted. **Observability** and **Blocks** start collapsed. Select either
heading to expand or collapse it; all available pages remain searchable with Cmd-K.
