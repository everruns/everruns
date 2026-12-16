---
title: Yolop editors get the setup page and Codex device sign-in by default
description: Yolop over ACP now offers its local provider setup page without a flag, and /setup login codex --device signs in to Codex from the editor chat.
date: 2026-12-16
kind: breaking
significance: notable
products: [yolop]
surfaces: [cli]
links:
  prs: [everruns/yolop#985]
---

Connecting a provider from an editor no longer needs extra setup.

`yolop --acp` now offers its local setup page by default: editors show an
"Open the yolop setup page" sign-in option, and a session that opens with no
provider connected posts the link. The page is where an API key, base URL or
model is entered, since ACP has no secure way to ask for one. The
`--acp-setup-page` flag is removed; drop it from your editor's agent config.
To turn the page off, launch with `--no-acp-setup-page` or set it in
`settings.toml`:

```toml
acp_setup_page = false
```

In the editor chat, `/setup login codex --device` runs the Codex device-code
sign-in and shows the link and code there. Use it when a Codex model rejects
your current ChatGPT login; the error message now points to it.
`/setup login codex` also works as a shorthand for the browser sign-in.
