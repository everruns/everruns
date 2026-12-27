---
type: Investigation
title: Unit-test quality review
description: The standard for deciding which unit tests to keep, replace or remove.
tags:
  - testing
  - maintenance
---

# Unit-test quality review

The objective is a useful, efficient regression suite. Each source test declaration
must receive an individual review of its assertions, production path, fixtures,
and overlap with other tests. A heuristic match, passing execution, or coverage
percentage does not establish test quality.

A per-test ledger recorded those decisions during the 2026 review. It was removed
on 2026-12-27: decisions were bound to file hashes, and the code had moved on for
nearly all of them. Git history keeps it. New reviews apply the standard below in
the pull request that changes the tests.

## Review standard

Keep tests that protect observable behavior, independent protocol contracts,
security defaults, error redaction, meaningful boundary cases, or type constraints
that are themselves the contract. Similar setup is not sufficient evidence of
duplication. Different implementations may need the same conformance scenarios.

Replace tests that only reproduce production logic, inspect test-local constants,
assert their own mock's behavior, or tolerate empty output and complete no-ops.
Remove redundant checks when the retained test demonstrably protects the same
behavior. Exercise configuration through its consumer when the use of the setting
is the relevant behavior. Keep network-dependent integration tests out of the unit
suite; make failures deterministic and bounded.

Efficiency includes maintenance and diagnosis as well as execution time. Prefer
small fixtures, deterministic clocks, local transports, and a precise failure
signal. Fewer tests or lines alone are not a success measure.

Provider fixtures must own their network identity when clients cache by origin.
Slack's local HTTP fixtures use an unpooled server: reusing an address across
independent test runtimes can reuse connections whose runtime has stopped. Keep
the real protocol assertions and delivery counts; do not mask transport failures
with retries. See the [shared Slack fixture](../../crates/server/src/channels/slack/events/tests_support.rs).
