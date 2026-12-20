---
title: "The SDKs talk to your own Everruns by default"
description: "A Rust, Python or TypeScript client created without a base URL or EVERRUNS_API_URL now targets a Platform on this machine at http://localhost:9300/api."
date: 2026-12-19
kind: breaking
significance: minor
products: [sdk]
surfaces: [code]
links:
  docs: [/features/sdk/]
  prs: [everruns/sdk#140]
---

The Python, TypeScript and Rust [SDKs](/features/sdk/) used to default to app.everruns.com. They
now default to `http://localhost:9300/api`, the address `everruns docker up`
serves, so a script written against a local install needs only a token. Point
a client at any other deployment the same way as before:

```bash
export EVERRUNS_API_URL=https://everruns.example.com/api
```
