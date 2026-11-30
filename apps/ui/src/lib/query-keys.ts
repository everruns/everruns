// Query key factories for React Query
//
// Centralizes all query keys in one place for:
// - Consistent key structure across the app
// - Easy refactoring when keys need to change
// - Type-safe key generation
// - Hierarchical invalidation (e.g., invalidate all agent queries)
//
// Usage:
//   import { queryKeys } from "@/lib/query-keys";
//   useQuery({ queryKey: queryKeys.agents.list() });
//   queryClient.invalidateQueries({ queryKey: queryKeys.agents.all });

export const queryKeys = {
  // Agent queries
  agents: {
    all: ["agents"] as const,
    list: (includeArchived = false) => ["agents", { includeArchived }] as const,
    detail: (agentId: string) => ["agent", agentId] as const,
    stats: (org?: string, agentId?: string) =>
      ["agent", org, agentId, "stats"] as const,
    statsBreakdown: (
      org?: string,
      agentId?: string,
      period?: string,
      timeZone?: string,
    ) =>
      ["agent", org, agentId, "stats", "breakdown", period, timeZone] as const,
    activity: () => ["agents", "activity"] as const,
    mcpAttachments: (agentId?: string) =>
      ["agent", agentId, "mcp-attachments"] as const,
    viewSettings: (agentId: string) =>
      ["agent", agentId, "view-settings"] as const,
  },

  agentChannels: {
    all: (agentId: string) => ["agent-channels", agentId] as const,
    list: (agentId: string) => ["agent-channels", agentId, "list"] as const,
    detail: (agentId: string, channelId: string) =>
      ["agent-channels", agentId, channelId] as const,
    keys: (agentId: string, channelId: string) =>
      ["agent-channels", agentId, channelId, "keys"] as const,
  },

  agentTriggers: {
    all: (agentId: string) => ["agent-triggers", agentId] as const,
    list: (agentId: string) => ["agent-triggers", agentId, "list"] as const,
    runs: (agentId: string, triggerId: string) =>
      ["agent-triggers", agentId, triggerId, "runs"] as const,
  },

  agentGithub: {
    all: ["agent-github"] as const,
    status: (agentId: string) => ["agent-github", agentId, "status"] as const,
    repositories: (identityId: string) =>
      ["agent-github", identityId, "repositories"] as const,
  },

  // Agent example queries
  agentExamples: {
    all: ["agent-examples"] as const,
    list: () => ["agent-examples"] as const,
  },

  // Harness queries
  harnesses: {
    all: ["harnesses"] as const,
    list: (includeArchived = false) =>
      ["harnesses", { includeArchived }] as const,
    detail: (harnessId: string) => ["harness", harnessId] as const,
    stats: (org?: string, harnessId?: string) =>
      ["harness", org, harnessId, "stats"] as const,
  },

  // Harness example queries
  harnessExamples: {
    all: ["harness-examples"] as const,
    list: () => ["harness-examples"] as const,
  },

  // Session queries (sessions are org-level, with optional agent filter)
  sessions: {
    all: () => ["sessions"] as const,
    scoped: (org?: string) => ["session", org] as const,
    list: (
      org?: string,
      agentId?: string,
      offset?: number,
      limit?: number,
      includeArchived = false,
    ) =>
      [
        "sessions",
        org,
        agentId ?? "all",
        offset ?? 0,
        limit ?? 20,
        includeArchived,
      ] as const,
    byAgent: (agentId: string) => ["sessions", "agent", agentId] as const,
    /**
     * The filtered operational list (EVE-853). `filters` is the serialized
     * filter set, so it stays under `["sessions"]` and a create/update
     * invalidation refreshes every filtered view at once.
     */
    filtered: (
      org?: string,
      filters?: string,
      offset?: number,
      limit?: number,
    ) =>
      [
        "sessions",
        "filtered",
        org,
        filters ?? "",
        offset ?? 0,
        limit ?? 20,
      ] as const,
    /** Facet counts and masthead metrics for a filter set. */
    facets: (org?: string, filters?: string) =>
      ["sessions", "facets", org, filters ?? ""] as const,
    detail: (org?: string, sessionId?: string) =>
      ["session", org, sessionId] as const,
    contextReport: (org?: string, sessionId?: string) =>
      ["session", org, sessionId, "context-report"] as const,
    cost: (org?: string, sessionId?: string) =>
      ["session", org, sessionId, "cost"] as const,
    approvalMode: (org?: string, sessionId?: string) =>
      ["session", org, sessionId, "approval-mode"] as const,
    run: (org?: string, sessionId?: string) =>
      ["session", org, sessionId, "run"] as const,
    work: (org?: string, sessionId?: string, turnId?: string) =>
      ["session", org, sessionId, "work", turnId ?? "latest"] as const,
    resolvedModel: (org?: string, sessionId?: string) =>
      ["session", org, sessionId, "resolved-model"] as const,
    approvalEvents: (sessionId?: string) =>
      ["session", sessionId, "approval-events"] as const,
    approvalAudit: (org?: string, sessionId?: string) =>
      ["session", org, sessionId, "approval-audit"] as const,
    participants: (org?: string, sessionId?: string) =>
      ["session", org, sessionId, "participants"] as const,
    messageFeedback: (org?: string, sessionId?: string) =>
      ["session", org, sessionId, "message-feedback"] as const,
    messageReactions: (org?: string, sessionId?: string) =>
      ["session", org, sessionId, "message-reactions"] as const,
    stats: (org?: string) => ["sessions", "stats", org] as const,
  },

  // Event queries (events are session-level, no longer need agentId)
  events: {
    all: ["events"] as const,
    list: (sessionId: string) => ["events", sessionId] as const,
  },

  notifications: {
    all: ["notifications"] as const,
    list: () => ["notifications"] as const,
  },

  // LLM Provider queries
  providers: {
    all: ["providers"] as const,
    list: () => ["providers"] as const,
    detail: (providerId: string) => ["providers", providerId] as const,
    models: (providerId: string) =>
      ["providers", providerId, "models"] as const,
  },

  // LLM Model queries
  models: {
    all: ["models"] as const,
    list: () => ["models"] as const,
    detail: (modelId: string) => ["models", modelId] as const,
  },

  // Session files queries
  sessionFiles: {
    all: ["session-files"] as const,
    list: (sessionId: string, path?: string) =>
      ["session-files", sessionId, path ?? "/"] as const,
    detail: (sessionId: string, path: string) =>
      ["session-file", sessionId, path] as const,
  },

  // User queries
  users: {
    all: ["users"] as const,
    list: () => ["users"] as const,
    detail: (userId: string) => ["user", userId] as const,
    me: () => ["user", "me"] as const,
    apiKeys: () => ["user", "api-keys"] as const,
  },

  // Auth queries
  auth: {
    session: () => ["auth", "session"] as const,
  },

  // Capability queries
  capabilities: {
    all: ["capabilities"] as const,
    list: () => ["capabilities"] as const,
    detail: (capabilityId: string) => ["capability", capabilityId] as const,
    available: () => ["capabilities", "available"] as const,
    guardrailExamples: () => ["capabilities", "guardrail-examples"] as const,
  },

  declarativeCapabilities: {
    all: ["declarative-capabilities"] as const,
    list: () => ["declarative-capabilities"] as const,
    detail: (capabilityId: string) =>
      ["declarative-capability", capabilityId] as const,
  },

  // Durable queries
  durable: {
    workers: {
      all: ["durable-workers"] as const,
      list: () => ["durable-workers"] as const,
    },
    workflows: {
      all: ["durable-workflows"] as const,
      list: () => ["durable-workflows"] as const,
      detail: (workflowId: string) => ["durable-workflow", workflowId] as const,
    },
    runnable: {
      all: ["durable-runnable"] as const,
      list: () => ["durable-runnable"] as const,
    },
  },

  // MCP Server queries
  mcpServers: {
    all: ["mcp-servers"] as const,
    list: (includeArchived = false) =>
      ["mcp-servers", { includeArchived }] as const,
    catalog: (org?: string) => ["mcp-servers", "catalog", org] as const,
    usage: (serverId: string) => ["mcp-server", serverId, "usage"] as const,
    tools: (serverId: string) => ["mcp-server", serverId, "tools"] as const,
    detail: (serverId: string) => ["mcp-server", serverId] as const,
  },

  // Organization queries
  organizations: {
    all: ["organizations"] as const,
    detail: (orgId: string) => ["organization", orgId] as const,
    members: (orgId: string) => ["organization", orgId, "members"] as const,
    invitations: (orgId: string) =>
      ["organization", orgId, "invitations"] as const,
    egressAllowlist: (orgId: string) =>
      ["organization", orgId, "egress-allowlist"] as const,
    everrunsGithubApp: (orgId: string) =>
      ["organization", orgId, "everruns-github-app"] as const,
  },

  invitations: {
    pending: () => ["invitations", "pending"] as const,
  },

  // Virtual User Connection queries
  identityConnections: {
    all: ["identity-connections"] as const,
    list: (identityId: string) => ["identity-connections", identityId] as const,
  },

  // User Connection queries
  userConnections: {
    all: ["user-connections"] as const,
    list: () => ["user-connections"] as const,
    mcp: (org?: string) => ["user-connections", "mcp", org] as const,
  },

  // User MCP servers (servers a person adds for themselves)
  userMcpServers: {
    all: ["user-mcp-servers"] as const,
    list: (org?: string, identityId = "me") =>
      ["user-mcp-servers", org, identityId] as const,
    tools: (org: string | undefined, identityId: string, serverId: string) =>
      ["user-mcp-servers", org, identityId, "tools", serverId] as const,
  },

  // User preference (key/value) queries
  // External AI clients approved to act as the person on /mcp (user-scoped)
  connectedClients: {
    all: ["connected-clients"] as const,
    list: () => ["connected-clients"] as const,
  },

  userPreferences: {
    all: ["user-preferences"] as const,
    list: () => ["user-preferences"] as const,
    detail: (key: string) => ["user-preferences", key] as const,
  },

  // Session schedule queries
  sessionSchedules: {
    all: ["session-schedules"] as const,
    list: (sessionId: string) => ["session-schedules", sessionId] as const,
    detail: (sessionId: string, scheduleId: string) =>
      ["session-schedule", sessionId, scheduleId] as const,
  },

  chatMcpServers: {
    list: (sessionId: string) => ["chat-mcp-servers", sessionId] as const,
  },

  sessionRepositories: {
    all: ["session-repositories"] as const,
    detail: (sessionId: string) => ["session-repositories", sessionId] as const,
  },

  sessionResources: {
    all: ["session-resources"] as const,
    list: (sessionId: string) => ["session-resources", sessionId] as const,
  },

  // Session task queries
  sessionTasks: {
    all: ["session-tasks"] as const,
    list: (sessionId: string) => ["session-tasks", sessionId] as const,
    detail: (sessionId: string, taskId: string) =>
      ["session-task", sessionId, taskId] as const,
  },

  // Org-wide task queries (cross-session Work view — EVE-756)
  orgTasks: {
    all: ["org-tasks"] as const,
    list: () => ["org-tasks", "list"] as const,
    /** One session's delegation tree. `signature` changes when the root's own
     *  tasks change, which is what makes the tree refetch. */
    tree: (rootSessionId: string, signature: string) =>
      ["org-tasks", "tree", rootSessionId, signature] as const,
  },

  // Command queries
  commands: {
    all: ["commands"] as const,
    list: (sessionId: string) => ["commands", sessionId] as const,
  },

  // App queries
  apps: {
    all: ["apps"] as const,
    list: (includeArchived = false) => ["apps", { includeArchived }] as const,
    detail: (appId: string) => ["app", appId] as const,
  },

  // Memory queries — split list/detail roots to avoid prefix collision when
  // setQueriesData matches by prefix (a detail query value is a single object,
  // not an array, so a shared root would crash the list updater).
  memory: {
    all: ["memories"] as const,
    list: (includeArchived = false, search = "") =>
      ["memories", { includeArchived, search }] as const,
    detail: (memoryId: string) => ["memory", memoryId] as const,
    stores: ["memory-stores"] as const,
    entries: (memoryId: string) => ["memory-entries", memoryId] as const,
    history: (memoryId: string, path = "") =>
      ["memory-history", memoryId, path] as const,
  },

  // Knowledge Index queries — split list/detail roots to avoid prefix collision
  // when setQueriesData matches by prefix (mirrors the memory key layout).
  knowledgeIndexes: {
    all: ["knowledge-indexes"] as const,
    list: (includeArchived = false, search = "") =>
      ["knowledge-indexes", { includeArchived, search }] as const,
    detail: (indexId: string) => ["knowledge-index", indexId] as const,
    documents: (indexId: string) =>
      ["knowledge-index", indexId, "documents"] as const,
  },

  // Eval queries
  evals: {
    all: ["evals"] as const,
    list: (includeArchived = false) => ["evals", { includeArchived }] as const,
    detail: (evalId: string) => ["eval", evalId] as const,
    cases: (evalId: string) => ["eval", evalId, "cases"] as const,
    runs: (evalId: string) => ["eval", evalId, "runs"] as const,
    runDetail: (evalId: string, runId: string) =>
      ["eval", evalId, "run", runId] as const,
    experiments: (evalId: string) => ["eval", evalId, "experiments"] as const,
    allExperiments: ["evals", "experiments"] as const,
    experimentDetail: (evalId: string, experimentId: string) =>
      ["eval", evalId, "experiment", experimentId] as const,
    proposals: (agentId: string) => ["evals", "proposals", agentId] as const,
    findingFix: (issueId: string) => ["evals", "finding-fix", issueId] as const,
    findingActions: (issueId: string) =>
      ["evals", "finding-actions", issueId] as const,
  },

  // Observer queries
  observers: {
    all: ["observers"] as const,
    list: (includeArchived = false) =>
      ["observers", { includeArchived }] as const,
    detail: (observerId: string) => ["observer", observerId] as const,
    scores: (observerId: string) => ["observer", observerId, "scores"] as const,
    summary: (days: number, agentId?: string) =>
      ["observers", "summary", { days, agentId: agentId ?? null }] as const,
  },

  // Policy queries
  policies: {
    config: (resource: string) => ["policies", resource] as const,
  },

  // Skill queries
  skills: {
    all: ["skills"] as const,
    list: (includeArchived = false) => ["skills", { includeArchived }] as const,
    detail: (skillId: string) => ["skill", skillId] as const,
    content: (skillId: string) => ["skill", skillId, "content"] as const,
    usage: () => ["skills", "usage"] as const,
  },

  // Plugin marketplace queries
  pluginMarketplaces: {
    all: ["plugin-marketplaces"] as const,
    list: () => ["plugin-marketplaces", "list"] as const,
    detail: (id: string) => ["plugin-marketplaces", id] as const,
    catalog: (id: string) => ["plugin-marketplaces", id, "catalog"] as const,
  },

  // Installed plugin queries
  installedPlugins: {
    all: ["installed-plugins"] as const,
    list: () => ["installed-plugins", "list"] as const,
    detail: (id: string) => ["installed-plugins", id] as const,
  },
  myPlugins: {
    all: ["my-plugins"] as const,
  },
};
