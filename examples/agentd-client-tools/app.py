#!/usr/bin/env python3
"""Tools your app runs: agentd keeps the session and calls the model; when the
agent calls one of the app's tools, the turn waits, the app runs the tool
against its own data and hands back the result. Standard library only.

    agentd serve --dev                              # or the Docker setup in README.md
    OPENAI_API_KEY=... python3 app.py

The shop's orders never leave the app: agentd sees only the tool results the
app chooses to give.
"""
import json
import os
import pathlib
import sys
import time
import urllib.error
import urllib.request

URL = os.environ.get("AGENTD_URL", "http://127.0.0.1:7700").rstrip("/")
KEY = os.environ.get("AGENTD_API_KEY")  # unset against `serve --dev`
HERE = pathlib.Path(__file__).parent

# The app's own data, which the tools below read and change.
ORDERS = {
    "A-1042": {"status": "shipped", "carrier": "DHL", "eta": "2026-12-08", "address": "12 Mill Lane"},
    "A-1043": {"status": "packing", "address": "4 Harbour Street"},
}


def lookup_order(order_id):
    order = ORDERS.get(order_id)
    return {"order_id": order_id, **order} if order else {"error": f"no order {order_id}"}


def change_address(order_id, address):
    order = ORDERS.get(order_id)
    if not order:
        return {"error": f"no order {order_id}"}
    if order["status"] == "shipped":
        return {"error": f"{order_id} has shipped; the address can no longer change"}
    order["address"] = address
    return {"order_id": order_id, "address": address, "changed": True}


TOOLS = {"lookup_order": lookup_order, "change_address": change_address}


def call(method, path, body=None, timeout=60):
    request = urllib.request.Request(
        URL + path,
        method=method,
        data=None if body is None else json.dumps(body).encode(),
        headers={"content-type": "application/json"},
    )
    if KEY:
        request.add_header("authorization", f"Bearer {KEY}")
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:
            text = response.read().decode()
    except urllib.error.HTTPError as error:
        sys.exit(f"{method} {path}: {error.code} {error.read().decode()}")
    return json.loads(text) if text else None


def ask(session, after, text):
    """Send `text` and serve the agent's tool calls until its turn ends.
    Returns the answer, the tools that ran and the last event seen.

    The session's own events are read here (`GET /v1/sessions/{id}/events`):
    a paused turn's tool call shows up there at once."""
    call("POST", f"/v1/sessions/{session}/messages", {"text": text})
    ran = []
    while True:
        events = call("GET", f"/v1/sessions/{session}/events?order_desc=true&limit=100")["data"]
        for event in sorted(events, key=lambda e: e["sequence"]):
            if event["sequence"] <= after:
                continue
            after = event["sequence"]
            if event["type"] == "turn.failed":
                sys.exit(f"turn failed: {json.dumps(event['data'])[:400]}")
            if event["type"] == "turn.completed":
                return event["data"].get("final_answer_preview", ""), ran, after
            if event["type"] != "tool.call_requested":
                continue
            results = []
            for tool_call in event["data"]["tool_calls"]:
                tool = TOOLS.get(tool_call["name"])
                result = tool(**tool_call["arguments"]) if tool else {"error": "unknown tool"}
                ran.append(f"{tool_call['name']}({json.dumps(tool_call['arguments'])})")
                results.append({"tool_call_id": tool_call["id"], "result": result})
            call("POST", f"/v1/sessions/{session}/tool-results", {"tool_results": results})
        time.sleep(0.5)


def main():
    openai_key = os.environ.get("OPENAI_API_KEY") or sys.exit("set OPENAI_API_KEY")
    call("PUT", "/v1/secrets/openai-key", {"value": openai_key})
    call("PUT", "/v1/providers/openai", {"driver": "openai", "secret": "openai-key"})
    definition = json.loads((HERE / "agents" / "orders.json").read_text())
    print(f"agent orders: revision {call('PUT', '/v1/agents/orders', definition)['revision']}")

    session = call("POST", "/v1/sessions", {"agent_id": "orders", "labels": {"app": "shop"}})["id"]
    after = 0
    used = set()
    for text in [
        "Where is my order A-1042?",
        "Please deliver order A-1043 to 9 Station Road instead.",
    ]:
        answer, ran, after = ask(session, after, text)
        used.update(name.split("(")[0] for name in ran)
        print(f"\n> {text}")
        for line in ran:
            print(f"  [app ran {line}]")
        print(f"  {answer}")

    # The examples run in CI against a real model: fail loudly when the agent
    # answered without the app's tools.
    if used != set(TOOLS) or ORDERS["A-1043"]["address"] != "9 Station Road":
        sys.exit(f"expected both tools to run and the address to change; ran {sorted(used)}")


if __name__ == "__main__":
    main()
