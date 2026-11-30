import { messages as discord } from "./messages/uk/discord";
import { messages as modelDefaults } from "./messages/uk/model-defaults";
import { messages as onboardingModels } from "./messages/uk/onboarding-models";
import type { SupportedLocale } from "./locale-registry";
import { messages as applications } from "./messages/uk/applications";
import { messages as email } from "./messages/uk/email";
import { messages as qualityMonitoring } from "./messages/uk/quality-monitoring";
import { messages as mcpApps } from "./messages/uk/mcp-apps";
import { messages as extractions } from "./messages/uk/extractions";
import { messages as rooms } from "./messages/uk/rooms";
import { messages as toolApproval } from "./messages/uk/tool-approval";
import { messages as chatLayout } from "./messages/uk/chat-layout";
import { messages as slackSocketMode } from "./messages/uk/slack-socket-mode";
import { messages as providerCredentials } from "./messages/uk/provider-credentials";
import { messages as channelsAndTriggers } from "./messages/uk/channels-and-triggers";
import { messages as sandboxBuilds } from "./messages/uk/sandbox-builds";
import { messages as externalWorker } from "./messages/uk/external-agent";
import { messages as agentCost } from "./messages/uk/agent-cost";
import { messages as sharedControls } from "./messages/uk/shared-controls";
import { messages as tracing } from "./messages/uk/tracing";
import { messages as healthFixers } from "./messages/uk/health-fixers";
import { messages as backgroundLimits } from "./messages/uk/background-limits";
import { messages as monitoringTimeline } from "./messages/uk/monitoring-timeline";
import { messages as agentStats } from "./messages/uk/agent-stats";
import { messages as orgHome } from "./messages/uk/org-home";
import { messages as runRequests } from "./messages/uk/run-requests";
import { messages as costs } from "./messages/uk/costs";
import { messages as evals } from "./messages/uk/evals";
import { messages as evalCases } from "./messages/uk/eval-cases";
import { messages as zh } from "./messages/zh-CN";
import { messages as es } from "./messages/es";
import { messages as de } from "./messages/de";
import { messages as fr } from "./messages/fr";
// Product-owned source messages are gettext-style IDs. Never pass user content.
import { messages as britishMessages } from "./messages/en-GB";
import { messages as catalog0 } from "./messages/uk/agents-01";
import { messages as catalog1 } from "./messages/uk/agents-02";
import { messages as catalog2 } from "./messages/uk/agents-03";
import { messages as catalog3 } from "./messages/uk/capabilities-01";
import { messages as catalog4 } from "./messages/uk/chat-01";
import { messages as catalog5 } from "./messages/uk/chat-02";
import { messages as catalog6 } from "./messages/uk/common-01";
import { messages as catalog7 } from "./messages/uk/common-02";
import { messages as catalog8 } from "./messages/uk/common-03";
import { messages as catalog9 } from "./messages/uk/common-04";
import { messages as catalog10 } from "./messages/uk/common-05";
import { messages as catalog11 } from "./messages/uk/common-06";
import { messages as catalog12 } from "./messages/uk/common-07";
import { messages as catalog13 } from "./messages/uk/common-08";
import { messages as catalog14 } from "./messages/uk/harnesses-01";
import { messages as catalog15 } from "./messages/uk/operations-01";
import { messages as catalog16 } from "./messages/uk/operations-02";
import { messages as catalog19 } from "./messages/uk/operations-03";
import { messages as catalog17 } from "./messages/uk/settings-01";
import { messages as catalog18 } from "./messages/uk/settings-02";

export const uiMessages: Readonly<Record<string, string>> = Object.assign(
  Object.create(null) as Record<string, string>,
  onboardingModels,
  modelDefaults,
  qualityMonitoring,
  applications,
  // First, so a translation another catalog already owns keeps its wording.
  toolApproval,
  sandboxBuilds,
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
  tracing,
  healthFixers,
  sharedControls,
  agentCost,
  externalWorker,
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

/** Product catalogs use null-prototype maps so hostile lookup keys fall back safely. */
function catalogsByLocale(
  catalogs: Record<Exclude<SupportedLocale, "en">, Readonly<Record<string, string>>>,
): Readonly<Record<string, Readonly<Record<string, string>>>> {
  return Object.assign(Object.create(null), catalogs);
}

export const uiMessagesByLocale: Readonly<Record<string, Readonly<Record<string, string>>>> =
  catalogsByLocale({
    uk: uiMessages,
    fr,
    de,
    es,
    "zh-CN": zh,
    "en-GB": Object.assign(Object.create(null), britishMessages),
  });
