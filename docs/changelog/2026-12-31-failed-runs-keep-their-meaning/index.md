---
title: "A failed reply tells you what happened and where to fix it"
description: "Chat errors now say whether sending again can help, link to the page that fixes the cause, and carry a reference for the server logs."
date: 2026-12-31
kind: improvement
significance: notable
products: [platform, framework]
surfaces: [ui, api, agent]
links:
  docs: [/how-to/handle-errors-and-cancellation/, /reference/errors/]
---

Many different causes used to end in the same general sentence. Now the message names the cause, says whether
sending again helps, and has a button to the page that fixes it: providers,
models or costs for administrators, a new chat when the agent was deleted.

![A failed reply with a trace button and a reference, and one with a button to the providers page](./failed-replies@2x.png)

Three causes have [their own code](/reference/errors/) instead of `processing_error`:

| Code | What happened | Send again? |
|---|---|---|
| `provider_request_rejected` | The provider did not accept the request | No, choose another model |
| `provider_response_invalid` | The answer broke off or was empty | Yes |
| `storage_unavailable` | The storage behind the session did not answer | Yes, shortly |

When the cause is a fault on the server, the message carries a reference:

```json
{
  "error_code": "processing_error",
  "error_fields": {
    "reference": "turn_01a2589d4c7b7f3e9d105b8e6c21f4aa"
  }
}
```

Search the server logs for that ID to find the full cause. If your code retries
on `dependency_unavailable`, retry on `storage_unavailable` instead. See
[Handle errors and cancel turns](/how-to/handle-errors-and-cancellation/).
