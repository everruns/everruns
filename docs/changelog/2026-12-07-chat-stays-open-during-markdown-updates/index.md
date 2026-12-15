---
title: "Chat stays open during Markdown updates"
description: "Chat no longer disappears when a streaming reply updates a Markdown link or diagram; new chat drafts also stop sending requests without a session ID."
date: 2026-12-07
kind: fix
significance: minor
products: [platform]
surfaces: [ui]
links:
  docs: [/built-ins/harnesses/platform-chat/]
release: "0.55.0"
---

A chat could show “This chat couldn't be shown” after a Markdown link or diagram
updated while its reply was rendering. The conversation was still saved, but you
had to reload or select **Try again** to see it. Chat now keeps its content visible
through those updates. New chat drafts also wait for a session ID before checking
for pending requests. See [Platform Chat](/built-ins/harnesses/platform-chat/).

![A Markdown link icon rendered in the component showcase](./chat-link@2x.png)
