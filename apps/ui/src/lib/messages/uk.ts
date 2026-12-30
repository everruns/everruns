import { messages as harnessRuntime } from "./uk/harness-runtime";
import { messages as agentSetup } from "./uk/agent-setup";
import { messages as agentCost } from "./uk/agent-cost";
import { messages as agentStats } from "./uk/agent-stats";
import { messages as catalog0 } from "./uk/agents-01";
import { messages as catalog1 } from "./uk/agents-02";
import { messages as catalog2 } from "./uk/agents-03";
import { messages as applications } from "./uk/applications";
import { messages as backgroundLimits } from "./uk/background-limits";
import { messages as catalog3 } from "./uk/capabilities-01";
import { messages as channelsAndTriggers } from "./uk/channels-and-triggers";
import { messages as catalog4 } from "./uk/chat-01";
import { messages as catalog5 } from "./uk/chat-02";
import { messages as chatLayout } from "./uk/chat-layout";
import { messages as catalog6 } from "./uk/common-01";
import { messages as catalog7 } from "./uk/common-02";
import { messages as catalog8 } from "./uk/common-03";
import { messages as catalog9 } from "./uk/common-04";
import { messages as catalog10 } from "./uk/common-05";
import { messages as catalog11 } from "./uk/common-06";
import { messages as catalog12 } from "./uk/common-07";
import { messages as catalog13 } from "./uk/common-08";
import { messages as costs } from "./uk/costs";
import { messages as discord } from "./uk/discord";
import { messages as email } from "./uk/email";
import { messages as evalCases } from "./uk/eval-cases";
import { messages as evals } from "./uk/evals";
import { messages as externalWorker } from "./uk/external-agent";
import { messages as extractions } from "./uk/extractions";
import { messages as catalog14 } from "./uk/harnesses-01";
import { messages as healthFixers } from "./uk/health-fixers";
import { messages as mcpApps } from "./uk/mcp-apps";
import { messages as modelDefaults } from "./uk/model-defaults";
import { messages as monitoringTimeline } from "./uk/monitoring-timeline";
import { messages as onboardingModels } from "./uk/onboarding-models";
import { messages as catalog15 } from "./uk/operations-01";
import { messages as catalog16 } from "./uk/operations-02";
import { messages as catalog19 } from "./uk/operations-03";
import { messages as orgHome } from "./uk/org-home";
import { messages as providerCredentials } from "./uk/provider-credentials";
import { messages as qualityMonitoring } from "./uk/quality-monitoring";
import { messages as rooms } from "./uk/rooms";
import { messages as runRequests } from "./uk/run-requests";
import { messages as sandboxBuilds } from "./uk/sandbox-builds";
import { messages as catalog17 } from "./uk/settings-01";
import { messages as catalog18 } from "./uk/settings-02";
import { messages as sharedControls } from "./uk/shared-controls";
import { messages as slackSocketMode } from "./uk/slack-socket-mode";
import { messages as toolApproval } from "./uk/tool-approval";
import { messages as tracing } from "./uk/tracing";
import { messages as chatCrash } from "./uk/chat-crash";

/** Product catalogs use null-prototype maps so hostile lookup keys fall back safely. */
import { messages as permissions } from "./uk/permissions";
import { messages as roles } from "./uk/roles";
import { messages as linking } from "./uk/linking";
import { messages as aiClients } from "./uk/ai-clients";
export const messages: Readonly<Record<string, string>> = Object.assign(
  Object.create(null) as Record<string, string>,
  {
    "Signing key created": "Ключ підпису створено",
    "Access approved": "Доступ схвалено",
    "Access revoked": "Доступ відкликано",
    "Grant signed": "Дозвіл підписано",
    "Tools discovered": "Інструменти виявлено",
    "Discovery failed": "Помилка виявлення",
    "Tool called": "Інструмент викликано",
    "Tool call failed": "Помилка виклику інструмента",
    "Access denied": "Доступ заборонено",
    "No matching activity": "Відповідних подій немає",
    "Register the issuer and JWKS with the partner before approving an agent.":
      "Зареєструйте видавця та JWKS у партнера перед схваленням агента.",
    "A new key can be created every five minutes. Previous public keys remain available for ten minutes.":
      "Новий ключ можна створювати кожні п’ять хвилин. Попередні відкриті ключі залишаються доступними десять хвилин.",
    Confirm: "Підтвердити",
    "MCP workload identity": "Ідентичність робочого навантаження MCP",
    "Rotate signing key": "Замінити ключ підпису",
    "Create signing key": "Створити ключ підпису",
    Issuer: "Видавець",
    Scopes: "Дозволи",
    "Approve agent access": "Схвалити доступ агента",
    "Anyone who can run this agent can use its approved tools. Review the revision before granting access.":
      "Усі, хто може запускати цього агента, можуть використовувати його схвалені інструменти. Перевірте версію перед наданням доступу.",
    "Resource URL": "URL ресурсу",
    "Authorization server": "Сервер авторизації",
    "Token endpoint": "Кінцева точка токенів",
    "Target account (optional)": "Цільовий обліковий запис (необов’язково)",
    "Scopes (space-separated)": "Дозволи через пробіл",
    "Tools (space-separated)": "Інструменти через пробіл",
    "Scheduled sessions only": "Лише заплановані сеанси",
    "Trigger ID (optional)": "ID тригера (необов’язково)",
    "Change failed. Check the revision, policy and key rotation interval.":
      "Зміни не збережено. Перевірте версію, політику й інтервал ротації ключів.",
    "Workload activity": "Активність робочого навантаження",
  },
  linking,
  aiClients,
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
  chatCrash,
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
  permissions,
  harnessRuntime,
);
