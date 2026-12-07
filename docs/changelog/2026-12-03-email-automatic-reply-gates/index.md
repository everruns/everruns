---
title: Automatic email replies handle routine support requests
description: Email decision gates use explicit relevance and safety criteria so routine public support requests can receive replies while uncertain mail stays held.
date: 2026-12-03
kind: fix
significance: minor
products: [platform]
release: "0.54.0"
surfaces: [api]
links:
  docs: [/features/email/]
  prs: [everruns/everruns#5778]
---

Automatic [email processing](/features/email/) could hold straightforward public
support questions and their answers because its decision gates required
near-certain scores. Admission and outbound review now use explicit relevance
and safety criteria with a qualified acceptance band. Batch triage also makes
clear that a complete-looking preview still needs full-content inspection.

Set a channel purpose that describes the permitted workflow and public facts.
Uncertain requests remain held for review. Sender authentication, scoped email
tools, separate execution and sending controls, and immutable reply recipients
remain enforced. Automatic execution and sending are still opt-in.
