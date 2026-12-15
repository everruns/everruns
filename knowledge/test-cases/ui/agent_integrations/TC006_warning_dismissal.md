---
type: Test Case
title: "TC006: Personal warning dismissal"
description: "Verify MCP warning severity, persistent personal dismissal and restoration without hiding errors or resolving shared health."
tags:
  - everruns
  - ui
  - health
---

# TC006: Personal warning dismissal

## Description

Verify MCP warning severity, persistent personal dismissal and restoration without
hiding errors or resolving shared health.

## Preconditions

- Disposable local stack with verified health and explicit authentication mode.
- A visible agent with an open MCP sign-in issue and a stable health episode.
- A second warning and a blocking error available as controls.
- Two organizations or independent browser contexts for persistence and isolation.

## Test Data

| Fixture | Purpose |
| --- | --- |
| Sample CI Watcher, active | Owns a `needs_sign_in` MCP warning for a sample server |
| Second open warning | Remains visible when the first is dismissed |
| Unavailable model error | Never receives a warning-dismiss control |
| Same issue, new episode | Resurfaces despite the previous acknowledgment |

Record fresh agent, issue, episode and organization identifiers. Re-read canonical
issue status and the authenticated user's preference value after each mutation;
allow up to 10 seconds for the UI and cache to update. Keep rejected-write checks
separate from already successful acknowledgments.

## Steps

1. Open Overview at desktop and 390px widths, in light and dark themes.
2. Verify the MCP issue uses amber warning styling and keeps its Review link.
3. Dismiss that warning. Verify other warnings and blocking errors remain.
4. Reload, and open a fresh browser context for the same person. Verify the
   acknowledgment persists and the Overview count excludes that warning.
5. Open the collapsed dismissed list. Review the original issue, then restore it.
6. On Agents, dismiss the same warning and verify Overview and its count agree.
7. In Health, verify canonical status remains open and the personal action offers
   restoration. A read-only member can acknowledge their own warning without
   gaining repair or agent-management permissions.
8. Switch organizations and verify the acknowledgment does not hide another
   organization's warning. Restore the original organization afterward.
9. Record a new episode or changed MCP failure condition. Verify it appears again;
   changing only the last-checked timestamp must keep the old occurrence quiet.
10. Reject a preference save, then retry. The warning stays visible on failure,
    the error is readable, and a successful retry hides only that occurrence.

## Expected Result

- Individual warnings can be acknowledged and restored personally across devices.
- MCP sign-in loss is a warning; unavailable models and other errors remain visible.
- Dismissal never changes credentials, budgets, detector checks or shared issue state.
- No horizontal page overflow, inaccessible action, or browser exception.

## References

- [Health issues](../../../operations/health-issues.md)
- [Overview](../../../ui/org-home.md)
- [MCP sign-in health](../../../integrations/mcp-oauth-grant-health.md)
