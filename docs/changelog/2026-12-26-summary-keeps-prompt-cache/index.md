---
title: "Long sessions keep their prompt cache after a summary"
description: "The conversation summary no longer carries a fresh timestamp on every model call, so providers keep caching the history that follows it."
date: 2026-12-26
kind: fix
significance: minor
products: [platform]
surfaces: [agent]
---

Once a session's history was summarized, every model call started the
history with that summary, stamped with the time of the call. The stamp
changed on every call, and a provider's prompt cache ends at the first
changed byte, so nothing after the system prompt and tools was ever read
from cache again.

The summary now goes out without a timestamp. On a long Housekeeping
session on DeepSeek through OpenRouter, about two thirds of each 75k-token
call had been billed as fresh input; that part can now come from cache.
