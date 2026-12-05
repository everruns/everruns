# agentd on its own: tools your app runs

The agent calls tools that live in your app, not in agentd. `app.py` is the
app: a bike shop that keeps its orders to itself. The agent in
`agents/orders.json` declares two `client_side` tools, `lookup_order` and
`change_address`. When the agent calls one, the turn waits. The app sees the
call in the session's events, runs it against its own data, and posts the
result. agentd then continues the turn with it.

## Run it

Start an install. With the `agentd` binary from a release, for development:

```bash
agentd serve --dev --data ./agentd-data
```

Or from this repository: `cargo run -p everruns-agentd -- serve --dev`.

Then, standard library Python only:

```bash
export OPENAI_API_KEY=...
python3 examples/agentd-client-tools/app.py
```

Against an install with API keys, set `AGENTD_URL` and `AGENTD_API_KEY`.

Expected output: the agent's revision, then for each message the tools the
app ran and the answer:

```text
agent orders: revision 1

> Where is my order A-1042?
  [app ran lookup_order({"order_id": "A-1042"})]
  Order A-1042 has shipped with DHL and is expected to arrive on December 8, 2026.

> Please deliver order A-1043 to 9 Station Road instead.
  [app ran change_address({"address": "9 Station Road", "order_id": "A-1043"})]
  The delivery address for order A-1043 is now 9 Station Road.
```

The script exits non-zero if the agent answered without the app's tools.

## What it shows

- `client_side` tools in an agent definition: agentd hands the call to the
  app instead of running it.
- `tool.call_requested` in `GET /v1/sessions/{session}/events`: the calls a
  waiting turn needs answered, with their ids and arguments.
- `POST /v1/sessions/{session}/tool-results` with
  `{"tool_results": [{"tool_call_id": ..., "result": ...}]}` resumes the turn.
- `turn.completed` ends it, with the answer's preview.

The full guide is [Run agents with agentd](https://everruns.com/docs/getting-started/agentd/).
