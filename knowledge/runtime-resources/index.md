# Agents, sessions, and runtime resources

* [Agent Instructions Specification](agent-instructions.md) - AGENTS.md support (dynamic project instructions).
* [Legacy Agent Identities](agent-identities.md) - Refactored into virtual users.
* [Virtual Users and Everruns Users](virtual-users.md) - Canonical runtime accounts separate from platform management users.
* [Virtual Users API](virtual-users-api.md) - API contract for virtual users and links to the route and schema owners.
* [Roles](roles.md) - Org role sets on actors and agents: steer, restricted tools, approvals, assignment.
* [Continuous GitHub Agent Sources](agent-sources.md) - Source ownership, reconciliation and failure semantics.
* [Personal Agents](personal-agents.md) - A shared base agent with one layer per person: their schedules, instructions, capabilities and MCP servers.
* [Portable Agent Packages](agent-packages.md) - Shared authored definitions, assets, validation and diffs.
* [Agent Blueprints](agent-blueprints.md) - Pre-built agent definitions.
* [Agent Handoff](agent-handoff.md) - Agent handoff behavior.
* [Agents That Use Other Agents](agents-using-agents.md) - Members, created-here agents, what they share, bundled agents in packages, and the planned run costs, approvals and traces.
* [Agent Scripts](agent-scripts.md) - Agent scripts (saved shell scripts an agent owns; the resource behind tools in shell saved scripts).
* [Wake Checks](wake-checks.md) - Wake checks (a trigger or schedule decides with a script or one question whether to wake the agent).
* [Agent Triggers](agent-triggers.md) - Agent triggers (agent wakes itself on a schedule; reuses the durable scheduler).
* [Proactive Agents in Minutes](proactive-agents.md) - CI events on the GitHub trigger, change-only filters, reachable catalog hosts, safe test runs, and a builder that drafts it all.
* [User Hooks Specification](user-hooks.md) - User-authored lifecycle hooks for agent execution.
* [Agent Reliability Tests](agent-reliability-tests.md) - Agent execution reliability tests.
* [Subagents Specification](subagents.md) - Subagent orchestration.
* [Session titles](session-titles.md) - Automatic naming, sparse admission, model defaults, and explicit ownership.
* [Session Tasks](session-tasks.md) - Session task registry for background work.
* [Stuck Agents](stuck-agents.md) - When people are told in Slack that an agent waits, stopped or went silent.
* [Threads: How Agents Hand Off Work](threads.md) - Spawn agents for one-off calls, Threads for followed work, never both; parent and sibling communication, Coordinator, `/shared`.
* [Coordination](coordination.md) - Coordinator agents hand work to threads and keep the person's view of it.
* [Rooms](rooms.md) - Org-owned spaces where people and agents talk; messages that address an agent wake it, and it answers through send_message.
* [Session Participants](session-participants.md) - Session participants (host/member agents and users, addressed-turn routing, invite-mode handoff).
* [Session Resource Registry](session-resources.md) - Session resource registry.
* [Leased Resources](leased-resources.md) - Generic lease primitive.
* [Session Sandbox](session-sandbox.md) - Managed session-owned sandbox capability and lifecycle.
* [Workspace Specification](workspace.md) - Session workspace (file surface + tables).
* [Session Filesystem Specification](file-store.md) - Pluggable `SessionFileStore` backends.
* [Object Storage Specification](object-storage.md) - Optional S3-compatible blob backend for file/image content.
* [Session SQL Database Specification](session-sqldb.md) - Session-scoped SQL databases.
* [Session Export (JSONL)](session-export.md) - Session export to JSONL.
* [Session deletion](session-deletion.md) - Deleting a session is a soft delete: what stays, what stops, and who still sees it.
* [Forking Sessions](forking-sessions.md) - Fork a session into an independent copy (history + workspace + state).
* [Session Source and List Facets](session-source-and-facets.md) - How a session records the way it was started, and how the sessions list filters and counts over it.
* [Unified Knowledge](knowledge.md) - Single knowledge feature with optional indexing, file mounts, metadata and progressive disclosure.
* [Knowledge Indexing and Storage](knowledge-indexing.md) - Incremental publication, object-backed content and organization indexer BYOK.
* [Knowledge Bases Specification](knowledge-bases.md) - Retired undeployed curated-knowledge design; superseded by Unified Knowledge.
* [Open Knowledge Format (OKF) Adoption](okf-adoption.md) - Open Knowledge Format (OKF) import/export adoption for Knowledge Bases.
* [Knowledge Indexes Specification](knowledge-indexes.md) - Retired undeployed index design; superseded by Unified Knowledge.
* [Citations Specification](citations.md) - Claim-level source provenance as composable citation capabilities.
* [Memory Specification](memory.md) - Agent memory v2: stores under /memory, typed Markdown entries, the memory card, kept versions.
* [Infinity Context](infinity-context.md) - Unlimited conversation length via context management.
* [Anthropic Infinity Context Compaction](anthropic-infinity-context-compaction.md) - Append-only Anthropic message history through server-side threshold compaction.
* [Compaction](compaction.md) - Context compaction capability.
* [Session Attachments](session-attachments.md) - Attachments stored in session file storage under `/attachments`, labels with paths, attachment list after compaction, one intake path for every surface.
* [Client Hints](client-hints.md) - Generic client hints mechanism.

* [Dreaming](dreaming.md) - Background consolidation of completed experience into existing Memory files.
