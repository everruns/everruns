# Personal Agent

A personal agent in the terminal that you set up by talking to it. Everyone
starts from the same agent; the instructions, skills, MCP servers, plugins,
schedules and notes you add are yours alone. This is a real `gpt-6.2-sol` agent on Bashkit, with no
server and no sandbox provider.

Guide: [Personal Agent](../../docs/framework/examples/personal-agent.md).

## Run it

From the repository root:

```bash
export OPENAI_API_KEY="your-key"
cargo run -p everruns-personal-agent
```

It keeps each person in `people/<name>/`; pass another folder as the first
argument. Say things like:

```text
I live in Austin and my team embeds Bashkit in a Rust service. Please remember that.
From now on, answer me in two lines at most.
Learn this as a skill called standup: three bullets, Done, Doing, Blocked, each under ten words, then one question for the team.
My standup: I merged the parser fix, I am writing its tests, and I am waiting for the design review.
Add the DeepWiki MCP server for me: https://mcp.deepwiki.com/mcp
Ask DeepWiki how everruns/bashkit isolates files.
Every weekday at 8 AM, check https://everruns.com/docs/changelog/ and tell me what is new for Bashkit. Call it bashkit_news.
/run bashkit_news
Which plugins can I add? Add the release notes one.
/as Bob
What do you know about me, and which skills, plugins and MCP servers do I have?
```

You are asked before anything is added. `/run` starts a schedule now, `/as`
switches person, `/quit` ends. Quit and start again: the setup and notes are
still there.

## Where to look

- `src/lib.rs`: the shared agent, and how a person's setup goes on top of it.
- `src/tools.rs`: the tools it changes the setup with, and what each one asks.
- `plugins/`: the plugins you allow people to add, one folder each.
- `src/setup.rs`: one person's folder, and when a schedule is due.
- `src/main.rs`: the terminal, the yes or no questions and the clock.

## Tests

`cargo test -p everruns-personal-agent` checks the setup offline: what is
allowed, refused, saved, kept apart and due. It does not grade the model.
