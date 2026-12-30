import { messages as harnessRuntime } from "./de/harness-runtime";
import { messages as agentSetup } from "./de/agent-setup";
import { messages as discord } from "./de/discord";
import { messages as modelDefaults } from "./de/model-defaults";
import { messages as onboardingModels } from "./de/onboarding-models";
import { messages as applications } from "./de/applications";
import { messages as email } from "./de/email";
import { messages as qualityMonitoring } from "./de/quality-monitoring";
import { messages as mcpApps } from "./de/mcp-apps";
import { messages as extractions } from "./de/extractions";
import { messages as rooms } from "./de/rooms";
import { messages as toolApproval } from "./de/tool-approval";
import { messages as chatLayout } from "./de/chat-layout";
import { messages as slackSocketMode } from "./de/slack-socket-mode";
import { messages as providerCredentials } from "./de/provider-credentials";
import { messages as channelsAndTriggers } from "./de/channels-and-triggers";
import { messages as sandboxBuilds } from "./de/sandbox-builds";
import { messages as agentCost } from "./de/agent-cost";
import { messages as sharedControls } from "./de/shared-controls";
import { messages as tracing } from "./de/tracing";
import { messages as chatCrash } from "./de/chat-crash";
import { messages as healthFixers } from "./de/health-fixers";
import { messages as backgroundLimits } from "./de/background-limits";
import { messages as monitoringTimeline } from "./de/monitoring-timeline";
import { messages as agentStats } from "./de/agent-stats";
import { messages as orgHome } from "./de/org-home";
import { messages as runRequests } from "./de/run-requests";
import { messages as costs } from "./de/costs";
import { messages as evals } from "./de/evals";
import { messages as evalCases } from "./de/eval-cases";
import { messages as catalog0 } from "./de/agents-01";
import { messages as catalog1 } from "./de/agents-02";
import { messages as catalog2 } from "./de/agents-03";
import { messages as catalog3 } from "./de/capabilities-01";
import { messages as catalog4 } from "./de/chat-01";
import { messages as catalog5 } from "./de/chat-02";
import { messages as catalog6 } from "./de/common-01";
import { messages as catalog7 } from "./de/common-02";
import { messages as catalog8 } from "./de/common-03";
import { messages as catalog9 } from "./de/common-04";
import { messages as catalog10 } from "./de/common-05";
import { messages as catalog11 } from "./de/common-06";
import { messages as catalog12 } from "./de/common-07";
import { messages as catalog13 } from "./de/common-08";
import { messages as catalog14 } from "./de/harnesses-01";
import { messages as catalog15 } from "./de/operations-01";
import { messages as catalog16 } from "./de/operations-02";
import { messages as catalog17 } from "./de/operations-03";
import { messages as catalog18 } from "./de/settings-01";
import { messages as catalog19 } from "./de/settings-02";
import { messages as catalog20 } from "./de/semantic";
import { messages as externalWorker } from "./de/external-agent";
import { messages as permissions } from "./de/permissions";
import { messages as roles } from "./de/roles";
import { messages as linking } from "./de/linking";
import { messages as aiClients } from "./de/ai-clients";
export const messages: Readonly<Record<string, string>> = Object.assign(
  Object.create(null),
  {
    "Signing key created": "Signaturschlüssel erstellt",
    "Access approved": "Zugriff genehmigt",
    "Access revoked": "Zugriff widerrufen",
    "Grant signed": "Berechtigung signiert",
    "Tools discovered": "Werkzeuge gefunden",
    "Discovery failed": "Erkennung fehlgeschlagen",
    "Tool called": "Werkzeug aufgerufen",
    "Tool call failed": "Werkzeugaufruf fehlgeschlagen",
    "Access denied": "Zugriff verweigert",
    "No matching activity": "Keine passende Aktivität",
    "Register the issuer and JWKS with the partner before approving an agent.":
      "Registrieren Sie Aussteller und JWKS beim Partner, bevor Sie einen Agenten freigeben.",
    "A new key can be created every five minutes. Previous public keys remain available for ten minutes.":
      "Alle fünf Minuten kann ein neuer Schlüssel erstellt werden. Bisherige öffentliche Schlüssel bleiben zehn Minuten verfügbar.",
    Confirm: "Bestätigen",
    "MCP workload identity": "MCP-Workload-Identität",
    "Rotate signing key": "Signaturschlüssel wechseln",
    "Create signing key": "Signaturschlüssel erstellen",
    Issuer: "Aussteller",
    Scopes: "Berechtigungen",
    "Approve agent access": "Agentenzugriff genehmigen",
    "Anyone who can run this agent can use its approved tools. Review the revision before granting access.":
      "Alle, die diesen Agenten ausführen können, haben Zugriff auf seine genehmigten Werkzeuge. Prüfen Sie die Version vor der Freigabe.",
    "Resource URL": "Ressourcen-URL",
    "Authorization server": "Autorisierungsserver",
    "Token endpoint": "Token-Endpunkt",
    "Target account (optional)": "Zielkonto (optional)",
    "Scopes (space-separated)": "Berechtigungen (durch Leerzeichen getrennt)",
    "Tools (space-separated)": "Werkzeuge (durch Leerzeichen getrennt)",
    "Scheduled sessions only": "Nur geplante Sitzungen",
    "Trigger ID (optional)": "Auslöser-ID (optional)",
    "Change failed. Check the revision, policy and key rotation interval.":
      "Änderung fehlgeschlagen. Prüfen Sie Version, Richtlinie und Schlüsselwechselintervall.",
    "Workload activity": "Workload-Aktivität",
  },
  linking,
  aiClients,
  permissions,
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
  harnessRuntime,
);
