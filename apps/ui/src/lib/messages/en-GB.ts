import { messages as agentSetup } from "./en-GB/agent-setup";
import { messages as discord } from "./en-GB/discord";
import { messages as modelDefaults } from "./en-GB/model-defaults";
import { messages as onboardingModels } from "./en-GB/onboarding-models";
import { messages as applications } from "./en-GB/applications";
import { messages as email } from "./en-GB/email";
import { messages as qualityMonitoring } from "./en-GB/quality-monitoring";
import { messages as extractions } from "./en-GB/extractions";
// British English overrides; identifiers and authored values stay unchanged.
export const messages: Readonly<Record<string, string>> = {
  "Signing key created": "Signing key created",
  "Access approved": "Access approved",
  "Access revoked": "Access revoked",
  "Grant signed": "Grant signed",
  "Tools discovered": "Tools discovered",
  "Discovery failed": "Discovery failed",
  "Tool called": "Tool called",
  "Tool call failed": "Tool call failed",
  "Access denied": "Access denied",
  "No matching activity": "No matching activity",
  "Register the issuer and JWKS with the partner before approving an agent.":
    "Register the issuer and JWKS with the partner before approving an agent.",
  "A new key can be created every five minutes. Previous public keys remain available for ten minutes.":
    "A new key can be created every five minutes. Previous public keys remain available for ten minutes.",
  Confirm: "Confirm",
  Cancel: "Cancel",
  "MCP workload identity": "MCP workload identity",
  "Rotate signing key": "Rotate signing key",
  "Create signing key": "Create signing key",
  Issuer: "Issuer",
  Revoke: "Revoke",
  Tools: "Tools",
  Scopes: "Scopes",
  Details: "Details",
  "Approve agent access": "Approve agent access",
  "Anyone who can run this agent can use its approved tools. Review the revision before granting access.":
    "Anyone who can run this agent can use its approved tools. Review the revision before granting access.",
  Agent: "Agent",
  Revision: "Revision",
  "Resource URL": "Resource URL",
  "Authorization server": "Authorization server",
  "Token endpoint": "Token endpoint",
  "Target account (optional)": "Target account (optional)",
  "Scopes (space-separated)": "Scopes (space-separated)",
  "Tools (space-separated)": "Tools (space-separated)",
  "Scheduled sessions only": "Scheduled sessions only",
  "Trigger ID (optional)": "Trigger ID (optional)",
  "Change failed. Check the revision, policy and key rotation interval.":
    "Change failed. Check the revision, policy and key rotation interval.",
  "Workload activity": "Workload activity",
  Search: "Search",
  ...agentSetup,
  ...discord,
  ...onboardingModels,
  ...modelDefaults,
  "Tool definitions refreshed": "Tool definitions refreshed",
  "Tool declarations changed; no conversation messages were removed.":
    "Tool declarations changed; no conversation messages were removed.",
  ...applications,
  "Session details": "Session details",
  "Continue in chat": "Continue in chat",
  "Opening chat…": "Opening chat…",
  "Could not open Platform Chat. Try again.": "Could not open Platform Chat. Try again.",
  "Help me investigate this issue. Check its current state, explain the cause and suggest what to do next.":
    "Help me investigate this issue. Check its current state, explain the cause and suggest what to do next.",

  "Open alerts · {value0}": "Open alerts · {value0}",

  "1 alert needs": "1 alert needs",
  "{value0} alerts need": "{value0} alerts need",

  "Dismiss alert": "Dismiss alert",
  "Explain why this needs no action, for example expected work or a false alarm. Dismissal does not stop the agent or change its budget.":
    "Explain why this needs no action, for example expected work or a false alarm. Dismissal does not stop the agent or change its budget.",
  "Alert dismissed": "Alert dismissed",
  "Spend breakdown": "Spend breakdown",
  "Previous daily average": "Previous daily average",
  Increase: "Increase",
  "Compares recorded unattended usage over 24 hours with the daily average over the six days before, including days with no usage. Alerts above $5 and 3× that average.":
    "Compares recorded unattended usage over 24 hours with the daily average over the six days before, including days with no usage. Alerts above $5 and 3× that average.",
  "Usage window": "Usage window",
  "An increase can be expected work; it does not mean the agent failed. Review the sessions and triggers before changing its budget.":
    "An increase can be expected work; it does not mean the agent failed. Review the sessions and triggers before changing its budget.",
  "Top sessions by unattended spend": "Top sessions by unattended spend",
  "Session {value0}": "Session {value0}",
  "Agent sessions": "Agent sessions",
  "Usage policies": "Usage policies",
  "Review alerts, understand their impact, and choose what to do next.":
    "Review alerts, understand their impact, and choose what to do next.",
  "Back to issues": "Back to issues",
  "Select an issue to see its details and actions.":
    "Select an issue to see its details and actions.",
  "{from}–{to} of {total}": "{from}–{to} of {total}",
  "{value0}× the daily average": "{value0}× the daily average",
  "Session breakdown is unavailable. Check again to refresh this alert.":
    "Session breakdown is unavailable. Check again to refresh this alert.",

  ...email,
  Team: "Team",
  Recoverable: "Recoverable",
  "Instance unavailable": "Instance unavailable",
  "The provider instance is unavailable. Check diagnostics for recovery options.":
    "The provider instance is unavailable. Check diagnostics for recovery options.",
  "The provider instance is gone. A saved workspace checkpoint is available; the next sandbox tool call attempts recovery.":
    "The provider instance is gone. A saved workspace checkpoint is available; the next sandbox tool call attempts recovery.",
  ...qualityMonitoring,
  Context: "Context",
  "Effective compaction policy": "Effective compaction policy",
  "Working history budget": "Working history budget",
  "Last model context": "Last model context",
  "Saved checkpoint": "Saved checkpoint",
  "History retrieval": "History retrieval",
  "Model window": "Model window",
  "Last recorded request; the next request may differ.":
    "Last recorded request; the next request may differ.",
  "No recent model context measurement.": "No recent model context measurement.",
  "Checkpoint storage is unavailable.": "Checkpoint storage is unavailable.",
  "Checkpoint storage has not been reported by this host.":
    "Checkpoint storage has not been reported by this host.",
  "No checkpoint has been saved yet.": "No checkpoint has been saved yet.",
  "Original session history is retained. Provider-native checkpoint contents stay private.":
    "Original session history is retained. Provider-native checkpoint contents stay private.",
  "Last compaction": "Last compaction",
  "History through event {sequence}": "History through event {sequence}",
  "Effective policy and saved context, without changing the conversation.":
    "Effective policy and saved context, without changing the conversation.",
  "Could not load context details.": "Could not load context details.",
  "Keeps recent work in context and older history retrievable. Summary calls may add cost.":
    "Keeps recent work in context and older history retrievable. Summary calls may add cost.",
  "Estimated tokens; separate from the model's maximum window.":
    "Estimated tokens; separate from the model's maximum window.",
  "Use at least 4,096 tokens.": "Use at least 4,096 tokens.",
  "Native trigger (% of model window)": "Native trigger (% of model window)",
  "Summary model": "Summary model",
  "Same as conversation model": "Same as conversation model",
  "Use a model name supported by the current provider.":
    "Use a model name supported by the current provider.",
  "Summary instructions": "Summary instructions",
  "Compacting context…": "Compacting context…",
  "Compaction failed. Previous history was retained.":
    "Compaction failed. Previous history was retained.",
  "No smaller context was installed.": "No smaller context was installed.",
  "Checkpoint saved": "Checkpoint saved",
  "Request reduction": "Request reduction",
  "Provider-native": "Provider-native",
  "Portable summary": "Portable summary",
  "Observation masking": "Observation masking",
  "Context reduction": "Context reduction",
  "History trimming": "History trimming",
  "estimated tokens": "estimated tokens",
  tokens: "tokens",
  ...extractions,
  "Private approval cards": "Private approval cards",
  "Show approval cards only to the requester. If a card disappears, answer the pending request in Everruns. Agent replies remain visible in the conversation.":
    "Show approval cards only to the requester. If a card disappears, answer the pending request in Everruns. Agent replies remain visible in the conversation.",

  "MCP tools not loaded: catalog preset is disabled. Ask an admin to enable it.":
    "MCP tools not loaded: catalog preset is disabled. Ask an admin to enable it.",
  "MCP tools not loaded: catalog preset is unavailable. Choose an active preset.":
    "MCP tools not loaded: catalog preset is unavailable. Choose an active preset.",
  "Discovery state at the last turn": "Discovery state at the last turn",
  "Discovery pending": "Discovery pending",
  "Tools need sign-in": "Tools need sign-in",
  "Tool discovery failed": "Tool discovery failed",
  "Via MCP: {name} (self-declared)": "Via MCP: {name} (self-declared)",
  "Client ID": "Client ID",
  "Grant ID": "Grant ID",
  "Session created via MCP": "Session created via MCP",
  "Sent via MCP": "Sent via MCP",

  "The model declined this request.": "The model declined this request.",
  "Model declined request": "Model declined request",
  "Open in Everruns": "Open in Everruns",
  Expand: "Expand",
  "Loading page": "Loading page",
  "Changes affect only this estimate.": "Changes affect only this estimate.",
  "This content could not be displayed.": "This content could not be displayed.",
  "The message could not be sent.": "The message could not be sent.",
  Discard: "Discard",
  "Recovery storage is unavailable. Keep this tab open and copy unsent text before leaving.":
    "Recovery storage is unavailable. Keep this tab open and copy unsent text before leaving.",
  "A platform administrator must enable this before the organization can add hosts.":
    "A platform administrator must enable this before the organisation can add hosts.",
  "Add a server from the organization's MCP catalog to the person's own list: give `catalog` with its catalog name. With `scope: \"chat\"` it joins only this conversation instead. The agent's configured tool approval policy applies. It is usable from their next message; offer connect_mcp_server if it needs a sign-in.":
    "Add a server from the organisation's MCP catalog to the person's own list: give `catalog` with its catalog name. With `scope: \"chat\"` it joins only this conversation instead. The agent's configured tool approval policy applies. It is usable from their next message; offer connect_mcp_server if it needs a sign-in.",
  "Add a server from your organization's catalog or by URL, or connect one from a chat.":
    "Add a server from your organisation's catalog or by URL, or connect one from a chat.",
  "Add an MCP server to the person's own list: give `catalog` with the name of a server in the organization's MCP catalog, or `name` and an HTTPS `url`. With `scope: \"chat\"` it joins only this conversation instead. The agent's configured tool approval policy applies. It is usable from their next message; offer connect_mcp_server if it needs a sign-in.":
    "Add an MCP server to the person's own list: give `catalog` with the name of a server in the organisation's MCP catalog, or `name` and an HTTPS `url`. With `scope: \"chat\"` it joins only this conversation instead. The agent's configured tool approval policy applies. It is usable from their next message; offer connect_mcp_server if it needs a sign-in.",
  "Add an organization preset or a custom HTTP server.":
    "Add an organisation preset or a custom HTTP server.",
  "Add an organization search account": "Add an organisation search account",
  "Add to favorites": "Add to favourites",
  "Advisory only. Analyze runs a deeper AI review and may take about 30 seconds.":
    "Advisory only. Analyse runs a deeper AI review and may take about 30 seconds.",
  "Agent is the solid anchor. Icons inherit color from their surface; official integration logos and conventional action glyphs retain their identity.":
    "Agent is the solid anchor. Icons inherit colour from their surface; official integration logos and conventional action glyphs retain their identity.",
  "All organizations": "All organisations",
  "All organizations you are a member of.": "All organisations you are a member of.",
  "All organizations · platform-only monitoring": "All organisations · platform-only monitoring",
  "All service agents in this organization": "All service agents in this organisation",
  "You need permission to view sessions in this organization.":
    "You need permission to view sessions in this organisation.",
  "An organization search account. Searches bill its key.":
    "An organisation search account. Searches bill its key.",
  Analyze: "Analyse",
  "Analyzing…": "Analysing…",
  "Another organization…": "Another organisation…",
  "Apps like Claude, ChatGPT and Cursor that you approved to use Everruns MCP as you, in every organization you belong to.":
    "Apps like Claude, ChatGPT and Cursor that you approved to use Everruns MCP as you, in every organisation you belong to.",
  "Ask an organization admin for access. MCP servers you add for yourself live in Settings, MCP servers.":
    "Ask an organisation admin for access. MCP servers you add for yourself live in Settings, MCP servers.",
  "Ask an organization administrator to connect a workspace in":
    "Ask an organisation administrator to connect a workspace in",
  "Attach an organization preset or enter a custom HTTP endpoint.":
    "Attach an organisation preset or enter a custom HTTP endpoint.",
  "Authorization: Bearer": "Authorisation: Bearer",
  Authorize: "Authorise",
  "Authorize in your browser to set up a key automatically, with no copy & paste. Or enter credentials manually below.":
    "Authorise in your browser to set up a key automatically, with no copy & paste. Or enter credentials manually below.",
  "Authorize the agent": "Authorise the agent",
  "Authorized service runs can act with this credential, including unattended runs. This grants use, not permission to manage or share it further. Responses may be visible to participants in those sessions.":
    "Authorised service runs can act with this credential, including unattended runs. This grants use, not permission to manage or share it further. Responses may be visible to participants in those sessions.",
  "Available only to the authorized acting identity in this session.":
    "Available only to the authorised acting identity in this session.",
  "Available to authorized runs of this agent, including scheduled work.":
    "Available to authorised runs of this agent, including scheduled work.",
  "Bearer authorization": "Bearer authorisation",
  Behavior: "Behaviour",
  "Choose the organization model for Everruns Chat":
    "Choose the organisation model for Everruns Chat",
  "Comments and reviews appear under the agent's own name. You create the App in your personal GitHub account or in a GitHub organization, and it can only work on that account's repositories.":
    "Comments and reviews appear under the agent's own name. You create the App in your personal GitHub account or in a GitHub organisation, and it can only work on that account's repositories.",
  "Consolidate completed experience into explicitly authorized Memory files in the background.":
    "Consolidate completed experience into explicitly authorised Memory files in the background.",
  "Controls the sandbox provider, auto-start behavior, and how long the sandbox may sit idle before pausing.":
    "Controls the sandbox provider, auto-start behaviour, and how long the sandbox may sit idle before pausing.",
  "Conversation behavior": "Conversation behaviour",
  "Copy, export, edit, analyze, disable, and discard stay neutral.":
    "Copy, export, edit, analyse, disable, and discard stay neutral.",
  "Create Organization": "Create Organisation",
  "Create an organization to start managing shared resources.":
    "Create an organisation to start managing shared resources.",
  "Create organization": "Create organisation",
  "Credentials for this service virtual user’s authorized runs.":
    "Credentials for this service virtual user’s authorised runs.",
  "Discover and execute the authorized Everruns command catalog.":
    "Discover and execute the authorised Everruns command catalog.",
  "Discover approved MCP servers in the current organization's catalog before adding one. Returns exact catalog names, endpoint URLs without credentials, descriptions and auth modes. Pass the chosen name to add_user_mcp_server's catalog argument; do not guess it from the provider name. Continue with next_cursor until null, even after an empty page. This does not add servers, contact them or start OAuth.":
    "Discover approved MCP servers in the current organisation's catalog before adding one. Returns exact catalog names, endpoint URLs without credentials, descriptions and auth modes. Pass the chosen name to add_user_mcp_server's catalog argument; do not guess it from the provider name. Continue with next_cursor until null, even after an empty page. This does not add servers, contact them or start OAuth.",
  "Domain components inherit Slate behavior through shared primitives.":
    "Domain components inherit Slate behaviour through shared primitives.",
  "Dropdown selector for LLM models with favorites shown first":
    "Dropdown selector for LLM models with favourites shown first",
  "Export one from another organization:": "Export one from another organisation:",
  "Failed to create organization:": "Failed to create organisation:",
  "Failed to load organization": "Failed to load organisation",
  Favorites: "Favourites",
  "GitHub organization": "GitHub organisation",
  "Hosts this organization's agents, MCP servers and integrations may send data to, in addition to the deployment's allowlist.":
    "Hosts this organisation's agents, MCP servers and integrations may send data to, in addition to the deployment's allowlist.",
  "LLM Model selection component with favorite models support":
    "LLM Model selection component with favourite models support",
  "List view of all models with toggle buttons to add/remove favorites":
    "List view of all models with toggle buttons to add/remove favourites",
  Localization: "Localisation",
  "Localized display names and descriptions.": "Localised display names and descriptions.",
  "MCP server presets your organization registers once, with their transport and authentication, so agents and people can add them by name.":
    "MCP server presets your organisation registers once, with their transport and authentication, so agents and people can add them by name.",
  "Manage organization defaults and memberships": "Manage organisation defaults and memberships",
  "Manage organization provider accounts": "Manage organisation provider accounts",
  "Manage your organization, team and preferences.":
    "Manage your organisation, team and preferences.",
  "Monitor agent behavior and quality over time.": "Monitor agent behaviour and quality over time.",
  "No Slack workspace is connected yet. Ask an organization administrator to connect one here.":
    "No Slack workspace is connected yet. Ask an organisation administrator to connect one here.",
  "No members have been added to this organization yet.":
    "No members have been added to this organisation yet.",
  "No organization provider accounts": "No organisation provider accounts",
  "No organizations": "No organisations",
  "No providers are connected yet. Ask an organization admin to connect one.":
    "No providers are connected yet. Ask an organisation admin to connect one.",
  "Nothing to create. Comments appear under the Everruns App's name, shared with every agent that uses it. It works only on GitHub accounts an admin of your organization already connected:":
    "Nothing to create. Comments appear under the Everruns App's name, shared with every agent that uses it. It works only on GitHub accounts an admin of your organisation already connected:",
  "Only organization admins change defaults.": "Only organisation admins change defaults.",
  "Only organization admins change web search defaults.":
    "Only organisation admins change web search defaults.",
  "Only organization admins connect, rotate or delete providers. You can see what is connected and which models it serves.":
    "Only organisation admins connect, rotate or delete providers. You can see what is connected and which models it serves.",
  "Only organization owners and admins can change feature settings.":
    "Only organisation owners and admins can change feature settings.",
  "Only organization owners and admins can change these settings. You have read-only access as a member.":
    "Only organisation owners and admins can change these settings. You have read-only access as a member.",
  "Only organization owners and admins can change this setting.":
    "Only organisation owners and admins can change this setting.",
  Organization: "Organisation",
  "Organization GitHub connection": "Organisation GitHub connection",
  "Organization ID": "Organisation ID",
  "Organization account": "Organisation account",
  "Organization default": "Organisation default",
  "Organization default · {value0}": "Organisation default · {value0}",
  "Organization defaults, members, and your personal preferences.":
    "Organisation defaults, members, and your personal preferences.",
  "Organization execution": "Organisation execution",
  "Organization members": "Organisation members",
  "Organization name": "Organisation name",
  "Organization not found": "Organisation not found",
  "Organization settings": "Organisation settings",
  "Organization setup": "Organisation setup",
  "Organization small model (or session)": "Organisation small model (or session)",
  Organizations: "Organisations",
  "Pending organization and integration issues, and the actions that restore them. Reading or snoozing a notification does not resolve an issue.":
    "Pending organisation and integration issues, and the actions that restore them. Reading or snoozing a notification does not resolve an issue.",
  "Personal access tokens are tied to your user account (not an organization) and reach every organization available to your account. A full-access token can do anything you can; a read-only token can still read everything you can. Treat both like passwords — do not share or commit them to source control.":
    "Personal access tokens are tied to your user account (not an organisation) and reach every organisation available to your account. A full-access token can do anything you can; a read-only token can still read everything you can. Treat both like passwords — do not share or commit them to source control.",
  "Personal access tokens are tied to your user account, not to an organization. The token inherits access to every organization and resource available to your account, limited by the access you choose below.":
    "Personal access tokens are tied to your user account, not to an organization. The token inherits access to every organisation and resource available to your account, limited by the access you choose below.",
  "Primary color": "Primary colour",
  "Production combo variant: fast 0.7s wave bars with brand navy-to-gold color ramp. Toggle dark mode to compare both themes.":
    "Production combo variant: fast 0.7s wave bars with brand navy-to-gold colour ramp. Toggle dark mode to compare both themes.",
  "Remove from favorites": "Remove from favourites",
  "Search names, roles, animals, colors…": "Search names, roles, animals, colours…",
  "Search pages, resources, organizations": "Search pages, resources, organisations",
  "Search the web with one web_search tool. Choose the search provider per agent (organization default, Automatic, model provider search, a search account such as Brave Search, Parallel or Cloudflare Web Search, or free search); free search answers when the chosen provider cannot. Results carry titles, links, sites, dates and snippets so the agent can cite them.":
    "Search the web with one web_search tool. Choose the search provider per agent (organisation default, Automatic, model provider search, a search account such as Brave Search, Parallel or Cloudflare Web Search, or free search); free search answers when the chosen provider cannot. Results carry titles, links, sites, dates and snippets so the agent can cite them.",
  "Select Organization": "Select Organisation",
  "Selected organization only · adoption feature": "Selected organisation only · adoption feature",
  "Send as Authorization: Bearer <token> or X-Everruns-Webhook-Token.":
    "Send as Authorisation: Bearer <token> or X-Everruns-Webhook-Token.",
  "Slack stopped accepting the saved credential. Reconnect once for the organization, then add agents with one click.":
    "Slack stopped accepting the saved credential. Reconnect once for the organisation, then add agents with one click.",
  "The blue color of the sky is caused by": "The blue colour of the sky is caused by",
  "The model's provider runs these searches itself: {value0}{value1}, on that provider's account (or on your Everruns balance for the Everruns LLM provider). They do not pass through this organization's network allowlist. Turn off to keep every search on your own network path.":
    "The model's provider runs these searches itself: {value0}{value1}, on that provider's account (or on your Everruns balance for the Everruns LLM provider). They do not pass through this organisation's network allowlist. Turn off to keep every search on your own network path.",
  "The organization also blocks": "The organisation also blocks",
  "The organization search account, when the provider is a search account.":
    "The organisation search account, when the provider is a search account.",
  "This agent may have been deleted, moved to another organization, or the URL may be wrong.":
    "This agent may have been deleted, moved to another organisation, or the URL may be wrong.",
  "This capability may have been deleted, moved to another organization, or the URL may be wrong.":
    "This capability may have been deleted, moved to another organisation, or the URL may be wrong.",
  "This eval may have been deleted, moved to another organization, or the URL may be wrong.":
    "This eval may have been deleted, moved to another organisation, or the URL may be wrong.",
  "This eval run may have been deleted, moved to another organization, or the URL may be wrong.":
    "This eval run may have been deleted, moved to another organisation, or the URL may be wrong.",
  "This harness may have been deleted, moved to another organization, or the URL may be wrong.":
    "This harness may have been deleted, moved to another organisation, or the URL may be wrong.",
  "This observer may have been deleted, moved to another organization, or the URL may be wrong.":
    "This observer may have been deleted, moved to another organisation, or the URL may be wrong.",
  "This organization has no": "This organisation has no",
  "This organization has open outbound access: its agents can reach any public host except the deployment's deny list, so the list below is not needed.":
    "This organisation has open outbound access: its agents can reach any public host except the deployment's deny list, so the list below is not needed.",
  "This organization's decision model": "This organisation's decision model",
  "This provider may have been deleted, moved to another organization, or the URL may be wrong.":
    "This provider may have been deleted, moved to another organisation, or the URL may be wrong.",
  "This session may have been deleted, moved to another organization, or the URL may be wrong.":
    "This session may have been deleted, moved to another organisation, or the URL may be wrong.",
  "This skill may have been deleted, moved to another organization, or the URL may be wrong.":
    "This skill may have been deleted, moved to another organisation, or the URL may be wrong.",
  "This thread may have been deleted, moved to another organization, or the URL may be wrong.":
    "This thread may have been deleted, moved to another organisation, or the URL may be wrong.",
  "This virtual user may have been deleted, moved to another organization, or the URL may be wrong.":
    "This virtual user may have been deleted, moved to another organisation, or the URL may be wrong.",
  "Triggered runs have no user account; they use the organization account.":
    "Triggered runs have no user account; they use the organisation account.",
  "Unable to load Knowledge. Check your organization permissions.":
    "Unable to load Knowledge. Check your organisation permissions.",
  "Unset follows the organization default.": "Unset follows the organisation default.",
  "Use a saved decision model and its provider account. Unset uses the organization decision default, or the legacy TypeSafe connection.":
    "Use a saved decision model and its provider account. Unset uses the organisation decision default, or the legacy TypeSafe connection.",
  "Use requires an explicit organization access grant.":
    "Use requires an explicit organisation access grant.",
  "Use your organization's Turbopuffer account. The key is stored as a write-only organization credential. Embedding costs use the collection's separate model provider.":
    "Use your organisation's Turbopuffer account. The key is stored as a write-only organisation credential. Embedding costs use the collection's separate model provider.",
  "Verified with constant-time comparison; sent as Authorization: Bearer <token> or X-Everruns-FCP-Token. Never echoed in responses.":
    "Verified with constant-time comparison; sent as Authorisation: Bearer <token> or X-Everruns-FCP-Token. Never echoed in responses.",
  "Voice calls need an OpenAI provider in this organization. Call the agent with the button below, the microphone in its chat, or the API with an organization API key. The agent writes every answer; the speech model only listens and speaks.":
    "Voice calls need an OpenAI provider in this organization. Call the agent with the button below, the microphone in its chat, or the API with an organisation API key. The agent writes every answer; the speech model only listens and speaks.",
  "Which system model answers a model-backed check (type=llm_judge or moderation). utility_llm prompts the utility model for a verdict, one request per check. jev asks TypeSafe's Jev model a typed question and gets a calibrated probability back; every jev check on a stage rides a single request, and `threshold` decides the verdict. jev requires UTILITY_TYPESAFE_API_KEY on the deployment, or an organization that answers system decisions with its own decision model; without either the check is skipped. Both fail open.":
    "Which system model answers a model-backed check (type=llm_judge or moderation). utility_llm prompts the utility model for a verdict, one request per check. jev asks TypeSafe's Jev model a typed question and gets a calibrated probability back; every jev check on a stage rides a single request, and `threshold` decides the verdict. jev requires UTILITY_TYPESAFE_API_KEY on the deployment, or an organisation that answers system decisions with its own decision model; without either the check is skipped. Both fail open.",
  "With manage on, let the agent add a server by URL instead of only from the organization's MCP catalog.":
    "With manage on, let the agent add a server by URL instead of only from the organisation's MCP catalog.",
  "Your name, locale, and timezone in this organization":
    "Your name, locale, and timezone in this organisation",
  "Your previous connections need an organization. Switch organizations above to choose another destination.":
    "Your previous connections need an organization. Switch organisations above to choose another destination.",
  "generic: one generic localized message; standard: stable error code + fields; detailed: standard plus the underlying provider error text.":
    "generic: one generic localised message; standard: stable error code + fields; detailed: standard plus the underlying provider error text.",
  organizations: "organisations",
  "this organization": "this organisation",
  "your organization": "your organisation",
  "Organization defaults": "Organisation defaults",
  "Agents inherit these destinations unless they customize routing. Personal Chat is excluded.":
    "Agents inherit these destinations unless they customise routing. Personal Chat is excluded.",
  "Organization health": "Organisation health",
  "Organization admins manage trace exports.": "Organisation admins manage trace exports.",
  "Use organization defaults": "Use organisation defaults",
  "Add to organization defaults": "Add to organisation defaults",
  "Manage organization destinations": "Manage organisation destinations",
  "Retry window expired. Review this conversation before sending again.":
    "Retry window expired. Review this conversation before sending again.",
  "Select and save a named Organization provider account before building.":
    "Select and save a named Organisation provider account before building.",
  "Organization users": "Organisation users",
  "Members of this organization can sign in.": "Members of this organisation can sign in.",
  "Organization default image model": "Organisation default image model",
  Customize: "Customise",
  Personalization: "Personalisation",
  "Configure the default layout and personalization for this agent’s view.":
    "Configure the default layout and personalisation for this agent’s view.",
  "Use A2UI 1.0 operations for a single surface with the standard catalog.":
    "Use A2UI 1.0 operations for a single surface with the standard catalogue.",
};
