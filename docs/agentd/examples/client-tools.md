---
title: Client-side Tools
description: Keep business data inside your application by declaring client_side tools that agentd pauses on and your app executes.
sidebar:
  label: Client-side Tools
---

Source: [`examples/agentd-client-tools`](https://github.com/everruns/everruns/tree/main/examples/agentd-client-tools)

In this example, `agentd` holds the session and calls the model, while your app
owns its internal order records and executes tools locally. Private data never
leaves your app: `agentd` sees only the tool results your code chooses to return.

## What it does

1. Pushes `agents/orders.json`, which declares two `client_side` tools:
   `lookup_order` and `change_address`.
2. Creates a session and sends two customer requests asynchronously.
3. Watches `GET /v1/sessions/{session}/events` for `tool.call_requested`.
4. Runs the requested tool against the app's own `ORDERS` store and posts the
   result back to `POST /v1/sessions/{session}/tool-results`.
5. Lets `agentd` resume the turn and produce the final answer (`turn.completed`).

## Run it

Start a local `agentd` install:

```bash
agentd serve --dev --data ./agentd-data
```

Or from the repository:

```bash
cargo run -p everruns-agentd -- serve --dev
```

Run the Python app (standard library only):

```bash
export OPENAI_API_KEY=...
python3 examples/agentd-client-tools/app.py
```

Expected output:

```text
agent orders: revision 1

> Where is my order A-1042?
  [app ran lookup_order({"order_id": "A-1042"})]
  Order A-1042 has shipped with DHL and is expected to arrive on December 8, 2026.

> Please deliver order A-1043 to 9 Station Road instead.
  [app ran change_address({"address": "9 Station Road", "order_id": "A-1043"})]
  The delivery address for order A-1043 is now 9 Station Road.
```

## Key snippets

### 1. Declare `client_side` tools in the agent definition

```json
{
  "name": "orders",
  "instructions": "You help customers of a small bike shop with their orders. Look orders up with lookup_order and never guess an order's state. To change a delivery address, call change_address; tell the customer what the shop system answered.",
  "model": { "provider": "openai", "model": "gpt-6-luna" },
  "tools": [
    {
      "type": "client_side",
      "name": "lookup_order",
      "description": "Look up an order by its id in the shop system.",
      "parameters": {
        "type": "object",
        "properties": { "order_id": { "type": "string", "description": "Such as A-1042" } },
        "required": ["order_id"]
      }
    },
    {
      "type": "client_side",
      "name": "change_address",
      "description": "Change where an order is delivered. Fails for orders that have shipped.",
      "parameters": {
        "type": "object",
        "properties": {
          "order_id": { "type": "string" },
          "address": { "type": "string" }
        },
        "required": ["order_id", "address"]
      }
    }
  ]
}
```

### 2. Answer `tool.call_requested` and resume the turn

```python
call("POST", f"/v1/sessions/{session}/messages", {"text": text})
while True:
    events = call("GET", f"/v1/sessions/{session}/events?order_desc=true&limit=100")["data"]
    for event in sorted(events, key=lambda e: e["sequence"]):
        if event["sequence"] <= after:
            continue
        after = event["sequence"]
        if event["type"] == "turn.completed":
            return event["data"].get("final_answer_preview", ""), ran, after
        if event["type"] != "tool.call_requested":
            continue
        results = []
        for tool_call in event["data"]["tool_calls"]:
            tool = TOOLS.get(tool_call["name"])
            result = tool(**tool_call["arguments"]) if tool else {"error": "unknown tool"}
            results.append({"tool_call_id": tool_call["id"], "result": result})
        call("POST", f"/v1/sessions/{session}/tool-results", {"tool_results": results})
```

## Related guides

- [HTTP API](/agentd/api/#sessions) (`/events`, `/sse`, `/tool-results`, `/tool-approvals`)
- [Multi-tenant controller](/agentd/examples/controller/)
