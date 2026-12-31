use crate::domains::agent_channels::ingress::row_to_ingress;
use crate::domains::agent_channels::record::slack_channel::SlackChannelConfig;
use crate::storage::{EncryptionService, HealthIssueRow, ObserveHealthIssue, StorageBackend};
use chrono::Utc;
use everruns_contracts::error_causes::WithCauses as _;
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

const API_BASE: &str = "https://slack.com/api";
/// The bot is not a member of the Slack channel its Everruns channel is bound to.
pub const NOT_IN_CHANNEL: &str = "not_in_channel";
const AUTH_FAILURES: &[&str] = &[
    "invalid_auth",
    "not_authed",
    "token_revoked",
    "token_expired",
    "account_inactive",
];

pub struct SlackHealthService {
    db: Arc<StorageBackend>,
    encryption: Option<Arc<EncryptionService>>,
    client: reqwest::Client,
    api_base: String,
}

impl SlackHealthService {
    pub fn new(db: Arc<StorageBackend>, encryption: Option<Arc<EncryptionService>>) -> Self {
        Self {
            db,
            encryption,
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("static Slack HTTP client"),
            api_base: API_BASE.into(),
        }
    }
    pub(crate) fn with_api_base(mut self, base: String) -> Self {
        self.api_base = base;
        self
    }

    pub async fn check(&self, public_id: &str) -> anyhow::Result<()> {
        self.check_inner(public_id, None).await.map(|_| ())
    }

    pub async fn check_requested(&self, public_id: &str, issue_id: Uuid) -> anyhow::Result<bool> {
        self.check_inner(public_id, Some(issue_id)).await
    }

    async fn check_inner(&self, public_id: &str, issue_id: Option<Uuid>) -> anyhow::Result<bool> {
        let Some(row) = self.db.get_ingress_channel_by_public_id(public_id).await? else {
            return Ok(true);
        };
        let _lock = self.db.lock_slack_install(row.channel_id).await?;
        let Some(row) = self.db.get_ingress_channel_by_public_id(public_id).await? else {
            return Ok(true);
        };
        // Serialize cooldown with checks and installation replacement across replicas.
        if let Some(id) = issue_id
            && let Some(issue) = self.db.get_health_issue(row.org_id, id).await?
            && Utc::now() - issue.last_checked_at < chrono::Duration::seconds(15)
        {
            return Ok(false);
        }
        if row.channel_type != "slack" {
            return Ok(true);
        }
        let revision = row.updated_at;
        let channel_id = row.channel_id;
        let org_id = row.org_id;
        let applicable =
            row.enabled && row.channel_status != "disabled" && row.agent_status == "active";
        let (_, channel) = row_to_ingress(self.encryption.as_ref(), row)?;
        let config: SlackChannelConfig = serde_json::from_value(channel.channel_config)?;
        let checked_at = Utc::now();
        let (status, missing_scopes, error_code) = if !applicable || config.bot_token.is_empty() {
            ("inapplicable", Vec::new(), None)
        } else {
            match self.probe(&config).await {
                Ok((missing, error)) => (
                    if missing.is_empty() && error.is_none() {
                        "resolved"
                    } else {
                        "open"
                    },
                    missing,
                    error,
                ),
                Err(()) => (
                    "needs_check",
                    Vec::new(),
                    Some("verification_unavailable".into()),
                ),
            }
        };
        self.db
            .observe_health_issue(ObserveHealthIssue {
                org_id,
                channel_id,
                channel_revision: revision,
                status: status.into(),
                missing_scopes,
                error_code,
                checked_at,
            })
            .await?;
        Ok(true)
    }

    async fn probe(
        &self,
        config: &SlackChannelConfig,
    ) -> Result<(Vec<String>, Option<String>), ()> {
        let response = self
            .client
            .post(format!("{}/auth.test", self.api_base))
            .bearer_auth(&config.bot_token)
            .send()
            .await
            .map_err(|_| ())?;
        if !response.status().is_success() {
            return Err(());
        }
        let scopes = response
            .headers()
            .get("x-oauth-scopes")
            .and_then(|h| h.to_str().ok())
            .map(|s| {
                s.split(',')
                    .map(str::trim)
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            });
        let body: serde_json::Value = response.json().await.map_err(|_| ())?;
        if body["ok"] != true {
            return match body["error"]
                .as_str()
                .filter(|code| AUTH_FAILURES.contains(code))
            {
                Some(code) => Ok((Vec::new(), Some(code.into()))),
                None => Err(()),
            };
        }
        // THREAT[TM-SLACK-009]: a valid token in another workspace is not recovery.
        if config
            .team_id
            .as_deref()
            .is_some_and(|team| body["team_id"].as_str() != Some(team))
        {
            return Err(());
        }
        let scopes = scopes.ok_or(())?;
        let missing = crate::domains::agent_channels::record::slack_channel::slack_bot_scopes(
            config.agent_surface_enabled,
        )
        .into_iter()
        .filter(|required| !scopes.iter().any(|scope| scope == required))
        .map(str::to_string)
        .collect::<Vec<_>>();
        if !missing.is_empty() {
            return Ok((missing, Some("missing_scope".into())));
        }
        if let Some(channel) = config.channel_id.as_deref().filter(|id| !id.is_empty())
            && !self.bot_is_in_channel(config, channel).await?
        {
            return Ok((Vec::new(), Some(NOT_IN_CHANNEL.into())));
        }
        Ok((Vec::new(), None))
    }

    /// Whether the bot can read the Slack channel the Everruns channel is bound
    /// to. A bot that is not a member hears nothing there and cannot post, and
    /// Slack never tells the person who set it up: a private channel needs an
    /// explicit `/invite`.
    ///
    /// Asks with `conversations.history`, which needs only the history scopes
    /// the app already has (`conversations.info` would need `channels:read`
    /// and `groups:read`, and a re-consent on every app). Slack answers
    /// `not_in_channel` for a public channel the bot has not joined and
    /// `channel_not_found` for a private one it cannot see.
    async fn bot_is_in_channel(
        &self,
        config: &SlackChannelConfig,
        channel: &str,
    ) -> Result<bool, ()> {
        let response = self
            .client
            .post(format!("{}/conversations.history", self.api_base))
            .bearer_auth(&config.bot_token)
            .form(&[("channel", channel), ("limit", "1")])
            .send()
            .await
            .map_err(|_| ())?;
        if !response.status().is_success() {
            return Err(());
        }
        let body: serde_json::Value = response.json().await.map_err(|_| ())?;
        if body["ok"] == true {
            return Ok(true);
        }
        match body["error"].as_str() {
            Some("not_in_channel" | "channel_not_found") => Ok(false),
            // Rate limits, outages and anything else are not evidence either way.
            _ => Err(()),
        }
    }

    pub fn spawn(self) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            loop {
                let mut after = Uuid::nil();
                loop {
                    let channels = match self.db.health_sweep_channels(after, 50).await {
                        Ok(rows) => rows,
                        Err(error) => {
                            tracing::warn!(error = %error.with_causes(),"Health reconciliation failed");
                            break;
                        }
                    };
                    if channels.is_empty() {
                        break;
                    }
                    let previous = after;
                    for id in channels {
                        if let Ok(Some(row)) = self.db.get_ingress_channel_by_public_id(&id).await {
                            after = row.channel_id;
                        }
                        if let Err(error) = self.check(&id).await {
                            tracing::warn!(error = %error.with_causes(),"Slack health check failed");
                        }
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                    // Deletion or lookup failures must not trap a sweep on one page.
                    if after == previous {
                        break;
                    }
                }
                // Spread replicas' sweeps; unavailable/limited probes wait for the next sweep.
                let jitter = Uuid::new_v4().as_u128() % 31;
                tokio::time::sleep(Duration::from_secs(300 + jitter as u64)).await;
            }
        })
    }
}

pub fn issue_copy(row: &HealthIssueRow) -> (String, String) {
    if row.code == crate::domains::trace_exports::health::CODE {
        return ("Trace delivery needs attention".into(),"One or more enabled destinations cannot accept exports. Review endpoints and authentication in Settings → Tracing.".into());
    }
    if row.code == super::active_turns::ACTIVE_TURN_LIMIT {
        return super::active_turns::copy(&row.status);
    }
    if super::background_work::owns(&row.code) {
        return super::background_work::copy(row);
    }
    if row.code == super::mcp_grants::MCP_SIGN_IN {
        return super::mcp_grants::copy(row);
    }
    if row.code == super::github_access::GITHUB_ACCESS {
        return super::github_access::copy(row);
    }
    if row.code == super::relevance_fallback::CODE {
        return super::relevance_fallback::copy(&row.status);
    }
    if row.status == "needs_check" {
        return ("Slack permissions need a check".into(),"Everruns could not verify this installation. Check again before assuming it is healthy.".into());
    }
    if row.status == "inapplicable" {
        return (
            "Slack issue no longer applies".into(),
            "The affected integration is disabled or no longer configured.".into(),
        );
    }
    if row.status == "resolved" {
        return (
            "Slack permissions verified".into(),
            "This installation has the required permissions.".into(),
        );
    }
    if row.error_code.as_deref() == Some("verification_unavailable")
        && row.missing_scopes.is_empty()
    {
        return (
            "Slack installation needs attention".into(),
            "The previously detected issue is still unresolved. Reconnect Slack or check again to verify current credentials and permissions.".into(),
        );
    }
    if row
        .error_code
        .as_deref()
        .is_some_and(|code| AUTH_FAILURES.contains(&code))
    {
        return ("Slack credentials need to be renewed".into(),"Slack rejected this installation's credentials. Reconnect Slack or update its bot token.".into());
    }
    if row.error_code.as_deref() == Some(NOT_IN_CHANNEL) {
        let agent = row.agent_name.as_deref().unwrap_or("agent");
        return (
            "Slack bot is not in its channel".into(),
            format!(
                "The {agent} bot is not a member of the Slack channel this agent is bound to, so it cannot read or post there. In Slack, open the channel, type /invite and pick the {agent} app. Private channels always need this step. Everruns checks again on its own."
            ),
        );
    }
    if row.missing_scopes == ["reactions:write"] {
        (
            "Slack reactions need an additional permission".into(),
            "This bot cannot add emoji reactions until the permission is added to its Slack app."
                .into(),
        )
    } else {
        ("Slack needs additional permissions".into(),"Some Slack features are unavailable until the missing permissions are added to this app.".into())
    }
}
