// AI clients: My AI clients (Manage) and the organization's AI clients page.
export const messages: Readonly<Record<string, string>> = {
  "My AI clients": "Meine KI-Clients",
  "Apps like Claude, ChatGPT and Cursor that you approved to use Everruns MCP as you. Choose what each may do and in which organizations.":
    "Apps wie Claude, ChatGPT und Cursor, denen Sie erlaubt haben, Everruns MCP in Ihrem Namen zu nutzen. Legen Sie fest, was jede tun darf und in welchen Organisationen.",
  "Changes apply within a minute. Narrowing never needs a new approval.":
    "Änderungen gelten innerhalb einer Minute. Einschränken erfordert nie eine neue Freigabe.",
  "All my organizations": "Alle meine Organisationen",
  "The client could not be updated:": "Der Client konnte nicht aktualisiert werden:",
  "Read and change data, run agents, send messages.":
    "Daten lesen und ändern, Agenten ausführen, Nachrichten senden.",
  "Read agents, sessions, files and history.": "Agenten, Sitzungen, Dateien und Verlauf lesen.",
  "{count} organizations": "{count} Organisationen",
  "Blocked in {org}": "In {org} blockiert",
  "External AI clients (Claude, ChatGPT, Cursor, ...) that members of {org} approved to act as them here, and which clients this organization accepts.":
    "Externe KI-Clients (Claude, ChatGPT, Cursor, ...), denen Mitglieder von {org} erlaubt haben, hier in ihrem Namen zu handeln, und welche Clients diese Organisation akzeptiert.",
  "Which clients may act in this organization":
    "Welche Clients in dieser Organisation handeln dürfen",
  "Applies to every member. A client that is not allowed stops working here within a minute; it keeps working in the member's other organizations.":
    "Gilt für alle Mitglieder. Ein nicht erlaubter Client funktioniert hier innerhalb einer Minute nicht mehr; in den anderen Organisationen des Mitglieds funktioniert er weiter.",
  "The policy could not be saved:": "Die Richtlinie konnte nicht gespeichert werden:",
  "No AI clients act in this organization": "In dieser Organisation handeln keine KI-Clients",
  "When a member approves an AI client to use Everruns MCP here, it appears in this list.":
    "Sobald ein Mitglied hier einen KI-Client für Everruns MCP freigibt, erscheint er in dieser Liste.",
  "Status here": "Status hier",
  "Self-registered, redirects to": "Selbst registriert, leitet weiter an",
  Nobody: "Niemand",
  Unblock: "Freigeben",
  Block: "Blockieren",
  "Changes are recorded in the audit log. Members can still revoke their own clients in Settings > My AI clients.":
    "Änderungen werden im Audit-Log festgehalten. Mitglieder können ihre eigenen Clients weiterhin unter Einstellungen > Meine KI-Clients widerrufen.",
  "Verified by {host}.": "Verifiziert durch {host}.",
  "Self-registered.": "Selbst registriert.",
  "Redirects to {hosts}.": "Leitet weiter an {hosts}.",
  "Organization rule": "Organisationsregel",
  "People using it here": "Wer ihn hier nutzt",
  "Remove cuts that person's client off in this organization only. It does not touch their other organizations.":
    "Entfernen sperrt den Client dieser Person nur in dieser Organisation. Ihre anderen Organisationen bleiben unberührt.",
  "The change could not be saved:": "Die Änderung konnte nicht gespeichert werden:",
  "Any client": "Jeder Client",
  "Members decide. Blocked clients below are still refused.":
    "Mitglieder entscheiden. Unten blockierte Clients werden trotzdem abgelehnt.",
  "Verified clients only": "Nur verifizierte Clients",
  "Only clients identified by a metadata document (Claude, ChatGPT, Cursor). Self-registered ones are refused.":
    "Nur Clients, die durch ein Metadatendokument identifiziert sind (Claude, ChatGPT, Cursor). Selbst registrierte werden abgelehnt.",
  "Approved clients only": "Nur freigegebene Clients",
  "Only clients an admin marked Allowed below.":
    "Nur Clients, die ein Admin unten als erlaubt markiert hat.",
  "Members may use it here, whatever the policy.":
    "Mitglieder dürfen ihn hier unabhängig von der Richtlinie nutzen.",
  "Follow the policy": "Der Richtlinie folgen",
  "Refused for every member here.": "Für alle Mitglieder hier abgelehnt.",
  "Allowed by policy": "Durch Richtlinie erlaubt",
  "Refused: not verified": "Abgelehnt: nicht verifiziert",
  "Refused: not approved": "Abgelehnt: nicht freigegeben",
  "Only organization admins can manage AI clients.":
    "Nur Organisationsadmins können KI-Clients verwalten.",
  "See the AI apps members use here and choose which ones may act":
    "Sehen Sie, welche KI-Apps Mitglieder hier nutzen, und legen Sie fest, welche handeln dürfen",
  "Enterprise sign-in": "Unternehmensanmeldung",
  "Let members connect AI clients through your company identity provider (Okta, Entra ID, ...), without a consent screen. The provider issues an identity assertion (ID-JAG) and the client exchanges it here for access to this organization only. The client policy above still applies.":
    "Mitglieder können KI-Clients über den Identitätsanbieter Ihres Unternehmens (Okta, Entra ID, ...) ohne Zustimmungsbildschirm verbinden. Der Anbieter stellt eine Identitätszusicherung (ID-JAG) aus, und der Client tauscht sie hier gegen Zugriff nur auf diese Organisation. Die Client-Richtlinie oben gilt weiterhin.",
  "Add identity provider": "Identitätsanbieter hinzufügen",
  "Identity providers could not be loaded:": "Identitätsanbieter konnten nicht geladen werden:",
  "Identity provider": "Identitätsanbieter",
  Tenant: "Mandant",
  "Most access it can give": "Höchster Zugriff, den er gewähren kann",
  "People linked": "Verknüpfte Personen",
  "No identity provider is trusted.": "Kein Identitätsanbieter ist vertrauenswürdig.",
  "A person is matched by the provider's subject id once linked, otherwise by email among this organization's members. Nobody new joins the organization this way. Removing a provider ends its connections.":
    "Eine Person wird nach der Verknüpfung über die Subjekt-ID des Anbieters zugeordnet, sonst per E-Mail unter den Mitgliedern dieser Organisation. Niemand tritt so neu der Organisation bei. Das Entfernen eines Anbieters beendet seine Verbindungen.",
  "The provider could not be removed:": "Der Anbieter konnte nicht entfernt werden:",
  "Members signed in to this provider can connect AI clients to {org}.":
    "Bei diesem Anbieter angemeldete Mitglieder können KI-Clients mit {org} verbinden.",
  "Issuer URL": "Aussteller-URL",
  "Tenant (optional)": "Mandant (optional)",
  "Only when the provider sends a tenant claim": "Nur wenn der Anbieter einen tenant-Claim sendet",
  "Keys URL (optional)": "Schlüssel-URL (optional)",
  "Found from the issuer's OpenID configuration when empty":
    "Wird aus der OpenID-Konfiguration des Ausstellers ermittelt, wenn leer",
  "A client can still ask for less with scope mcp:read.":
    "Ein Client kann mit dem Scope mcp:read trotzdem weniger anfordern.",
  "Read-only tools and commands, whatever the client asks for.":
    "Nur lesende Tools und Befehle, egal was der Client anfordert.",
  "The provider could not be added:": "Der Anbieter konnte nicht hinzugefügt werden:",
  "via {provider}": "über {provider}",
  "Managed by {provider}": "Verwaltet von {provider}",
  "Your organization's identity provider manages this connection. It comes back when the provider signs you in again; to stop it for good, ask an admin of that organization.":
    "Der Identitätsanbieter Ihrer Organisation verwaltet diese Verbindung. Sie kehrt zurück, wenn der Anbieter Sie erneut anmeldet; um sie dauerhaft zu beenden, wenden Sie sich an einen Admin dieser Organisation.",
};
