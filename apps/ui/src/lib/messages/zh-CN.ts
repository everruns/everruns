import { messages as harnessRuntime } from "./zh-CN/harness-runtime";
import { messages as discord } from "./zh-CN/discord";
import { messages as modelDefaults } from "./zh-CN/model-defaults";
import { messages as onboardingModels } from "./zh-CN/onboarding-models";
import { messages as applications } from "./zh-CN/applications";
import { messages as email } from "./zh-CN/email";
import { messages as qualityMonitoring } from "./zh-CN/quality-monitoring";
import { messages as mcpApps } from "./zh-CN/mcp-apps";
import { messages as extractions } from "./zh-CN/extractions";
import { messages as rooms } from "./zh-CN/rooms";
import { messages as toolApproval } from "./zh-CN/tool-approval";
import { messages as chatLayout } from "./zh-CN/chat-layout";
import { messages as slackSocketMode } from "./zh-CN/slack-socket-mode";
import { messages as providerCredentials } from "./zh-CN/provider-credentials";
import { messages as channelsAndTriggers } from "./zh-CN/channels-and-triggers";
import { messages as sandboxBuilds } from "./zh-CN/sandbox-builds";
import { messages as agentCost } from "./zh-CN/agent-cost";
import { messages as sharedControls } from "./zh-CN/shared-controls";
import { messages as tracing } from "./zh-CN/tracing";
import { messages as chatCrash } from "./zh-CN/chat-crash";
import { messages as healthFixers } from "./zh-CN/health-fixers";
import { messages as backgroundLimits } from "./zh-CN/background-limits";
import { messages as monitoringTimeline } from "./zh-CN/monitoring-timeline";
import { messages as agentStats } from "./zh-CN/agent-stats";
import { messages as orgHome } from "./zh-CN/org-home";
import { messages as runRequests } from "./zh-CN/run-requests";
import { messages as costs } from "./zh-CN/costs";
import { messages as evals } from "./zh-CN/evals";
import { messages as evalCases } from "./zh-CN/eval-cases";
import { messages as catalog0 } from "./zh-CN/agents-01";
import { messages as catalog1 } from "./zh-CN/agents-02";
import { messages as catalog2 } from "./zh-CN/agents-03";
import { messages as catalog3 } from "./zh-CN/capabilities-01";
import { messages as catalog4 } from "./zh-CN/chat-01";
import { messages as catalog5 } from "./zh-CN/chat-02";
import { messages as catalog6 } from "./zh-CN/common-01";
import { messages as catalog7 } from "./zh-CN/common-02";
import { messages as catalog8 } from "./zh-CN/common-03";
import { messages as catalog9 } from "./zh-CN/common-04";
import { messages as catalog10 } from "./zh-CN/common-05";
import { messages as catalog11 } from "./zh-CN/common-06";
import { messages as catalog12 } from "./zh-CN/common-07";
import { messages as catalog13 } from "./zh-CN/common-08";
import { messages as catalog14 } from "./zh-CN/harnesses-01";
import { messages as catalog15 } from "./zh-CN/operations-01";
import { messages as catalog16 } from "./zh-CN/operations-02";
import { messages as catalog17 } from "./zh-CN/operations-03";
import { messages as catalog18 } from "./zh-CN/settings-01";
import { messages as catalog19 } from "./zh-CN/settings-02";
import { messages as catalog20 } from "./zh-CN/semantic";
import { messages as externalWorker } from "./zh-CN/external-agent";
import { messages as permissions } from "./zh-CN/permissions";
import { messages as roles } from "./zh-CN/roles";
import { messages as linking } from "./zh-CN/linking";
import { messages as aiClients } from "./zh-CN/ai-clients";
export const messages: Readonly<Record<string, string>> = Object.assign(
  Object.create(null),
  {
    "Signing key created": "已创建签名密钥",
    "Access approved": "已批准访问",
    "Access revoked": "已撤销访问",
    "Grant signed": "已签署授权",
    "Tools discovered": "已发现工具",
    "Discovery failed": "发现失败",
    "Tool called": "已调用工具",
    "Tool call failed": "工具调用失败",
    "Access denied": "访问被拒绝",
    "No matching activity": "没有匹配的活动",
    "Register the issuer and JWKS with the partner before approving an agent.":
      "批准智能体前，请先向合作方注册签发者和 JWKS。",
    "A new key can be created every five minutes. Previous public keys remain available for ten minutes.":
      "每五分钟可创建一个新密钥。之前的公钥会保留十分钟。",
    Confirm: "确认",
    "MCP workload identity": "MCP 工作负载身份",
    "Rotate signing key": "轮换签名密钥",
    "Create signing key": "创建签名密钥",
    Issuer: "签发者",
    Scopes: "权限范围",
    "Approve agent access": "批准智能体访问",
    "Anyone who can run this agent can use its approved tools. Review the revision before granting access.":
      "任何可运行此智能体的人都能使用其获批工具。请先检查版本再授予访问权限。",
    "Resource URL": "资源 URL",
    "Authorization server": "授权服务器",
    "Token endpoint": "令牌端点",
    "Target account (optional)": "目标账户（可选）",
    "Scopes (space-separated)": "权限范围（以空格分隔）",
    "Tools (space-separated)": "工具（以空格分隔）",
    "Scheduled sessions only": "仅限计划会话",
    "Trigger ID (optional)": "触发器 ID（可选）",
    "Change failed. Check the revision, policy and key rotation interval.":
      "更改失败。请检查版本、策略和密钥轮换间隔。",
    "Workload activity": "工作负载活动",
  },
  linking,
  aiClients,
  permissions,
  roles,
  onboardingModels,
  modelDefaults,
  applications,
  qualityMonitoring,
  // First, so a translation another catalog already owns keeps its wording.
  toolApproval,
  sandboxBuilds,
  externalWorker,
  catalog0,
  catalog1,
  catalog2,
  catalog3,
  catalog4,
  catalog5,
  catalog6,
  catalog7,
  catalog8,
  catalog9,
  catalog10,
  catalog11,
  catalog12,
  catalog13,
  catalog14,
  catalog15,
  catalog16,
  catalog17,
  catalog18,
  catalog19,
  catalog20,
  tracing,
  chatCrash,
  healthFixers,
  sharedControls,
  agentCost,
  backgroundLimits,
  monitoringTimeline,
  agentStats,
  orgHome,
  runRequests,
  costs,
  evals,
  evalCases,
  discord,
  channelsAndTriggers,
  slackSocketMode,
  providerCredentials,
  chatLayout,
  extractions,
  rooms,
  mcpApps,
  email,
  harnessRuntime,
);
