---
title: Multi-tenant Controller
description: Drive agentd from a Python backend with per-customer groups, spend caps, labeled sessions, and usage tracking from /v1/stream.
sidebar:
  label: Multi-tenant Controller
---

Source: [`examples/agentd-standalone`](https://github.com/everruns/everruns/tree/main/examples/agentd-standalone)

This example uses `agentd` as a standalone backend for a multi-tenant app.
`controller.py` uses only the Python standard library. It owns customers, keys,
and spend caps, while `agentd` stores sessions and runs every turn.

## What it does

1. Pushes an OpenAI key bound to the `openai` provider (`PUT /v1/secrets/openai`).
2. Pushes two agent definitions (`triage` and `support`) from `agents/*.json`.
3. Creates a group per customer (`acme` and `globex`) with a `$0.50` spend cap.
4. Runs each customer's question through `triage` to classify the topic, then
   starts a `support` session labeled with both `customer` and `topic`.
5. Reads `GET /v1/stream?type=Usage` with a cursor and prints each customer's
   turn cost and cumulative spend.

## Run it

Start `agentd` with `--group-label customer`:

```bash
agentd serve --dev --group-label customer --data ./agentd-data
```

Or from the repository:

```bash
cargo run -p everruns-agentd -- serve --dev --group-label customer
```

In another terminal, export an OpenAI key and run the controller:

```bash
export OPENAI_API_KEY=...
python3 examples/agentd-standalone/controller.py
```

Against a protected install, also set `AGENTD_URL` and `AGENTD_API_KEY`.

Expected output:

```text
agent support: revision 1
agent triage: revision 1

[acme] (repair) My rear brake squeaks. How long would a repair take?
  -> Repairs take two working days. ...

[globex] (opening-hours) Are you open on Mondays?
  -> We're closed on Mondays; we're open Tuesday to Saturday, 10:00 to 18:00.

acme: $0.0007 this run, $0.0007 of $0.50 spent
globex: $0.0006 this run, $0.0006 of $0.50 spent
```

Running it a second time pushes the same agents (their revisions stay unchanged)
and adds to each customer's tracked spend.

## Key snippets

### 1. Push keys, agents, and per-customer spend limits

```python
call("PUT", "/v1/secrets/openai", {"value": openai_key, "bind": {"model": "openai"}})

for agent_id, definition in agents():
    pushed = call("PUT", f"/v1/agents/{agent_id}", definition)
    print(f"agent {agent_id}: revision {pushed['revision']}")

for customer in customers:
    call("PUT", f"/v1/groups/{customer}", {"spend_usd": 0.50})
```

### 2. Chain agents with immutable session labels

```python
triage = call("POST", "/v1/sessions", {"agent_id": "triage", "labels": {"customer": customer}})
kind = call("POST", f"/v1/sessions/{triage['id']}/messages?wait=true", {"text": question})

session = call(
    "POST",
    "/v1/sessions",
    {"agent_id": "support", "labels": {"customer": customer, "topic": reply(kind).strip()}},
)
answer = call("POST", f"/v1/sessions/{session['id']}/messages?wait=true", {"text": question})
```

### 3. Read one ordered usage stream for billing

Every stream record carries its session's labels, so you can group spend by
customer without querying each session individually:

```python
cost, cursor = {}, ""
while True:
    page = call("GET", f"/v1/stream?type=Usage&after={cursor}")
    for record in page["data"]:
        customer = record["labels"].get("customer", "?")
        cost[customer] = cost.get(customer, 0) + record["cost_micros"]
    cursor = page["cursor"]
    if not page["data"]:
        break
```

## Related guides

- [Quickstart](/agentd/quickstart/)
- [Production & HA](/agentd/production/) (groups, spend limits, and scoped secrets)
- [HTTP API](/agentd/api/)
