---
title: "Save a script once, run it in any chat with your agent"
description: "People can now save their own shell scripts with an agent they share. A script runs by name in all of their conversations and schedules, with no sandbox."
date: 2026-12-30
kind: feature
significance: notable
products: [platform]
surfaces: [agent]
links:
  docs: [/capabilities/self-setup/, /capabilities/shell-code-mode/]
---

Get your agent to split a bill, clean up an export or total your expenses the way
you want it. Then say "save that as a script". A card shows you the script, you
allow it, and next week, in another conversation, "split 187.40 between 6" runs
the same steps.

The agent runs a saved script without reading it again, so the result does not
depend on how the model feels about arithmetic that day. Schedules can run one
too. Inside it, `tools` reaches the agent's other tools, and a call that needs
your yes still asks.

Scripts belong to the person who saved them. Colleagues who use the same agent
don't see them, and they are gone from the shell as soon as someone else joins
the conversation. They run in [Bashkit](/capabilities/bashkit-shell/), so there
is no sandbox to start or pay for.

To allow it, turn on `scripts` in [Self-Setup](/capabilities/self-setup/) on an
agent that has [Shell Code Mode](/capabilities/shell-code-mode/). The
[personal agent example](https://github.com/everruns/everruns/tree/main/examples/agents/personal-agent)
has both.
