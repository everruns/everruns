// AI clients: My AI clients (Manage) and the organization's AI clients page.
export const messages: Readonly<Record<string, string>> = {
  "My AI clients": "Mis clientes de IA",
  "Apps like Claude, ChatGPT and Cursor that you approved to use Everruns MCP as you. Choose what each may do and in which organizations.":
    "Aplicaciones como Claude, ChatGPT y Cursor que aprobaste para usar Everruns MCP en tu nombre. Elige qué puede hacer cada una y en qué organizaciones.",
  "Changes apply within a minute. Narrowing never needs a new approval.":
    "Los cambios se aplican en un minuto. Restringir el acceso nunca requiere una nueva aprobación.",
  "All my organizations": "Todas mis organizaciones",
  "The client could not be updated:": "No se pudo actualizar el cliente:",
  "Read and change data, run agents, send messages.":
    "Leer y cambiar datos, ejecutar agentes, enviar mensajes.",
  "Read agents, sessions, files and history.": "Leer agentes, sesiones, archivos e historial.",
  "{count} organizations": "{count} organizaciones",
  "Blocked in {org}": "Bloqueado en {org}",
  "External AI clients (Claude, ChatGPT, Cursor, ...) that members of {org} approved to act as them here, and which clients this organization accepts.":
    "Clientes de IA externos (Claude, ChatGPT, Cursor, ...) que los miembros de {org} aprobaron para actuar en su nombre aquí, y qué clientes acepta esta organización.",
  "Which clients may act in this organization": "Qué clientes pueden actuar en esta organización",
  "Applies to every member. A client that is not allowed stops working here within a minute; it keeps working in the member's other organizations.":
    "Se aplica a todos los miembros. Un cliente no permitido deja de funcionar aquí en un minuto; sigue funcionando en las demás organizaciones del miembro.",
  "The policy could not be saved:": "No se pudo guardar la política:",
  "No AI clients act in this organization": "Ningún cliente de IA actúa en esta organización",
  "When a member approves an AI client to use Everruns MCP here, it appears in this list.":
    "Cuando un miembro apruebe aquí un cliente de IA para usar Everruns MCP, aparecerá en esta lista.",
  "Status here": "Estado aquí",
  "Self-registered, redirects to": "Autorregistrado, redirige a",
  Nobody: "Nadie",
  Unblock: "Desbloquear",
  Block: "Bloquear",
  "Changes are recorded in the audit log. Members can still revoke their own clients in Settings > My AI clients.":
    "Los cambios quedan en el registro de auditoría. Los miembros pueden seguir revocando sus propios clientes en Configuración > Mis clientes de IA.",
  "Verified by {host}.": "Verificado por {host}.",
  "Self-registered.": "Autorregistrado.",
  "Redirects to {hosts}.": "Redirige a {hosts}.",
  "Organization rule": "Regla de la organización",
  "People using it here": "Quién lo usa aquí",
  "Remove cuts that person's client off in this organization only. It does not touch their other organizations.":
    "Quitar corta el cliente de esa persona solo en esta organización. No afecta a sus otras organizaciones.",
  "The change could not be saved:": "No se pudo guardar el cambio:",
  "Any client": "Cualquier cliente",
  "Members decide. Blocked clients below are still refused.":
    "Deciden los miembros. Los clientes bloqueados abajo siguen rechazados.",
  "Verified clients only": "Solo clientes verificados",
  "Only clients identified by a metadata document (Claude, ChatGPT, Cursor). Self-registered ones are refused.":
    "Solo clientes identificados por un documento de metadatos (Claude, ChatGPT, Cursor). Los autorregistrados se rechazan.",
  "Approved clients only": "Solo clientes aprobados",
  "Only clients an admin marked Allowed below.":
    "Solo clientes que un administrador marcó como Permitidos abajo.",
  "Members may use it here, whatever the policy.":
    "Los miembros pueden usarlo aquí, sea cual sea la política.",
  "Follow the policy": "Seguir la política",
  "Refused for every member here.": "Rechazado para todos los miembros aquí.",
  "Allowed by policy": "Permitido por la política",
  "Refused: not verified": "Rechazado: no verificado",
  "Refused: not approved": "Rechazado: no aprobado",
  "Only organization admins can manage AI clients.":
    "Solo los administradores de la organización pueden gestionar clientes de IA.",
  "See the AI apps members use here and choose which ones may act":
    "Mira qué aplicaciones de IA usan los miembros aquí y elige cuáles pueden actuar",
  "Enterprise sign-in": "Inicio de sesión empresarial",
  "Let members connect AI clients through your company identity provider (Okta, Entra ID, ...), without a consent screen. The provider issues an identity assertion (ID-JAG) and the client exchanges it here for access to this organization only. The client policy above still applies.":
    "Permite que los miembros conecten clientes de IA a través del proveedor de identidad de tu empresa (Okta, Entra ID, ...), sin pantalla de consentimiento. El proveedor emite una aserción de identidad (ID-JAG) y el cliente la canjea aquí por acceso solo a esta organización. La política de clientes de arriba sigue aplicándose.",
  "Add identity provider": "Añadir proveedor de identidad",
  "Identity providers could not be loaded:": "No se pudieron cargar los proveedores de identidad:",
  "Identity provider": "Proveedor de identidad",
  Tenant: "Inquilino",
  "Most access it can give": "Acceso máximo que puede conceder",
  "People linked": "Personas vinculadas",
  "No identity provider is trusted.": "No hay ningún proveedor de identidad de confianza.",
  "A person is matched by the provider's subject id once linked, otherwise by email among this organization's members. Nobody new joins the organization this way. Removing a provider ends its connections.":
    "Una persona se identifica por el id de sujeto del proveedor una vez vinculada; si no, por correo entre los miembros de esta organización. Nadie se une a la organización de esta forma. Quitar un proveedor termina sus conexiones.",
  "The provider could not be removed:": "No se pudo quitar el proveedor:",
  "Members signed in to this provider can connect AI clients to {org}.":
    "Los miembros que inician sesión en este proveedor pueden conectar clientes de IA a {org}.",
  "Issuer URL": "URL del emisor",
  "Tenant (optional)": "Inquilino (opcional)",
  "Only when the provider sends a tenant claim":
    "Solo si el proveedor envía una notificación tenant",
  "Keys URL (optional)": "URL de claves (opcional)",
  "Found from the issuer's OpenID configuration when empty":
    "Se obtiene de la configuración OpenID del emisor si está vacía",
  "A client can still ask for less with scope mcp:read.":
    "Un cliente aún puede pedir menos con el scope mcp:read.",
  "Read-only tools and commands, whatever the client asks for.":
    "Herramientas y comandos de solo lectura, pida lo que pida el cliente.",
  "The provider could not be added:": "No se pudo añadir el proveedor:",
  "via {provider}": "mediante {provider}",
  "Managed by {provider}": "Gestionado por {provider}",
  "Your organization's identity provider manages this connection. It comes back when the provider signs you in again; to stop it for good, ask an admin of that organization.":
    "El proveedor de identidad de tu organización gestiona esta conexión. Vuelve cuando el proveedor te inicia sesión de nuevo; para detenerla del todo, pide ayuda a un administrador de esa organización.",
};
