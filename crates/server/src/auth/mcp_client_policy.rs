// Which connected AI clients (external MCP clients) may act, and where.
//
// Spec: knowledge/integrations/mcp-connected-clients.md, "Organization
// control" and "Instance policy".
//
// Two layers:
// - Instance policy (operator, environment): decides which clients may reach
//   the consent page at all. `MCP_OAUTH_CLIENT_POLICY=verified` admits only
//   clients identified by a Client ID Metadata Document (CIMD);
//   `MCP_OAUTH_TRUSTED_CLIENT_HOSTS` narrows that to CIMD documents on the
//   listed hosts (exact host or a subdomain of it). Enforced on
//   `/oauth/authorize` (refusal page instead of consent) and on every `/mcp`
//   request, so tightening the policy also cuts off clients approved before.
// - Organization policy (org admins, database): per organization, which
//   clients members' grants may use there. Enforced per request by removing
//   refused organizations from the caller's memberships, through the grant
//   guard's cache (about 30 seconds to reach every replica).
//
// Decision: the instance policy is read once from the environment. It is an
//   operator setting like the auth mode, and a restart is how operators change
//   those.
// Decision: a registered (DCR) client can never be "verified": its name and
//   redirect URIs are self-declared. Verified means the document is served
//   from the host its client_id names.

use std::sync::LazyLock;

use crate::storage::OAuthClientRow;

/// The operator's rule for which clients may connect to this instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstanceClientPolicy {
    /// Every client that registers or presents a metadata document.
    Any,
    /// Only CIMD clients, optionally only on these hosts.
    Verified { trusted_hosts: Vec<String> },
}

impl InstanceClientPolicy {
    /// Parse `MCP_OAUTH_CLIENT_POLICY` and `MCP_OAUTH_TRUSTED_CLIENT_HOSTS`.
    /// Trusted hosts imply `verified`. Unknown policy values fail closed to
    /// `verified`, so a typo never opens the instance wider than intended.
    pub fn parse(policy: Option<&str>, trusted_hosts: Option<&str>) -> Self {
        let trusted_hosts: Vec<String> = trusted_hosts
            .unwrap_or_default()
            .split(',')
            .map(|host| host.trim().trim_end_matches('.').to_ascii_lowercase())
            .filter(|host| !host.is_empty())
            .collect();
        match policy.map(str::trim).filter(|p| !p.is_empty()) {
            None | Some("any") if trusted_hosts.is_empty() => Self::Any,
            None | Some("any") | Some("verified") => Self::Verified { trusted_hosts },
            Some(other) => {
                tracing::warn!(
                    policy = other,
                    "Unknown MCP_OAUTH_CLIENT_POLICY; admitting only verified clients"
                );
                Self::Verified { trusted_hosts }
            }
        }
    }

    /// `None` when the client is admitted, else the reason shown on the
    /// refusal page.
    pub fn refusal(&self, client: &OAuthClientRow) -> Option<&'static str> {
        let Self::Verified { trusted_hosts } = self else {
            return None;
        };
        if !client.is_metadata_document() {
            return Some(
                "This Everruns instance only accepts AI clients identified by a Client ID Metadata Document. This client registered itself, so its name is not verified.",
            );
        }
        if trusted_hosts.is_empty() {
            return None;
        }
        let host = url::Url::parse(&client.client_id)
            .ok()
            .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
            .unwrap_or_default();
        let trusted = trusted_hosts
            .iter()
            .any(|trusted| host == *trusted || host.ends_with(&format!(".{trusted}")));
        (!trusted).then_some(
            "This Everruns instance only accepts AI clients from hosts its administrator approved. This client's metadata document is on a host that is not on that list.",
        )
    }
}

static INSTANCE: LazyLock<InstanceClientPolicy> = LazyLock::new(|| {
    InstanceClientPolicy::parse(
        std::env::var("MCP_OAUTH_CLIENT_POLICY").ok().as_deref(),
        std::env::var("MCP_OAUTH_TRUSTED_CLIENT_HOSTS")
            .ok()
            .as_deref(),
    )
});

/// This process's instance policy.
pub fn instance() -> &'static InstanceClientPolicy {
    &INSTANCE
}

/// Organization policy modes, as stored.
pub const MODE_ANY: &str = "any";
pub const MODE_VERIFIED: &str = "verified";
pub const MODE_APPROVED: &str = "approved";

/// Plain words for an organization refusal reason, for the consent page and
/// the member's list.
pub fn org_refusal_text(reason: &str) -> &'static str {
    match reason {
        "removed" => "An admin removed this client for you in this organization.",
        "blocked" => "An admin blocked this client in this organization.",
        "not_verified" => {
            "This organization accepts only verified clients (identified by a metadata document)."
        }
        "not_approved" => "This organization accepts only clients its admins approved.",
        _ => "This organization does not accept this client.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use uuid::Uuid;

    fn client(client_id: &str, source: &str) -> OAuthClientRow {
        OAuthClientRow {
            id: Uuid::now_v7(),
            client_id: client_id.into(),
            client_secret_hash: String::new(),
            client_name: "Client".into(),
            redirect_uris: serde_json::json!([]),
            created_at: Utc::now(),
            source: source.into(),
            client_uri: None,
            logo_uri: None,
            tos_uri: None,
            policy_uri: None,
            logo_data_url: None,
            token_endpoint_auth_method: "none".into(),
            jwks_uri: None,
            jwks: None,
            metadata_fetched_at: None,
        }
    }

    #[test]
    fn default_admits_every_client() {
        let policy = InstanceClientPolicy::parse(None, None);
        assert_eq!(policy, InstanceClientPolicy::Any);
        assert!(policy.refusal(&client("dcr_1", "registered")).is_none());
    }

    #[test]
    fn verified_refuses_registered_clients() {
        let policy = InstanceClientPolicy::parse(Some("verified"), None);
        assert!(policy.refusal(&client("dcr_1", "registered")).is_some());
        assert!(
            policy
                .refusal(&client(
                    "https://claude.ai/oauth/client.json",
                    "metadata_document"
                ))
                .is_none()
        );
    }

    #[test]
    fn trusted_hosts_imply_verified_and_match_subdomains_only() {
        let policy = InstanceClientPolicy::parse(None, Some(" Claude.ai, chatgpt.com ,"));
        assert_eq!(
            policy,
            InstanceClientPolicy::Verified {
                trusted_hosts: vec!["claude.ai".into(), "chatgpt.com".into()]
            }
        );
        let doc = |url: &str| client(url, "metadata_document");
        assert!(policy.refusal(&doc("https://claude.ai/m.json")).is_none());
        assert!(
            policy
                .refusal(&doc("https://auth.chatgpt.com/m.json"))
                .is_none()
        );
        assert!(
            policy
                .refusal(&doc("https://evilclaude.ai/m.json"))
                .is_some()
        );
        assert!(
            policy
                .refusal(&doc("https://claude.ai.evil.com/m.json"))
                .is_some()
        );
        assert!(policy.refusal(&client("dcr_1", "registered")).is_some());
    }

    #[test]
    fn unknown_policy_fails_closed() {
        assert_eq!(
            InstanceClientPolicy::parse(Some("verifed"), None),
            InstanceClientPolicy::Verified {
                trusted_hosts: vec![]
            }
        );
    }
}
