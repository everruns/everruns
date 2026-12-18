// AI clients: My AI clients (Manage) and the organization's AI clients page.
export const messages: Readonly<Record<string, string>> = {
  "My AI clients": "Mes clients IA",
  "Apps like Claude, ChatGPT and Cursor that you approved to use Everruns MCP as you. Choose what each may do and in which organizations.":
    "Les applications comme Claude, ChatGPT et Cursor que vous avez autorisées à utiliser Everruns MCP en votre nom. Choisissez ce que chacune peut faire et dans quelles organisations.",
  "Changes apply within a minute. Narrowing never needs a new approval.":
    "Les changements s’appliquent en une minute. Restreindre l’accès ne demande jamais de nouvelle autorisation.",
  "All my organizations": "Toutes mes organisations",
  "The client could not be updated:": "Le client n’a pas pu être mis à jour :",
  "Read and change data, run agents, send messages.":
    "Lire et modifier les données, exécuter des agents, envoyer des messages.",
  "Read agents, sessions, files and history.":
    "Lire les agents, les sessions, les fichiers et l’historique.",
  "{count} organizations": "{count} organisations",
  "Blocked in {org}": "Bloqué dans {org}",
  "External AI clients (Claude, ChatGPT, Cursor, ...) that members of {org} approved to act as them here, and which clients this organization accepts.":
    "Les clients IA externes (Claude, ChatGPT, Cursor, ...) que les membres de {org} ont autorisés à agir en leur nom ici, et les clients que cette organisation accepte.",
  "Which clients may act in this organization":
    "Quels clients peuvent agir dans cette organisation",
  "Applies to every member. A client that is not allowed stops working here within a minute; it keeps working in the member's other organizations.":
    "S’applique à tous les membres. Un client non autorisé cesse de fonctionner ici en une minute ; il continue de fonctionner dans les autres organisations du membre.",
  "The policy could not be saved:": "La politique n’a pas pu être enregistrée :",
  "No AI clients act in this organization": "Aucun client IA n’agit dans cette organisation",
  "When a member approves an AI client to use Everruns MCP here, it appears in this list.":
    "Quand un membre autorise un client IA à utiliser Everruns MCP ici, il apparaît dans cette liste.",
  "Status here": "Statut ici",
  "Self-registered, redirects to": "Auto-enregistré, redirige vers",
  Nobody: "Personne",
  Unblock: "Débloquer",
  Block: "Bloquer",
  "Changes are recorded in the audit log. Members can still revoke their own clients in Settings > My AI clients.":
    "Les changements sont consignés dans le journal d’audit. Les membres peuvent toujours révoquer leurs propres clients dans Paramètres > Mes clients IA.",
  "Verified by {host}.": "Vérifié par {host}.",
  "Self-registered.": "Auto-enregistré.",
  "Redirects to {hosts}.": "Redirige vers {hosts}.",
  "Organization rule": "Règle de l’organisation",
  "People using it here": "Qui l’utilise ici",
  "Remove cuts that person's client off in this organization only. It does not touch their other organizations.":
    "Retirer coupe le client de cette personne dans cette organisation uniquement. Ses autres organisations ne sont pas touchées.",
  "The change could not be saved:": "Le changement n’a pas pu être enregistré :",
  "Any client": "Tout client",
  "Members decide. Blocked clients below are still refused.":
    "Les membres décident. Les clients bloqués ci-dessous restent refusés.",
  "Verified clients only": "Clients vérifiés uniquement",
  "Only clients identified by a metadata document (Claude, ChatGPT, Cursor). Self-registered ones are refused.":
    "Seuls les clients identifiés par un document de métadonnées (Claude, ChatGPT, Cursor). Les clients auto-enregistrés sont refusés.",
  "Approved clients only": "Clients approuvés uniquement",
  "Only clients an admin marked Allowed below.":
    "Seuls les clients qu’un admin a marqués Autorisés ci-dessous.",
  "Members may use it here, whatever the policy.":
    "Les membres peuvent l’utiliser ici, quelle que soit la politique.",
  "Follow the policy": "Suivre la politique",
  "Refused for every member here.": "Refusé pour tous les membres ici.",
  "Allowed by policy": "Autorisé par la politique",
  "Refused: not verified": "Refusé : non vérifié",
  "Refused: not approved": "Refusé : non approuvé",
  "Only organization admins can manage AI clients.":
    "Seuls les admins de l’organisation peuvent gérer les clients IA.",
  "See the AI apps members use here and choose which ones may act":
    "Voyez les applications IA que les membres utilisent ici et choisissez lesquelles peuvent agir",
  "Enterprise sign-in": "Connexion d’entreprise",
  "Let members connect AI clients through your company identity provider (Okta, Entra ID, ...), without a consent screen. The provider issues an identity assertion (ID-JAG) and the client exchanges it here for access to this organization only. The client policy above still applies.":
    "Permettez aux membres de connecter des clients d’IA via le fournisseur d’identité de votre entreprise (Okta, Entra ID, ...), sans écran de consentement. Le fournisseur émet une assertion d’identité (ID-JAG) et le client l’échange ici contre un accès à cette organisation uniquement. La politique des clients ci-dessus s’applique toujours.",
  "Add identity provider": "Ajouter un fournisseur d’identité",
  "Identity providers could not be loaded:": "Impossible de charger les fournisseurs d’identité :",
  "Identity provider": "Fournisseur d’identité",
  Tenant: "Locataire",
  "Most access it can give": "Accès maximal qu’il peut accorder",
  "People linked": "Personnes liées",
  "No identity provider is trusted.": "Aucun fournisseur d’identité n’est approuvé.",
  "A person is matched by the provider's subject id once linked, otherwise by email among this organization's members. Nobody new joins the organization this way. Removing a provider ends its connections.":
    "Une personne est reconnue par l’identifiant de sujet du fournisseur une fois liée, sinon par e-mail parmi les membres de cette organisation. Personne ne rejoint l’organisation de cette façon. Retirer un fournisseur met fin à ses connexions.",
  "The provider could not be removed:": "Impossible de retirer le fournisseur :",
  "Members signed in to this provider can connect AI clients to {org}.":
    "Les membres connectés à ce fournisseur peuvent connecter des clients d’IA à {org}.",
  "Issuer URL": "URL de l’émetteur",
  "Tenant (optional)": "Locataire (facultatif)",
  "Only when the provider sends a tenant claim":
    "Seulement si le fournisseur envoie une revendication tenant",
  "Keys URL (optional)": "URL des clés (facultatif)",
  "Found from the issuer's OpenID configuration when empty":
    "Déterminée depuis la configuration OpenID de l’émetteur si vide",
  "A client can still ask for less with scope mcp:read.":
    "Un client peut toujours demander moins avec le scope mcp:read.",
  "Read-only tools and commands, whatever the client asks for.":
    "Outils et commandes en lecture seule, quoi que demande le client.",
  "The provider could not be added:": "Impossible d’ajouter le fournisseur :",
  "via {provider}": "via {provider}",
  "Managed by {provider}": "Géré par {provider}",
  "Your organization's identity provider manages this connection. It comes back when the provider signs you in again; to stop it for good, ask an admin of that organization.":
    "Le fournisseur d’identité de votre organisation gère cette connexion. Elle revient quand le fournisseur vous reconnecte ; pour l’arrêter définitivement, contactez un administrateur de cette organisation.",
};
