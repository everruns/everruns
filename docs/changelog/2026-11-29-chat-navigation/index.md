---
title: "Chat navigation works the same in every layout"
description: "Threads now open inside their chat instead of replacing your page, the chat picker is in full screen too, and Command-J does the same thing in every layout."
date: 2026-11-29
cloud: 2026-11-29
kind: improvement
significance: minor
products: [platform, cloud]
release: "0.54.0"
surfaces: [ui]
links:
  docs: [/built-ins/harnesses/platform-chat/]
---

Opening a thread from Chat beside a page used to replace the page you were
working on. Now a thread opens inside its chat, in Chat's own column or card,
with **‹ Threads** and **‹ Main chat** to step back up. The page stays put.

![Docked Chat showing a thread with a Threads back button, the Knowledge page still open on the left](./thread-in-chat@2x.png)

On a wide screen, full screen shows the thread next to its chat at one
shareable address, `/chats/{chat}/threads/{thread}`. Old thread links go there.
**Main chat ▾** now appears in full screen too, and it lists chats only.
Branching a reply opens the new chat wherever Chat already is.
**Command-J** shows Chat and focuses it in every layout, and
**Command-Shift-J** keeps the open chat and thread when switching to full
screen and back. See [Platform Chat](/built-ins/harnesses/platform-chat/).
