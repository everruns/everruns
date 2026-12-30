---
title: Personal Browser
description: Let an agent work in a browser window on your own computer, with the sites you signed in to there, connected with one CLI command.
appliesTo: [platform]
---

| | |
|---|---|
| **ID** | `personal_browser` |
| **Category** | Browser |
| **Features** | None |
| **Dependencies** | None |
| **Risk** | High (the agent acts in sites you are signed in to) |

Some things only work in your own browser, such as a site you are signed in to.
With this capability the agent can use a separate Chrome window on your computer
while you keep it connected. No cloud browser is involved.

## Connect your browser

Sign in with the [CLI](/features/cli/), then run:

```bash
everruns browser
```

A Chrome window opens with a profile of its own. Sign in to the sites the agent
should reach; your everyday Chrome profile, its cookies and its passwords stay
out of it. The sign-ins are kept for next time. Press `Ctrl+C` to disconnect.

| Option | Effect |
|---|---|
| `--data-dir <DIR>` | Where the window keeps its profile |
| `--chrome <PATH>` | The Chrome or Chromium to start |
| `--headless` | No visible window |

One browser is connected per person. Connecting a second computer replaces the
first. For an agent in Slack, link your Slack account to your Everruns account
first, so that both are the same person.

## What the agent can do

The `personal_browser` tool takes the same actions as
[Browser Use](/capabilities/browser-use/#tools): read the page, find elements,
click, type, fill forms, take screenshots and manage tabs. An agent can have
both, and use the hosted browser for ordinary pages.

The settings `viewport_width`, `viewport_height` and the action budget are the
same as in Browser Use:

```json
{ "ref": "personal_browser" }
```

## Safety

- **You are asked.** Using the browser needs the
  [permission](/capabilities/permissions/) `personal.browser.use`, which only
  you can give: once, for the chat, or always.
- **Only yours.** The agent reaches the browser of the person whose message it
  is answering, and only while they are the only person in the conversation. In
  a shared channel it is refused.
- **Your machine runs the actions.** Everruns sends an action and gets its
  result. It never gets a connection to the browser, its cookies or its saved
  passwords.
- **No local addresses.** Pages on `localhost` and private networks are refused,
  and the network access lists of the agent and the session apply.
- **Nothing is kept on the way.** The action and its result are cleared from the
  queue when the call ends. The result stays in the conversation, like that of
  any other tool.

What a page says can still try to steer the agent. Keep the sites you sign in to
in this window to the ones it needs, and set `personal.browser.use` to ask once
if you want to see every use.

A [schedule you made](/capabilities/self-setup/) may use the browser too, if you
allowed it always and the window is connected when the schedule runs.
