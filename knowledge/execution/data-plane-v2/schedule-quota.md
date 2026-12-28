---
type: Specification
title: Organization schedule capacity
description: The directory reserves trusted organization schedule capacity before session shards may enable schedules, including after recovery.
tags:
  - data-plane-v2
  - schedules
  - quotas
---

# Organization schedule capacity

Organization schedules span physical session shards. Counting each shard and
then creating a schedule races when separate coordinators observe the same
last slot. After protocol four, the directory owns atomic capacity reservations
from the trusted organization policy; a caller cannot choose a larger limit.
Every active increase, including re-enabling a disabled schedule, needs that
reservation and an exact session incarnation, generation, branch and revision.
The session commits only while its view still matches. A lost create reply may
return the already-created row after its own revision increment, but that
read-only retry still requires the same incarnation, generation and branch.
A restored existing row cannot acknowledge an old history's permit. Existing
per-session limits apply to both creation and re-enabling.

A lost reply retains capacity conservatively. Reconciliation first proves the
schedule is inactive and commits a session revision fence, then releases the
exact directory token. Deletion requires the directory's permanent tombstone
and confirmation across registered replicas. Frozen move sources cannot release
capacity from a stale view. A restored history cannot reuse a permit that was
released while that history was gone.

Bootstrap inventories are payload-free and paginated. Every shard's start token
is captured before any final token is checked, providing a common interval of
stable membership. Directory registry incarnation/revision and trusted config
revision must still match when bootstrap commits. Move copies deduplicate by
schedule identity. A legacy population above its current policy limit refuses
bootstrap with an explicit unavailable result, while cancellation remains
usable. New shards must prove protocol support and an empty metered inventory
before joining a directory whose quota is active.

A shard rebuild disables its restored organization schedules and persists their
reauthorization intent while retaining pending trigger times. It never treats
historical enabled state as fresh capacity. A bounded leader cursor retries
normal directory admission after protocol finalization and resumes the pending
trigger when admitted. A lower current cap leaves excess schedules explicitly
pending. Cancellation removes the recovery intent and advances the session
fence, so an in-flight recovery cannot revive it. Protocol finalization rejects
inconsistent recovery markers; legacy enable and manual-trigger paths cannot
bypass them. Counts report authorized capacity, including uncertain admissions,
or a clear unavailable result.

Source: [schedule_quota.rs](../../../crates/agentd/src/execution/schedule_quota.rs),
[schedule_quota_client.rs](../../../crates/agentd/src/execution/schedule_quota_client.rs),
[schedule_inventory.rs](../../../crates/agentd/src/execution/schedule_inventory.rs),
[node_schedule_quota.rs](../../../crates/agentd/src/cluster/node_schedule_quota.rs).
Admission and recovery checks:
[schedule_quota_tests.rs](../../../crates/agentd/src/execution/schedule_quota/tests.rs),
[schedule_quota.rs](../../../crates/agentd-testkit/tests/consolidated/schedule_quota.rs).
