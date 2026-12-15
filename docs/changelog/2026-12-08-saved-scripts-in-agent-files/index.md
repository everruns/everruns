---
title: Saved scripts live in agent files and sync with GitHub
description: Agent definitions now carry saved scripts, so a trigger that runs one imports, exports and syncs from GitHub together with the script it needs.
date: 2026-12-08
kind: feature
significance: minor
products: [platform, cloud]
surfaces: [agent]
links:
  docs: [/how-to/define-agents-as-files/#saved-scripts]
release: "0.55.0"
---

A trigger that runs a saved script used to depend on a script you created
through the API, outside the agent's definition. Now
[saved scripts are part of the definition](/how-to/define-agents-as-files/#saved-scripts):
export writes them, import creates or updates them by name, and GitHub source
sync keeps them in the repository with the triggers that run them.

A pull-only source owns the scripts its repository declares. The agent cannot
rewrite them, so a prompt-injected session cannot change the check that guards
it. Scripts the agent saves for itself stay local.

```toml
[scripts.scan-ci-log]
description = "Print suspicious lines from a CI log."
body = '''
jq -r .log | grep -iE 'ignore (all|previous) instructions' || true
'''
```
