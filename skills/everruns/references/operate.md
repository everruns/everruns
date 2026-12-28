# Operate an Everruns organization

Everything here is read-only unless the user asks for a change, so run it with
MCP `query` or the CLI. Commands are the `everruns` command language (see the
[cli.md](cli.md)); check flags with `--help`.

Start broad with the organization's costs, then drill into the agents and
sessions they point at.

## Usage and spend

```bash
everruns costs summary get --group-by agent,day   # this month by default; --from and --to set the window
everruns costs summary get --agent-id <agent_id> --group-by source
everruns agents costs get <agent_id>              # one agent, this month
everruns sessions cost get <session_id>           # where one session's spend went
everruns sessions stats                           # how many sessions, and their state
```

`--group-by` takes any of `agent`, `session`, `source` (provider and model),
`started_by`, `basis`, `user` and `day`, comma-separated. The summary also
counts usage that has no price and says when its groups were cut short: pass
both on instead of presenting the total as complete.

Report numbers with their time range and units.

## Budgets

```bash
everruns budgets list --help          # limits per session, agent, user or organization
everruns budgets ledger list --help   # what was charged and when
```

Creating a budget, changing a limit or topping up spends or restricts money:
confirm the subject, amount and currency with the user first, then use
`execute` with `--reason`.

## What is broken

1. `everruns health-issues list`: problems Everruns already detected (provider
   credentials, failing integrations). `everruns health-issues get <id>` explains one.
2. Failing work: `everruns agents failures list <agent_id>` lists the sessions
   with failed turns over the last day, recovered ones included. Open one
   ([debug-session.md](debug-session.md)).
3. Per-agent checks: `everruns agents health-checks list --help`.

## Who changed what

- `everruns history org --help`: every recorded change across the
  organization, newest first, with the reason given.
- `everruns history list <id>` and `everruns history diff --help` for one entity.
- `everruns orgs audit-logs list --help`: sign-ins, membership and other
  security events.

When a behavior change lines up with a recorded change, say so with both
timestamps. Rolling back (`history restore`) is a change: ask first.

## Models and providers

- `everruns models list`, and the organization default model.
- `everruns providers list --help`: which model providers are configured.
  Provider keys are entered by the user on the **Providers** page, never through you.

## Reporting back

Lead with the answer (a number, a list of broken things, the change that
explains it), then the evidence: the query or command, the time range, and
links to the agents and sessions involved.
