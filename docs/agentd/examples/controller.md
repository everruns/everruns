---
title: Multi-tenant Controller
description: Drive agentd from a Python backend with a namespace per customer, labeled sessions, usage from /v1/stream, and spend limits the controller enforces.
sidebar:
  label: Multi-tenant Controller
---

Source: [`examples/agentd-standalone`](https://github.com/everruns/everruns/tree/main/examples/agentd-standalone)

This example uses `agentd` as a standalone backend for a multi-tenant app.
`controller.py` uses only the Python standard library. It owns customers, keys,
and spend limits, while `agentd` stores sessions and runs every turn.

## What it does

1. Makes a namespace per customer (`acme` and `globex`) with `PUT /v1/namespaces/{ns}`.
2. Pushes each namespace an OpenAI key bound to the `openai` provider and two
   agent definitions (`triage` and `support`) from `agents/*.json`.
3. Runs each customer's question through `triage` to classify the topic, then
   starts a `support` session labeled with the `topic`.
4. Reads `GET /v1/stream?type=Usage` with a cursor, sums each customer's cost
   by the record's `namespace`, and closes the namespace of a customer over its
   `$0.50` limit.

## Run it

Start `agentd`:

```bash
agentd serve --dev --data ./agentd-data
```

Or from the repository:

```bash
cargo run -p everruns-agentd -- serve --dev
```

In another terminal, export an OpenAI key and run the controller:

```bash
export OPENAI_API_KEY=...
python3 examples/agentd-standalone/controller.py
```

Against a protected install, also set `AGENTD_URL` and `AGENTD_API_KEY`.

Expected output:

```text
acme agent support: revision 1
acme agent triage: revision 1
globex agent support: revision 1
globex agent triage: revision 1

[acme] (repair) My rear brake squeaks. How long would a repair take?
  -> Repairs take two working days. ...

[globex] (opening-hours) Are you open on Mondays?
  -> We're closed on Mondays; we're open Tuesday to Saturday, 10:00 to 18:00.

acme: $0.0007 spent of $0.50 (open)
globex: $0.0006 spent of $0.50 (open)
```

Running it a second time pushes the same agents (their revisions stay unchanged)
and adds to each customer's spend.

## Key snippets

### 1. A namespace per customer, with its own key and agents

```python
for customer in customers:
    ns = f"/v1/namespaces/{customer}"
    call("PUT", ns, {"open": True})
    call("PUT", f"{ns}/secrets/openai-key", {"value": openai_key})
    call("PUT", f"{ns}/providers/openai", {"driver": "openai", "secret": "openai-key"})
    for agent_id, definition in agents():
        call("PUT", f"{ns}/agents/{agent_id}", definition)
```

### 2. Chain agents with immutable session labels

```python
sessions = f"/v1/namespaces/{customer}/sessions"
triage = call("POST", sessions, {"agent_id": "triage"})
kind = call("POST", f"/v1/sessions/{triage['id']}/messages?wait=true", {"text": question})

session = call("POST", sessions, {"agent_id": "support", "labels": {"topic": reply(kind).strip()}})
answer = call("POST", f"/v1/sessions/{session['id']}/messages?wait=true", {"text": question})
```

### 3. Bill from one ordered stream, and enforce your own limits

Every stream record carries its namespace and its session's labels. `agentd`
keeps no balances: the controller decides, and closes a namespace to stop it.

```python
cost, cursor = {}, ""
while True:
    page = call("GET", f"/v1/stream?type=Usage&after={cursor}")
    for record in page["data"]:
        cost[record["namespace"]] = cost.get(record["namespace"], 0) + record["cost_micros"]
    cursor = page["cursor"]
    if not page["data"]:
        break
for customer, micros in cost.items():
    if micros > LIMIT_MICROS:
        call("PUT", f"/v1/namespaces/{customer}", {"open": False})
```

## Related guides

- [Quickstart](/agentd/quickstart/)
- [Production & HA](/agentd/production/) (namespaces and scoped secrets)
- [HTTP API](/agentd/api/)
