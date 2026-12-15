---
title: Modal sandboxes start again after a Modal change
description: Modal stopped accepting the image builder version Everruns asked for, so new Modal sandboxes failed to start. Everruns now asks for builder 2025.06.
date: 2026-12-06
kind: fix
significance: notable
products: [platform, framework]
release: "0.54.0"
surfaces: [operations]
links:
  docs: [/features/sandbox-templates/]
---

Modal began refusing image builder version 2024.10, so every new Modal
sandbox failed with "Image builder version 2024.10 is no longer supported by
this client version". Everruns now requests builder 2025.06, and sandboxes
from [sandbox templates](/features/sandbox-templates/) that use Modal start,
pause, resume and enforce egress rules again. Nothing changes in your
templates or settings: upgrade, and the next sandbox starts.
