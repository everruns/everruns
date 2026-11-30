---
title: "Console navigation regrouped into Build, Activity and Blocks"
description: "Overview now sits under the chats, and the sidebar groups pages as Build, Activity, Blocks and Quality instead of Building, Operational and Library."
date: 2026-11-19
kind: improvement
significance: minor
products: [platform, cloud]
surfaces: [ui]
links:
  docs: [/features/ui/]
---

The console sidebar has fewer, clearer groups. **Overview** sits right under
Main chat and Side chats, with no group header, because it is the
organization's home page. **Build** holds just Agents and Playground. **Activity**
holds what ran: Sessions, Rooms and Monitoring. **Blocks** holds everything
agents are made from and run on, starting with what agents use by name
(Harnesses, Capabilities, Skills, Plugins, Knowledge, Memory, Extractions,
Virtual Users) and ending with the pages that hold provider accounts (Models,
Web search, Sandboxes). Quality and Settings are unchanged.

![The console sidebar before, with Building, Operational and Library, and after, with Overview under the chats, then Build, Activity and Blocks](./sidebar@2x.png)

Before, Extractions sat above Overview at the top of Building, and Models and
Web search shared a Library group with Capabilities and Knowledge. Breadcrumbs,
Cmd-K search and the Chat first navigation rail follow the same groups. Every
page keeps its URL. See [UI](/features/ui/) for the full list.

## Update 2026-11-20

**Activity** is now called **Observability**. It still holds Sessions, Rooms and Monitoring.

## Update 2026-11-29

**Build** now lists Agents, Applications, then Playground, followed by Extractions
when adopted. **Observability** and **Blocks** start collapsed. Select either
heading to expand or collapse it; all available pages remain searchable with Cmd-K.
