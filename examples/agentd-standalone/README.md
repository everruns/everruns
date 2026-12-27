# agentd on its own: a controller

agentd as the backend of your own app. `controller.py` is the app: it owns
customers, keys and limits, and uses agentd to keep sessions and run turns.

Each customer gets a namespace with its own OpenAI key and the agents in
`agents/`. The controller runs a short conversation per customer through two
agents (`triage` labels the question, `support` answers it), then reads the
stream for the cost of each customer's turns and closes the namespace of any
customer over its spend limit.

## Run it

Start an install. With the `agentd` binary from a release, for development:

```bash
agentd serve --dev --data ./agentd-data
```

Or from this repository: `cargo run -p everruns-agentd -- serve --dev`.

Then, standard library Python only:

```bash
export OPENAI_API_KEY=...
python3 examples/agentd-standalone/controller.py
```

Against an install with API keys, set `AGENTD_URL` and `AGENTD_API_KEY`.
Docker: `docker compose -f infra/agentd/compose.yaml up -d`
(see the compose file for the key file it reads).

Expected output: each agent's revision, then per customer the question, its
topic and the answer, then each customer's cost:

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

Running it again pushes the same agents (their revisions stay) and adds to
each customer's spend.

## What it shows

- Namespaces: each customer's own agents, keys and sessions; a session sees
  only its namespace's.
- Model keys pushed as secrets and bound to a provider; agents name only the
  provider. `PUT /v1/namespaces/{ns}/agents/{agent}/secrets/{name}` or
  `/v1/sessions/{session}/secrets/{name}` would give one agent or one session
  its own key.
- Spend limits are the controller's: it reads cost from the stream and closes
  a namespace (`{"open": false}`) to stop its turns.
- Labels: `topic` is set from the triage agent's answer, and every stream
  record about the session carries it.
- The stream (`GET /v1/stream?type=Usage`): one ordered feed of everything,
  read with a cursor.

The full guide is [Run agents with agentd](https://everruns.com/docs/agentd/quickstart/).
