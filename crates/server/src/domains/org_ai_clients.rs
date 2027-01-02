// Organization AI clients: the external MCP clients members approved to act
// as them in this organization, and the organization's policy over them.
//
// Spec: knowledge/integrations/mcp-connected-clients.md, "Organization
// control".
//
// Decision: admin-only REST, not a domain command. Like the member's own
// list, this governs credentials, so it must not be reachable from the MCP
// surface it controls (commands are exposed over MCP `execute`).
// Decision: an admin never edits a member's grant. Admins block or allow a
// client for the organization, or remove one member's use of it here; the
// member's grant, and its use in their other organizations, is untouched.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::mcp_client_policy::{MODE_ANY, MODE_APPROVED, MODE_VERIFIED};
use crate::domains::connected_clients::ConnectedClientAccess;
use crate::storage::{OAUTH_CLIENT_SOURCE_METADATA_DOCUMENT, ORG_MCP_CLIENT_MODES, StorageBackend};

/// Which clients may act in the organization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum OrgAiClientMode {
    /// Every client a member approves (blocked clients excepted).
    Any,
    /// Only clients identified by a Client ID Metadata Document.
    Verified,
    /// Only clients an admin allowed.
    Approved,
}

impl OrgAiClientMode {
    fn stored(self) -> &'static str {
        match self {
            Self::Any => MODE_ANY,
            Self::Verified => MODE_VERIFIED,
            Self::Approved => MODE_APPROVED,
        }
    }

    fn from_stored(mode: &str) -> Self {
        match mode {
            MODE_VERIFIED => Self::Verified,
            MODE_APPROVED => Self::Approved,
            _ => Self::Any,
        }
    }
}

/// The organization's own decision about one client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum OrgAiClientRule {
    /// Allowed whatever the mode.
    Allow,
    /// Refused for every member.
    Block,
    /// No rule: the mode decides.
    None,
}

/// Whether the client may act in the organization, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum OrgAiClientStatus {
    /// An admin allowed it.
    Allowed,
    /// The mode admits it.
    AllowedByPolicy,
    /// An admin blocked it.
    Blocked,
    /// The mode is verified-only and the client registered itself.
    NotVerified,
    /// The mode is approved-only and no admin allowed it.
    NotApproved,
}

/// A member using a client in this organization.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct OrgAiClientPerson {
    /// The member's grant (their approval of the client).
    pub grant_id: Uuid,
    /// The member's user id.
    pub user_id: Uuid,
    /// The member's name.
    pub name: String,
    /// The member's email.
    pub email: String,
    /// What the member's grant lets the client do.
    pub access: ConnectedClientAccess,
    /// When the member approved the client.
    pub approved_at: DateTime<Utc>,
    /// Last request the client made for this member, in any organization.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<DateTime<Utc>>,
    /// An admin removed this member's use of the client here.
    pub removed: bool,
    /// The identity provider this connection came from (enterprise sign-in).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "Acme Okta")]
    pub via_identity_provider: Option<String>,
}

/// A client acting (or ruled on) in the organization.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct OrgAiClient {
    /// OAuth client id (an HTTPS URL for metadata-document clients).
    pub client_id: String,
    /// Self-declared unless `metadata_document_host` is set.
    pub client_name: String,
    /// Host serving the client's metadata document, when it has one (verified).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata_document_host: Option<String>,
    /// Hosts the client's redirect URIs point at.
    pub redirect_hosts: Vec<String>,
    /// The client's logo as a `data:` image URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logo: Option<String>,
    /// The client's home page (HTTPS).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_uri: Option<String>,
    /// The organization's own decision about the client.
    pub rule: OrgAiClientRule,
    /// Whether the client may act in the organization, and why.
    pub status: OrgAiClientStatus,
    /// Members who approved the client for this organization.
    pub people: Vec<OrgAiClientPerson>,
    /// Last request the client made for any of these members.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<DateTime<Utc>>,
}

/// The organization's AI clients page.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct OrgAiClientsResponse {
    /// Which clients may act in the organization.
    pub mode: OrgAiClientMode,
    /// Clients acting in the organization, or ruled on by an admin.
    pub clients: Vec<OrgAiClient>,
}

fn metadata_document_host(client_id: &str, source: &str) -> Option<String> {
    (source == OAUTH_CLIENT_SOURCE_METADATA_DOCUMENT)
        .then(|| {
            url::Url::parse(client_id)
                .ok()?
                .host_str()
                .map(str::to_string)
        })
        .flatten()
}

fn redirect_hosts(redirect_uris: &serde_json::Value) -> Vec<String> {
    let uris: Vec<String> = serde_json::from_value(redirect_uris.clone()).unwrap_or_default();
    let mut hosts: Vec<String> = Vec::new();
    for uri in uris {
        let host = url::Url::parse(&uri)
            .ok()
            .and_then(|url| url.host_str().map(str::to_string))
            .unwrap_or(uri);
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    hosts
}

fn status(mode: OrgAiClientMode, rule: OrgAiClientRule, verified: bool) -> OrgAiClientStatus {
    match (rule, mode) {
        (OrgAiClientRule::Allow, _) => OrgAiClientStatus::Allowed,
        (OrgAiClientRule::Block, _) => OrgAiClientStatus::Blocked,
        (OrgAiClientRule::None, OrgAiClientMode::Any) => OrgAiClientStatus::AllowedByPolicy,
        (OrgAiClientRule::None, OrgAiClientMode::Verified) if verified => {
            OrgAiClientStatus::AllowedByPolicy
        }
        (OrgAiClientRule::None, OrgAiClientMode::Verified) => OrgAiClientStatus::NotVerified,
        (OrgAiClientRule::None, OrgAiClientMode::Approved) => OrgAiClientStatus::NotApproved,
    }
}

/// Clients members use in the organization, plus clients an admin ruled on
/// before anyone used them, most recently used first.
pub async fn list(db: &StorageBackend, org_id: i64) -> anyhow::Result<OrgAiClientsResponse> {
    let mode = OrgAiClientMode::from_stored(&db.get_org_mcp_client_mode(org_id).await?);
    let grants = db.list_org_connected_clients(org_id).await?;
    let rules = db.list_org_mcp_client_rules(org_id).await?;

    let client_rule = |client_id: &str| {
        rules
            .iter()
            .find(|r| r.client_id == client_id && r.user_id.is_none())
            .map(|r| {
                if r.decision == "allow" {
                    OrgAiClientRule::Allow
                } else {
                    OrgAiClientRule::Block
                }
            })
            .unwrap_or(OrgAiClientRule::None)
    };
    let removed = |client_id: &str, user_id: Uuid| {
        rules
            .iter()
            .any(|r| r.client_id == client_id && r.user_id == Some(user_id))
    };

    // Keyed by client id, in first-seen (most recently used) order.
    let mut order: Vec<String> = Vec::new();
    let mut clients: BTreeMap<String, OrgAiClient> = BTreeMap::new();
    for grant in grants {
        let entry = clients.entry(grant.client_id.clone()).or_insert_with(|| {
            order.push(grant.client_id.clone());
            let rule = client_rule(&grant.client_id);
            let host = metadata_document_host(&grant.client_id, &grant.client_source);
            OrgAiClient {
                client_id: grant.client_id.clone(),
                client_name: grant.client_name.clone(),
                status: status(mode, rule, host.is_some()),
                metadata_document_host: host,
                redirect_hosts: redirect_hosts(&grant.redirect_uris),
                logo: grant
                    .logo_data_url
                    .clone()
                    .filter(|url| url.starts_with("data:image/")),
                client_uri: grant.client_uri.clone(),
                rule,
                people: Vec::new(),
                last_used_at: None,
            }
        });
        if grant.last_used_at > entry.last_used_at {
            entry.last_used_at = grant.last_used_at;
        }
        entry.people.push(OrgAiClientPerson {
            grant_id: grant.id,
            removed: removed(&grant.client_id, grant.user_id),
            user_id: grant.user_id,
            name: grant.user_name,
            email: grant.user_email,
            access: ConnectedClientAccess::from_stored(&grant.access),
            approved_at: grant.created_at,
            last_used_at: grant.last_used_at,
            via_identity_provider: grant.identity_provider_name,
        });
    }
    for rule in rules.iter().filter(|r| r.user_id.is_none()) {
        if clients.contains_key(&rule.client_id) {
            continue;
        }
        order.push(rule.client_id.clone());
        let decision = client_rule(&rule.client_id);
        let source = rule.client_source.as_deref().unwrap_or("registered");
        let host = metadata_document_host(&rule.client_id, source);
        clients.insert(
            rule.client_id.clone(),
            OrgAiClient {
                client_id: rule.client_id.clone(),
                client_name: rule
                    .client_name
                    .clone()
                    .unwrap_or_else(|| rule.client_id.clone()),
                status: status(mode, decision, host.is_some()),
                metadata_document_host: host,
                redirect_hosts: Vec::new(),
                logo: rule
                    .logo_data_url
                    .clone()
                    .filter(|url| url.starts_with("data:image/")),
                client_uri: None,
                rule: decision,
                people: Vec::new(),
                last_used_at: None,
            },
        );
    }
    let clients = order
        .into_iter()
        .filter_map(|id| clients.remove(&id))
        .collect();
    Ok(OrgAiClientsResponse { mode, clients })
}

/// Set the organization's mode.
#[derive(Debug, Deserialize, ToSchema)]
pub struct SetOrgAiClientModeRequest {
    /// The new policy.
    pub mode: OrgAiClientMode,
}

pub async fn set_mode(
    db: &StorageBackend,
    org_id: i64,
    mode: OrgAiClientMode,
    actor: Uuid,
) -> anyhow::Result<()> {
    debug_assert!(ORG_MCP_CLIENT_MODES.contains(&mode.stored()));
    db.set_org_mcp_client_mode(org_id, mode.stored(), actor)
        .await
}

/// Allow or block a client for every member, or remove one member's use.
#[derive(Debug, Deserialize, ToSchema)]
pub struct SetOrgAiClientRuleRequest {
    /// The client's `client_id` (a metadata document URL for verified
    /// clients).
    #[schema(example = "https://claude.ai/oauth/mcp-oauth-client-metadata")]
    pub client_id: String,
    /// Set to rule on one member's use only (`block` removes it here, `none`
    /// restores it). Omit for a rule covering every member.
    #[serde(default)]
    pub user_id: Option<Uuid>,
    /// `allow`, `block`, or `none` to remove the rule.
    pub rule: OrgAiClientRule,
}

/// Why a rule change was refused.
#[derive(Debug)]
pub enum RuleError {
    Invalid(&'static str),
    Storage(anyhow::Error),
}

pub async fn set_rule(
    db: &StorageBackend,
    org_id: i64,
    request: &SetOrgAiClientRuleRequest,
    actor: Uuid,
) -> Result<(), RuleError> {
    let client_id = request.client_id.trim();
    if client_id.is_empty() || client_id.len() > 2048 {
        return Err(RuleError::Invalid("client_id is required"));
    }
    let decision = match (request.user_id, request.rule) {
        (_, OrgAiClientRule::None) => None,
        (Some(_), OrgAiClientRule::Allow) => {
            return Err(RuleError::Invalid(
                "A member rule can only remove the client (block) or restore it (none)",
            ));
        }
        (_, OrgAiClientRule::Allow) => Some("allow"),
        (_, OrgAiClientRule::Block) => Some("block"),
    };
    if let Some(user_id) = request.user_id {
        let member = db
            .is_organization_member(org_id, user_id)
            .await
            .map_err(RuleError::Storage)?;
        if !member {
            return Err(RuleError::Invalid("Not a member of this organization"));
        }
    }
    db.set_org_mcp_client_rule(org_id, client_id, request.user_id, decision, actor)
        .await
        .map_err(RuleError::Storage)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_override_the_mode_and_verified_needs_a_document() {
        use OrgAiClientMode as M;
        use OrgAiClientRule as R;
        use OrgAiClientStatus as S;
        assert_eq!(status(M::Approved, R::Allow, false), S::Allowed);
        assert_eq!(status(M::Any, R::Block, true), S::Blocked);
        assert_eq!(status(M::Any, R::None, false), S::AllowedByPolicy);
        assert_eq!(status(M::Verified, R::None, true), S::AllowedByPolicy);
        assert_eq!(status(M::Verified, R::None, false), S::NotVerified);
        assert_eq!(status(M::Approved, R::None, true), S::NotApproved);
    }

    #[test]
    fn only_metadata_document_clients_have_a_verified_host() {
        assert_eq!(
            metadata_document_host("https://claude.ai/oauth/m.json", "metadata_document")
                .as_deref(),
            Some("claude.ai")
        );
        assert_eq!(
            metadata_document_host("https://claude.ai/x", "registered"),
            None
        );
    }
}
