# agentd in your own binary

agentd as a library: `src/main.rs` builds an agentd binary with an OpenAI
provider and a tool of its own, `utc_now`, both running inside the binary.
Agents name the tool; the binary answers it, so the definition only
describes it.

## Run it

```bash
export OPENAI_API_KEY=...
cargo run -p everruns-agentd-example-assistant -- serve --dev --data ./assistant-data
```

The binary takes every `agentd` command (`serve`, `node`, `executor`, ...)
because it calls `everruns_agentd::cli::run` with its own host. In another
terminal:

```bash
curl -s -X PUT localhost:7700/v1/agents/assistant -H 'content-type: application/json' \
  -d @examples/agentd-assistant/agents/assistant.json
SESSION=$(curl -s -X POST localhost:7700/v1/sessions -H 'content-type: application/json' \
  -d '{"agent_id": "assistant"}' | python3 -c 'import json,sys; print(json.load(sys.stdin)["id"])')
curl -s -X POST "localhost:7700/v1/sessions/$SESSION/messages?wait=true" \
  -H 'content-type: application/json' -d '{"text": "What time is it in Kyiv?"}'
curl -s "localhost:7700/v1/sessions/$SESSION/messages"
```

The agent calls `utc_now`, the binary answers it, and the agent replies with
the time. `GET /v1/tools` lists the tools the binary offers.
`agents/reviewer.json` is a second agent with no tools; push it the same way.

For a fleet of shards instead of one install, run the binary as the node of
`scripts/agentd/fleet.py`:
`AGENTD_NODE_BIN=target/debug/everruns-agentd-example-assistant python3 scripts/agentd/fleet.py up --shards 1`.

## What it shows

- `StandardHost::new().provider(...).tool(...)`: model providers and tools
  that live in your binary, with credentials that never leave it.
- One binary for every agentd role, so your host runs the same in
  development (`serve --dev`) and in a cluster.
