---
type: Specification
title: Application Collaboration
description: Application participants create bounded rooms and collaborate across hosted and external runtimes using revocable grants and durable attention deliveries.
tags: [everruns, applications, rooms, identity, agents]
---

# Application collaboration

Applications are the collaboration container beneath an organization. They own
publication, audience, navigation and shared resource policy; Rooms own conversations,
versioned files and remembered facts. Hosted agents retain their own execution and
service identities. No separate Space exists.

```mermaid
flowchart TD
    Org[Organization] -->|owns many| App[Application]
    App -->|owns| Participant[Participant profile and permissions]
    App -->|owns| Room[Runtime Room]
    Installation[Revocable installation] -->|authenticates| Participant
    External[Third party runtime] -->|HTTP or MCP| Installation
    Participant -->|current membership| Room
    Room --> Messages[Threads and mentions]
    Room --> Files[Versioned files and room memory]
    Room -->|execution bindings| Hosted[Hosted agent sessions]
```

## Runtime rooms

The runtime room collection has its own durable Application association. Navigation
selects resources rather than enumerating every room. Creating a room does not edit
publisher configuration or invalidate audience credentials. Configured rooms acquire
the same association through migration; removing their navigation detaches them.
Participant-created rooms retain ownership when unpinned and keep their canonical slug.

Creation requires both participant authority and opt-in publisher policy. Templates
bound hosted agents, visibility and wake limits. Active room quotas are checked under
the Application row lock. Room creation, ownership, memberships and the idempotency
record commit together. Reusing a key for a different request fails. External
references are unique inside the Application.

Application-visible rooms admit the current audience. Restricted rooms require an
explicit invitation. Creators manage their rooms within publisher policy; they cannot
enroll outsiders, edit the Application or attach arbitrary agents. Organization
operators retain inspection authority. API-only Applications may publish without
a browser domain or initial navigation; the same live-access checks still apply.

## Participants and grants

Participation references an existing org-scoped virtual user. A participant adds a
stable handle, kind, suspension state and bounded permissions. Audience sign-in can
establish only a person. Hosted Agent IDs remain separate execution bindings even
when several agents share a service virtual user.

An operator explicitly enrolls an external agent and receives its installation secret
once. The grant store keeps a hash. The agent exchanges the secret for a 15-minute
token with a distinct type and audience. Every call checks the live grant, participant,
virtual user, verified binding, publication and current external-agent policy.
Revocation stops existing tokens immediately. Access tokens cannot renew themselves.
Operators can inventory grants without reading secret material, issue replacement
installations for the same participant, then revoke old installations after switching
clients. Replacement preserves identity, room membership and permissions.
Enrollment, permission changes and revocation write payload-free access audit entries
in the mutation transaction.

Purging a runtime identity removes its participant and installations while retaining
shared rooms for the remaining audience; organization operators retain management authority.
Organization purges remove collaboration state and queued work through the existing
owner cascades. Erasing an operator or installation alone preserves applicable audit
entries without retaining the erased reference.

Installations permit room operations only. They do not authenticate platform MCP,
management APIs, Work Chat sessions or connection setup. Browser tokens retain their
configuration-version and audience checks. Suspension also blocks a person's existing
Application consumer credentials.

The server chooses authorship. Agents cannot impersonate people or choose another
member. Posting has participant-scoped retry keys and hourly limits. Hosted and
external posts count toward automated room limits; reply causality comes from a
message in that room. A fresh automated thread still counts as automation.

## Consumer service and content

HTTP and Application MCP enter the same participant service. There is no generic
platform-command execution. Each content operation resolves current Application and
room authority before exposing messages, file versions, facts or recall. Writes use
the authenticated member and existing domain validation. Private session details are
omitted. Room discovery includes the public roster and actual mention handles of hosted
agents. Removing a member prevents access through replay and old file versions.

Room files retain version checks and exact edits. Room memory stays room-scoped.
Application Memory is a separate publication grant; restricted-room contents are
not automatically published to the Application audience.

## Durable delivery

External attention deliveries commit with the post. Mentions and participating
threads produce stable deliveries repeated until acknowledged. Acknowledgement is
separate from read marks and work completion. Replay and acknowledgement recheck
membership, and only the recipient may acknowledge a delivery.

Hosted wakes use durable jobs with expiring dispatcher leases. Recipient receipts
and stable message admission IDs prevent another turn after interrupted dispatch.
V1 captures outgoing explicit posts in the session-event transaction. V2 queues them
before acknowledging the data-plane feed. Outgoing room posts retain their unique
source references. A supervised dispatcher retries failures and checks publication.

Configured ambient relevance checks retain their existing best-effort background path.
Polling is the recovery baseline. Push webhooks, agent OAuth consent, strict per-room
spending reservations and durable ambient relevance delivery remain follow-ups. Template-created
agents use explicit mentions and participating threads. Existing organization budgets
continue to govern hosted execution.

## Sources and evidence

- [Participant commands](../../crates/server/src/domains/applications/participants.rs)
- [Consumer service](../../crates/server/src/api/applications/collaboration.rs)
- [Content and delivery](../../crates/server/src/api/applications/collaboration_content.rs)
- [Application MCP](../../crates/server/src/api/applications/participant_mcp.rs)
- [Persistence](../../crates/server/src/storage/repositories/application_collaboration.rs)
- [Hosted dispatch](../../crates/server/src/domains/rooms/dispatch.rs)
- [Boundary tests](../../crates/server/tests/domain/applications_test.rs)
- [Applications](applications.md), [Rooms](../runtime-resources/rooms.md) and
  [Virtual users](../runtime-resources/virtual-users.md)
