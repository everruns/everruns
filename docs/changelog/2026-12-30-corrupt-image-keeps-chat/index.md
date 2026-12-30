---
title: "A corrupt image no longer breaks its chat"
description: "A damaged PNG is now left out of the model request, so the chat keeps working. Chats that were already stuck on one recover."
date: 2026-12-30
kind: fix
significance: minor
products: [platform, framework]
surfaces: [ui, api, code]
---

One damaged PNG could stop a chat for good. The model provider refused the
image, and because each turn sends the whole conversation again, every later
message failed too, even plain text. In the permanent Chat, which cannot be
deleted, there was no way out.

A PNG that is cut off or fails its own checksums is now left out of the
request. The model sees a short note in its place and answers the rest of the
message. Chats that are already stuck this way work again from the next
message, with nothing to change.
