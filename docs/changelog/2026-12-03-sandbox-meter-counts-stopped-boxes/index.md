---
title: Sandbox running time stops when the provider stops the box
description: Everruns now records a Sandbox as paused when Daytona or another provider stopped it first, so the running-time meter no longer counts weeks of stopped boxes.
date: 2026-12-03
kind: fix
significance: notable
products: [platform, cloud]
surfaces: [ui, api]
links:
  docs: [/features/sandbox-templates/]
---

A 30-day Daytona bill of $27 showed up in Everruns as about $600 of Sandbox
time. Daytona's own auto-stop was set to 5 minutes, shorter than Everruns'
idle pause, so Daytona stopped boxes first and Everruns kept recording them as
running, sometimes for weeks.

Now Everruns pauses idle Sandboxes itself, and Daytona's auto-stop is only a
last resort, 15 minutes past **Idle after**. When a provider stops or loses a
Sandbox anyway, the regular status check records it as paused or lost within a
few minutes, logs why in the Sandbox's events, and the meter stops counting.
See [Idle and retention](/features/sandbox-templates/#idle-and-retention).
