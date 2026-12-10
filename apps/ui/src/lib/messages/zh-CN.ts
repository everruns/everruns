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
import { messages as roles } from "./zh-CN/roles";
import { messages as linking } from "./zh-CN/linking";
export const messages: Readonly<Record<string, string>> = Object.assign(
  Object.create(null),
  linking,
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
);
