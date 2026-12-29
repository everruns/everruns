import { messages as harnessRuntime } from "./es/harness-runtime";
import { messages as agentSetup } from "./es/agent-setup";
import { messages as discord } from "./es/discord";
import { messages as modelDefaults } from "./es/model-defaults";
import { messages as onboardingModels } from "./es/onboarding-models";
import { messages as applications } from "./es/applications";
import { messages as email } from "./es/email";
import { messages as qualityMonitoring } from "./es/quality-monitoring";
import { messages as mcpApps } from "./es/mcp-apps";
import { messages as extractions } from "./es/extractions";
import { messages as rooms } from "./es/rooms";
import { messages as toolApproval } from "./es/tool-approval";
import { messages as chatLayout } from "./es/chat-layout";
import { messages as slackSocketMode } from "./es/slack-socket-mode";
import { messages as providerCredentials } from "./es/provider-credentials";
import { messages as channelsAndTriggers } from "./es/channels-and-triggers";
import { messages as sandboxBuilds } from "./es/sandbox-builds";
import { messages as agentCost } from "./es/agent-cost";
import { messages as sharedControls } from "./es/shared-controls";
import { messages as tracing } from "./es/tracing";
import { messages as chatCrash } from "./es/chat-crash";
import { messages as healthFixers } from "./es/health-fixers";
import { messages as backgroundLimits } from "./es/background-limits";
import { messages as monitoringTimeline } from "./es/monitoring-timeline";
import { messages as agentStats } from "./es/agent-stats";
import { messages as orgHome } from "./es/org-home";
import { messages as runRequests } from "./es/run-requests";
import { messages as costs } from "./es/costs";
import { messages as evals } from "./es/evals";
import { messages as evalCases } from "./es/eval-cases";
import { messages as catalog0 } from "./es/agents-01";
import { messages as catalog1 } from "./es/agents-02";
import { messages as catalog2 } from "./es/agents-03";
import { messages as catalog3 } from "./es/capabilities-01";
import { messages as catalog4 } from "./es/chat-01";
import { messages as catalog5 } from "./es/chat-02";
import { messages as catalog6 } from "./es/common-01";
import { messages as catalog7 } from "./es/common-02";
import { messages as catalog8 } from "./es/common-03";
import { messages as catalog9 } from "./es/common-04";
import { messages as catalog10 } from "./es/common-05";
import { messages as catalog11 } from "./es/common-06";
import { messages as catalog12 } from "./es/common-07";
import { messages as catalog13 } from "./es/common-08";
import { messages as catalog14 } from "./es/harnesses-01";
import { messages as catalog15 } from "./es/operations-01";
import { messages as catalog16 } from "./es/operations-02";
import { messages as catalog17 } from "./es/operations-03";
import { messages as catalog18 } from "./es/settings-01";
import { messages as catalog19 } from "./es/settings-02";
import { messages as catalog20 } from "./es/semantic";
import { messages as externalWorker } from "./es/external-agent";
import { messages as permissions } from "./es/permissions";
import { messages as roles } from "./es/roles";
import { messages as linking } from "./es/linking";
import { messages as aiClients } from "./es/ai-clients";
export const messages: Readonly<Record<string, string>> = Object.assign(
  Object.create(null),
  {
    "Signing key created": "Clave de firma creada",
    "Access approved": "Acceso aprobado",
    "Access revoked": "Acceso revocado",
    "Grant signed": "Autorización firmada",
    "Tools discovered": "Herramientas detectadas",
    "Discovery failed": "Error de detección",
    "Tool called": "Herramienta invocada",
    "Tool call failed": "Error al invocar la herramienta",
    "Access denied": "Acceso denegado",
    "No matching activity": "No hay actividad coincidente",
    "Register the issuer and JWKS with the partner before approving an agent.":
      "Registra el emisor y el JWKS con el proveedor antes de aprobar un agente.",
    "A new key can be created every five minutes. Previous public keys remain available for ten minutes.":
      "Puedes crear una clave cada cinco minutos. Las claves públicas anteriores siguen disponibles durante diez minutos.",
    Confirm: "Confirmar",
    "MCP workload identity": "Identidad de carga de trabajo MCP",
    "Rotate signing key": "Rotar clave de firma",
    "Create signing key": "Crear clave de firma",
    Issuer: "Emisor",
    Scopes: "Permisos",
    "Approve agent access": "Aprobar acceso del agente",
    "Anyone who can run this agent can use its approved tools. Review the revision before granting access.":
      "Quien ejecute este agente podrá usar sus herramientas aprobadas. Revisa la versión antes de conceder acceso.",
    "Resource URL": "URL del recurso",
    "Authorization server": "Servidor de autorización",
    "Token endpoint": "Endpoint de tokens",
    "Target account (optional)": "Cuenta de destino (opcional)",
    "Scopes (space-separated)": "Permisos separados por espacios",
    "Tools (space-separated)": "Herramientas separadas por espacios",
    "Scheduled sessions only": "Solo sesiones programadas",
    "Trigger ID (optional)": "ID del activador (opcional)",
    "Change failed. Check the revision, policy and key rotation interval.":
      "Error al guardar. Comprueba la revisión, la política y el intervalo de rotación de claves.",
    "Workload activity": "Actividad de la carga de trabajo",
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
