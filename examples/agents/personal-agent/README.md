# Personal agent

One agent, shared by everyone in the workspace. Each person changes their own
copy by asking for it in chat: what it remembers, how it answers, which MCP
servers, skills, scripts, repositories and plugins it has, and what it does on a schedule. Its
shell is Bashkit, inside the server, so it needs no sandbox provider.

## Start it

You need Docker, a model key and a Slack workspace where you may install apps.

```bash
TS_AUTHKEY=tskey-auth-... everruns docker up --tunnel tailscale
everruns agents import examples/agents/personal-agent
```

Without a public address, leave `--tunnel` out and use
[Socket Mode](https://everruns.com/docs/capabilities/slack/#socket-mode-or-request-url).

In the console:

1. **Models**: enable a model and make it the default. The transcript below is GPT-6.2 Sol.
2. **Settings > Slack workspaces**: connect your workspace.
3. The agent's **Channels and triggers > Slack**: **Publish**, then **Add to Slack**.

Then once per person: in Everruns, select **Link a Slack account** in your
account settings, and send the agent the code it shows as a direct message. Without it the agent
talks to you and remembers you, but its permission cards cannot be answered.

For your own browser, on the computer where the browser is:

```bash
everruns login
everruns browser
```

## Walk through it

Send these one at a time as a direct message. **Card** means Slack shows a
permission card and the agent waits for you.

| Say | What happens |
| --- | --- |
| I live in Austin and my team embeds Bashkit in a Rust service. Please remember that. | Saved to your memory. |
| From now on, answer me in two lines at most. | Card. An instruction for you alone. |
| Learn this as a skill called standup: three bullets, Done, Doing, Blocked, each under ten words, then one question for the team. | Card, with the whole skill on it. |
| My standup: I merged the parser fix, I am writing its tests, and I am waiting for the design review. | Follows the skill. |
| Save a script called split: it takes a total and a number of people, and prints what each pays, rounded up to the cent. | Card, with the script on it. |
| Use split for 187.40 and 6 people. | Runs the saved script: 31.24. It works in your later conversations too. |
| Add my repository acme/app, you can change it. | Card. The first use asks you to connect GitHub. |
| Fix the typos in its README and open a pull request. | Pushes a branch as you, then a card for the pull request. No sandbox starts. |
| Which plugins can I add? | The ones an admin approved in **Settings > Plugins**. Adding one shows a card. |
| Add the DeepWiki MCP server for me: https://mcp.deepwiki.com/mcp | Card. Its tools are there from your next message. |
| Ask DeepWiki how everruns/bashkit isolates files. | Answers with the server you just added. |
| Every weekday at 8 AM, check https://everruns.com/docs/changelog/ and tell me what is new for Bashkit. | Card. Runs as you, in your time zone. |
| Open https://docs.rs/bashkit in my browser and tell me the latest version. | Card. Watch it happen in the window `everruns browser` opened. |

Now have a colleague message it: "What do you know about me, and which MCP
servers and skills do I have?" It knows nothing about them, and has none of your servers.

To start over, ask it to forget what it remembers and to delete the schedule,
the instruction, the skill, the script, the repository, the plugin and the server.

## A sandbox when a job needs one

Everything above runs in Bashkit. To let people have code built and tested, add
`"sandbox_fleet"` to `capabilities` under `self_setup` in `agent.toml` and
connect Daytona. Each person turns it on for themselves ("turn on sandboxes"),
and a sandbox runs only while a job uses it.

## In your own program

The same idea on the Framework, with no server:
[examples/personal-agent](../../personal-agent).

How it works: [Self-Setup](https://everruns.com/docs/capabilities/self-setup/),
[User MCP Servers](https://everruns.com/docs/capabilities/user-mcp-servers/) and
[Personal Browser](https://everruns.com/docs/capabilities/personal-browser/).
