import { messages as agentSetup } from "./fr/agent-setup";
import { messages as discord } from "./fr/discord";
import { messages as modelDefaults } from "./fr/model-defaults";
import { messages as onboardingModels } from "./fr/onboarding-models";
import { messages as applications } from "./fr/applications";
import { messages as email } from "./fr/email";
import { messages as qualityMonitoring } from "./fr/quality-monitoring";
import { messages as mcpApps } from "./fr/mcp-apps";
import { messages as extractions } from "./fr/extractions";
import { messages as rooms } from "./fr/rooms";
import { messages as toolApproval } from "./fr/tool-approval";
import { messages as chatLayout } from "./fr/chat-layout";
import { messages as slackSocketMode } from "./fr/slack-socket-mode";
import { messages as providerCredentials } from "./fr/provider-credentials";
import { messages as channelsAndTriggers } from "./fr/channels-and-triggers";
import { messages as sandboxBuilds } from "./fr/sandbox-builds";
import { messages as agentCost } from "./fr/agent-cost";
import { messages as sharedControls } from "./fr/shared-controls";
import { messages as tracing } from "./fr/tracing";
import { messages as chatCrash } from "./fr/chat-crash";
import { messages as healthFixers } from "./fr/health-fixers";
import { messages as backgroundLimits } from "./fr/background-limits";
import { messages as monitoringTimeline } from "./fr/monitoring-timeline";
import { messages as agentStats } from "./fr/agent-stats";
import { messages as orgHome } from "./fr/org-home";
import { messages as runRequests } from "./fr/run-requests";
import { messages as costs } from "./fr/costs";
import { messages as evals } from "./fr/evals";
import { messages as evalCases } from "./fr/eval-cases";
import { messages as catalog0 } from "./fr/agents-01";
import { messages as catalog1 } from "./fr/agents-02";
import { messages as catalog2 } from "./fr/agents-03";
import { messages as catalog3 } from "./fr/capabilities-01";
import { messages as catalog4 } from "./fr/chat-01";
import { messages as catalog5 } from "./fr/chat-02";
import { messages as catalog6 } from "./fr/common-01";
import { messages as catalog7 } from "./fr/common-02";
import { messages as catalog8 } from "./fr/common-03";
import { messages as catalog9 } from "./fr/common-04";
import { messages as catalog10 } from "./fr/common-05";
import { messages as catalog11 } from "./fr/common-06";
import { messages as catalog12 } from "./fr/common-07";
import { messages as catalog13 } from "./fr/common-08";
import { messages as catalog14 } from "./fr/harnesses-01";
import { messages as catalog15 } from "./fr/operations-01";
import { messages as catalog16 } from "./fr/operations-02";
import { messages as catalog17 } from "./fr/operations-03";
import { messages as catalog18 } from "./fr/settings-01";
import { messages as catalog19 } from "./fr/settings-02";
import { messages as catalog20 } from "./fr/semantic";
import { messages as externalWorker } from "./fr/external-agent";
import { messages as roles } from "./fr/roles";
import { messages as linking } from "./fr/linking";
export const messages: Readonly<Record<string, string>> = Object.assign(
  Object.create(null),
  linking,
  roles,
  agentSetup,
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
