---
type: Test Case
title: "TC002: Adopt a reusable agent template"
description: "Resumable local answers, isolated credentials, explicit activation and GitHub snapshot provenance."
tags:
  - everruns
  - test-case
  - ui
  - agent-packages
---
# TC002: Adopt a reusable agent template

## Preconditions

- Canonical DB-backed development stack is running.
- Use the Housekeeping package from `examples/agents/housekeeping-template`.
- A test GitHub installation and Slack workspace are available for live ingress.

## Steps

1. Import the package ZIP. Verify the preview identifies setup and requirements.
   An existing target cannot be overwritten by a template.
2. Confirm import lands on setup with a paused agent and draft Slack channel.
   Repeat the same import before finishing; it resumes the same installation.
3. Enter repositories, owner and Slack channel; save for later and reload.
   Verify answers persist. In a second tab, save a change; the first tab's stale
   save must be refused while preserving its draft.
4. Have Platform Chat edit the setup form. Verify it changes only the draft,
   without finishing, publishing or starting anything.
5. Finish setup. Inspect the installed lead, namespaced worker, repository
   permissions, disabled schedules and draft channel. Connect each service
   account and invite the Slack bot into the selected conversation.
6. Verify missing requirements block Start. Review the resolved model, harness,
   scopes and schedule timezone, then explicitly select Start agent.
   Verify only the lead's enabled channel intent and declared schedules activate.
7. Export the completed agent: concrete configuration is present, setup is absent,
   and credentials are redacted. An incomplete agent instead exports its template.
8. Preview the template from GitHub and adopt the reviewed commit. Verify the
   provenance records repository, path and commit without adding a sync binding
   or writing to GitHub. A changed preview commit is refused.
9. Switch organizations and inspect another agent's setup URL. No previous
   answers, cached draft or API setup record may cross the organization boundary.

## Expected Result

Setup survives navigation and reload, enforces revision checks, and never accepts
credentials as setup fields. Configuration installs normal agents atomically;
starting remains an explicit permission-checked action. Existing selected workers
retain their configuration. Ordinary package import remains unchanged.
