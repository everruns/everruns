---
title: "Applications get unique default addresses"
description: "Application URL slugs are now scoped to each organization. Generated default addresses stay stable, and existing published links remain valid."
date: 2026-11-29
cloud: 2026-11-30
kind: improvement
significance: minor
products: [platform, cloud]
release: "0.54.0"
surfaces: [ui, api]
links:
  docs: [/features/applications/, /sre/runbooks/applications/]
---

Different organizations can now use the same [Application](/features/applications/)
URL slug. Each Application gets a stable default address with a random suffix.
For example:

```text
URL slug:        content-studio
Default address: https://content-studio-a7f93c82d410.work.example.com
```

Settings separates the organization-scoped **URL slug** from the generated
**Default address**. Earlier addresses remain aliases, preserving published links.
Every address follows the same audience and publication policy; unpublishing stops
access through all of them. Custom domains remain a future feature.

![Application settings separate the URL slug, default address, and previous addresses.](./addresses@2x.png)

The Applications list also uses the standard Everruns cards, with publication
filters, search, and separate links to open or edit an Application. Published
workspaces now call individual chats **Chats**, matching the main app.

See the [deployment guide](/sre/runbooks/applications/#default-address-migration)
for the coordinated server and browser-host update.
