// Self-service account linking (Settings › Profile › Linked accounts).
export const messages: Readonly<Record<string, string>> = {
  "Linked accounts": "Comptes liés",
  "When you talk to an agent from Slack or GitHub, a linked account is you: same roles, same approvals, same sessions.":
    "Quand vous parlez à un agent depuis Slack ou GitHub, un compte lié, c’est vous : mêmes rôles, mêmes approbations, mêmes sessions.",
  "Loading linked accounts…": "Chargement des comptes liés…",
  "Linked accounts could not be loaded.": "Impossible de charger les comptes liés.",
  Primary: "Principal",
  "Unlink this account? It starts over as a separate person; what it brought stays with you.":
    "Délier ce compte ? Il repart comme une personne distincte ; ce qu’il a apporté reste chez vous.",
  "Link a Slack account": "Lier un compte Slack",
  "Sign in to GitHub to link": "Se connecter à GitHub pour lier",
  "Send this to any agent in Slack as a direct message. It proves the Slack account is yours. The code expires in 15 minutes.":
    "Envoyez ceci à n’importe quel agent dans Slack en message direct. Cela prouve que le compte Slack est à vous. Le code expire dans 15 minutes.",
  "Waiting for your message…": "En attente de votre message…",
  "Linking moves that account's sessions and roles to you. Unlinking keeps them with you and starts the account fresh as a separate person.":
    "La liaison vous transfère les sessions et rôles de ce compte. La déliaison les laisse chez vous et fait repartir le compte comme une personne distincte.",
  "Everruns console": "Console Everruns",
  "Link account": "Lier le compte",
  "This link could not be found.": "Cette liaison est introuvable.",
  "Link {provider} account {account}?": "Lier le compte {provider} {account} ?",
  "Link a {provider} account": "Lier un compte {provider}",
  "Waiting for {provider} to confirm the account is yours…":
    "En attente de la confirmation par {provider} que le compte est à vous…",
  "This account is linked.": "Ce compte est lié.",
  "This attempt was replaced or cancelled. Start linking again.":
    "Cette tentative a été remplacée ou annulée. Recommencez la liaison.",
  "{provider} confirmed you own this account. Agents in this organization already know it as {name}.":
    "{provider} a confirmé que ce compte est à vous. Les agents de cette organisation le connaissent déjà sous le nom {name}.",
  "What moves to you": "Ce qui vous est transféré",
  "{count} sessions it took part in": "{count} sessions auxquelles il a participé",
  "No roles": "Aucun rôle",
  "Its own identity is archived, not deleted. Its history stays and points to you. You keep every role either of you held. Its connections stay behind: connect again as yourself.":
    "Son identité propre est archivée, pas supprimée. Son historique reste et pointe vers vous. Vous gardez tous les rôles que l’un de vous détenait. Ses connexions restent derrière : reconnectez-vous en votre nom.",
  "{provider} confirmed you own this account. Agents have not met it yet; from now on they will know it as you.":
    "{provider} a confirmé que ce compte est à vous. Les agents ne l’ont pas encore rencontré ; désormais ils le connaîtront comme vous.",
  "Back to your profile": "Retour à votre profil",
  "Linked by sign-in": "Lié par connexion",
  "Unlink this account? It starts over as a separate actor; what it brought stays with this person.":
    "Délier ce compte ? Il repart comme un acteur distinct ; ce qu’il a apporté reste chez cette personne.",
  "Revoke this identity? Its current runtime credentials will be revoked and it cannot be used again.":
    "Révoquer cette identité ? Ses identifiants d’exécution actuels seront révoqués et elle ne pourra plus être utilisée.",
  "Only the person can link an account, by signing in to it. Accounts are never matched by email.":
    "Seule la personne peut lier un compte, en s’y connectant. Les comptes ne sont jamais rapprochés par e-mail.",
  "Something went wrong.": "Une erreur s’est produite.",
};
