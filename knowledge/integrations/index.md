# MCP, integrations, and Applications

* [Application Collaboration](application-collaboration.md) - Runtime rooms, participants, agent grants, and durable attention delivery.

* [Slack Response Policy](slack-response-policy.md) - Decide whether an agent should participate before starting a turn.

* [MCP (Model Context Protocol) Specification](mcp.md) - MCP server endpoint, OAuth 2.1 authentication, protocol, security.
* [Connected AI Clients](mcp-connected-clients.md) - Proposal: see, revoke, attribute and limit the MCP clients a user approved to act as them.
* [MCP Server Specification](mcp-servers.md) - MCP client remote server registration, CRUD API, tool naming, execution.
* [Runtime MCP Client Specification](runtime-mcp.md) - MCP client in the in-process runtime: shared core MCP module, transport abstraction (HTTP + optional stdio), pluggable auth.
* [Agent MCP Attachments (acts-as semantics)](agent-mcp-attachments.md) - Make who an MCP server acts as an explicit, fail-closed property of an Agent attachment; org MCP servers become presets; one MCP surface per Agent.
* [User MCP servers and agent MCP auth modes](user-mcp-servers.md) - Virtual users own MCP servers; agents opt in to use or manage them; agent-level servers choose service, user, or user-with-service-fallback auth; connect from chat; one mechanism shared with yolop.
* [Personal browser](personal-browser.md) - An agent works in a Chrome window on the person's own machine; the platform relays actions, never a browser connection.
* [Web Search](web-search.md) - Proposal: one web_search capability backed by search providers (free, native, Brave, Parallel) with org defaults and an Automatic order.
* [User Connections](user-connections.md) - External accounts (GitHub, GitLab, Daytona) linked to a user, resolved lazily at tool execution.
* [MCP Events: session webhooks out, agent triggers in](mcp-events.md) - /mcp clients subscribe to session webhooks; agents subscribe to their MCP servers' events as `mcp_event` triggers.
* [MCP Resources: reading attached servers' resources](mcp-resources.md) - Proposal: agents list and read resources on attached MCP servers; spec-shaped content blocks; /mcp templates and errors.
* [MCP sign-in health: no silent loss of an agent's MCP server](mcp-oauth-grant-health.md) - An agent's OAuth MCP sign-in that can no longer produce a token is marked, reported in Health ahead of and at expiry, shown as Sign in again on the MCP tab, and replaced in turns by a sign_in_required tool.
* [Published MCP Apps](published-mcp-apps.md) - Publication-scoped external hosts and connected widgets in Applications and Work Chat.
* [MCP Apps host: showing connected servers' views](mcp-apps-host.md) - Interactive views from connected MCP servers under their tool call in the console and as a picture in Slack; sandbox, confirmation and owner rules.
* [Inbound Form Mode Elicitation](mcp-form-elicitation.md) - Answering an attached MCP server's form mode elicitation through ask_user, and the trust rules that shape it.
* [Integrations](integrations.md) - Integration specs index.
* [Applications](applications.md) - Published workspaces with Chats, Rooms, memory and a shared audience.
* [Agent exposure](agent-exposure.md) - Agent-owned channel and trigger boundaries.
* [Channel Invocation](channel-invocation.md) - Channel-owned webhook and scheduled execution.
* [Channel Authentication](channel-auth.md) - Shared inbound auth framework for Agent-owned channels.
* [AgentID](agentid.md) - AgentID (OIDC for AI agents): channel preset and agents finishing other apps' AgentID sign-ins.
* [Agent Execution API](agent-execution-api.md) - Proposal: expose one agent to code with an API channel, agent keys, customer OAuth, session and run routes, shared with serve; the SDK becomes the agent client.
* [ACP Support](acp.md) - Agent Client Protocol server in the Framework, shared with Yolop: the host traits, what belongs to whom, and the rules that keep turns and prompts correct.
* [AG-UI Channel](ag-ui.md) - AG-UI 1.0 channel: wire types, runtime-event projection, the consumer pipeline, and the 1.0 rules each side keeps.
* [A2A Channel](a2a-channel.md) - A2A inbound channel.
* [Poppy Channel](poppy-channel.md) - Personal Agent Protocol (Poppy) inbound channel: a company's front door for personal agents.
* [Poppy Personal Agent](poppy-personal-agent.md) - Everruns agents as Poppy personal agents: one deployment identity, pairwise User IDs, the `poppy_client` capability.
* [A2A Capability](a2a-capability.md) - A2A outbound delegation capability.
* [AG-UI Capability](ag-ui-capability.md) - AG-UI outbound delegation: configured external AG-UI agents as spawn_agent targets backed by session tasks.
* [FCP (Free Communication Protocol) channel](fcp-channel.md) - FCP inbound channel.
* [Channels](channels.md) - One channel implementation for the Framework, serve and the server: definitions, platform drivers and one channel host in core.
* [Channelkit Migration](channelkit-migration.md) - Preserve the channel host, move Slack wire operations to Channelkit, qualify gaps upstream, and add providers after Slack parity.
* [Discord Channels](discord.md) - Bot mentions through Channelkit, with Gateway ownership, scoped credentials and shared output recovery.
* [Messaging Integrations](messaging-integrations.md) - Messaging integrations.
* [Explicit Communication](explicit-communication.md) - Agent setting where assistant text is private notes and the agent talks only through send_message and no_reply; partly built.
* [Slack Bot Integration](slack-integration.md) - Slack channel: per-agent Slack app, webhook flow, session routing, delivery, security review.
* [Slack Integration Modernization](slack-modernization.md) - Gap analysis of the Slack channel against the current Slack agent platform, with a prioritized set of improvements.
* [Slack Agent Actions](slack-agent-actions.md) - Why Slack approvals, task progress, and the second-identity problem are one missing capability.
* [Slack One-Click Install](slack-one-click-install.md) - What a live PoC established about creating per-agent Slack apps programmatically.
* [Per-agent GitHub Apps](github-apps.md) - One-click GitHub App per agent identity: one installation for GitHub tools, MCP and events.
* [GitHub Connection Model](github-model.md) - Design (awaiting approval): three GitHub identities (agent App, shared Everruns app, person), per-use cut-down tokens, triggers for listening and a GitHub channel for talking.
* [Channel conversations](channel-conversations.md) - One agent, with threads: the coordinated binding, its conversation records and per-message routing.
* [Helper connections](helper-connections.md) - Whether a helper agent uses the GitHub App, MCP sign-ins and Slack thread of the agent that started it, or its own.
* [GitHub review and security agent templates](github-agent-templates.md) - PR Reviewer and Security Scanner: guided agent examples, deterministic repeat suppression, settings the tools enforce.
* [Modal Sandboxes](modal.md) - Retired provider. Check resources before upgrading.
* [boxd Sandboxes](boxd.md) - Retired provider. Check resources before upgrading.
* [Isolated Sandboxes (Kubernetes)](kubernetes-sandbox.md) - One pod per sandbox on the deployment's own cluster: sandbox guest, VM isolation by runtime class, network-enforced egress, images, desktop, tests.
* [Plugins](plugins.md) - Plugin host: marketplaces and cross-host plugin packages installed as capabilities.
* [Model Router Specification](model-router.md) - Model Routers.

* [Work Chat Channels](work-chat.md) - Published consumer work experiences and qualified interface modes.

* [Email inbox channels](email.md) - Provider accounts, durable batch triage, progressive reads and governed replies.
