---
type: Test Case
title: "TC002: Agent Stats - Recorded costs and pricing confidence"
description: "Verify that Agent Stats separates recorded service costs from unreported expenses, scopes usage to the selected sessions, and explains unknown runtime and idle session lifetime."
tags:
  - everruns
  - ui
  - cost
---

# TC002: Agent Stats - Recorded costs and pricing confidence

## Description

Verify that Agent Stats separates recorded service costs from unreported expenses, scopes usage
to the selected sessions, and explains unknown runtime and idle session lifetime.
See [Agent Stats](../../../ui/agent-stats.md) and
[accounting confidence](../../../security/budgeting.md#sandbox-time).

## Preconditions

- Disposable local stack with explicit authentication mode and a verified health endpoint.
- Signed-in org member allowed to view the fixture agents and Costs.
- An agent that delegated to a worker, with recent usage matching the data below.
  Record fresh agent/session IDs and the posting window; unrelated existing usage
  cannot satisfy the assertions. The automated backend fixtures in
  `crates/server/src/storage/backend_tests/agent_breakdown.rs` demonstrate the scope.
- A closed sandbox interval with an unknown actual stop time is recorded as
  unpriced. Never create this fixture in a production organization.

## Test Data

| Session | Model request cost | Other recorded costs |
|---|---:|---|
| Coordinator's own session | $1.43 | $4.50 sandbox estimate + $0.10 search |
| Delegated worker session | $0.84 | $0.25 images + $0.20 storage + unpriced sandbox |
| Worker's independent session | $100.00 | $100.00 estimate |

Report images and search plus a new storage service source; all must appear
without a dedicated cost column. Unreported and organization-shared expenses
remain excluded rather than assigned to this agent.

## Steps

1. Open the coordinator's Stats tab for the fixture posting window.
2. Inspect Whole runs, then switch to This agent only and back.
3. Open Review costs. Inspect the unpriced notice and the source/basis breakdown.
4. Return to Stats and inspect the session lifetime explanation.
5. Repeat the view at 390 and 1440 CSS pixels, in light and dark themes.

## Expected Result

- Whole runs shows $7.32 Recorded cost, marked partial
  with one unpriced record. The independent worker session contributes nothing.
- This agent only shows $6.03 Recorded cost without the
  child's unpriced record. Switching back restores the original totals.
- The breakdown lists every reported source with its pricing basis; priced parts
  do not hide unknown components.
- Unknown runtime is never presented as a zero provider bill. Costs explains
  that a rate cannot verify past runtime; provider invoices remain authoritative.
- Session lifetime explicitly includes idle time and is not labelled active work.
- Values, labels, controls and links remain readable without page-level horizontal overflow.
