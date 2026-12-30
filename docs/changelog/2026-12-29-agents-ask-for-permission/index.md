---
title: "Agents ask in the chat for what they may not do yet"
description: "An agent that needs to merge a pull request or add an MCP server shows a card, and the person allows it once, for the chat, or always."
date: 2026-12-29
kind: feature
significance: major
products: [platform, framework]
surfaces: [ui, api, code]
links:
  docs: [/capabilities/permissions/, /capabilities/roles/, /framework/agents/]
---

An agent used to stop when a setting was off, and someone had to go and change
it. Now it asks. The card says what the agent wants to do and on whose account.

![A card asking to merge a pull request in acme/billing, with Allow once, Allow in this chat, Always allow and Deny](./permission-card@2x.png)

**In the UI:** choose what each action needs on the agent's **Access** tab, see
what people allowed, and revoke it there. A [role](/capabilities/roles/) can say
who may approve what. Slack shows the same card. GitHub merges and personal MCP
servers ask by default; see [Permissions](/capabilities/permissions/).

**In code:** declare what a tool needs and what the agent may do alone (see
[Permissions in the Framework](/framework/agents/#permissions)):

```rust
use everruns::permissions::{PermissionScope, Permissions, ToolPermission};

let refund = ToolPermission::new("orders.refund").target("order", "{order}");
let settings = Permissions::new().ask_up_to("orders.refund", PermissionScope::Once);
# let _ = (refund, settings);
```
