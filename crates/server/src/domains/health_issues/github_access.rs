//! Health issues for agents whose GitHub App lacks a permission the agent's
//! work needs (knowledge/integrations/github-apps.md).
//!
//! An agent App asks for permissions when it is created. When the agent later
//! gains work the App was never asked for (merging, which needs Workflows
//! write; GitHub MCP alert tools, which need Dependabot, code scanning or
//! secret scanning reads), every such call fails with a 403 at run time. The
//! Housekeeping agent hit both before anyone was told. The sweep compares
//! what the agent needs today with what the installation was granted and
//! keeps one issue per agent identity.
//!
//! Decisions:
//! - Needs come from `identity_app_needs`, the same rule the agent page and a
//!   new App's manifest use, so the three never disagree.
//! - Granted permissions are read live from GitHub (`GET
//!   /app/installations/{id}`) on each sweep and stored, so a change made on
//!   GitHub without a webhook reaching Everruns (a local deployment, a missed
//!   delivery) still shows up. A failed read falls back to the stored scopes.
//! - One issue per identity (`subject_id` = `github:<identity>`): agents that
//!   share an identity share one App. A wider gap than the open issue names
//!   tells people again.
//! - The fix is the App owner adding the permissions on GitHub and the
//!   installation accepting them. Everruns cannot do either, so the issue
//!   links the App's settings page as its one step.
//! - Only an agent's own App is checked: the shared Everruns App's
//!   permissions belong to the deployment.
use super::background_work::{agent_recipients, record, resolve};
use crate::github_apps::{
    GITHUB_PROVIDER, GitHubAppApi, app_credentials, app_settings_url, missing_permissions,
    scopes_from_permissions,
};
use crate::storage::background_work::SubjectHealthIssue;
use crate::storage::encryption::EncryptionService;
use crate::storage::{CreateActorConnectionRow, HealthIssueRow, StorageBackend};
use chrono::Utc;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::typed_id::ActorId;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// An agent's GitHub App lacks permissions its work needs.
pub const GITHUB_ACCESS: &str = "github.permissions_missing";

const SWEEP_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

/// Plain words for a `name:level` permission, as GitHub's App settings name it.
pub fn permission_label(permission: &str) -> String {
    let (name, level) = permission.split_once(':').unwrap_or((permission, "read"));
    let label = match name {
        "actions" => "Actions",
        "checks" => "Checks",
        "contents" => "Contents",
        "issues" => "Issues",
        "metadata" => "Metadata",
        "pull_requests" => "Pull requests",
        "workflows" => "Workflows",
        "vulnerability_alerts" => "Dependabot alerts",
        "security_events" => "Code scanning alerts",
        "secret_scanning_alerts" => "Secret scanning alerts",
        other => other,
    };
    let level = if level == "write" {
        "Read and write"
    } else {
        "Read-only"
    };
    format!("{label}: {level}")
}

/// Title and body of an issue in `status`.
pub fn copy(row: &HealthIssueRow) -> (String, String) {
    let agent = row.agent_name.as_deref().unwrap_or("The agent");
    if row.status == "resolved" {
        return (
            "GitHub App permissions up to date".into(),
            "Nothing needs doing.".into(),
        );
    }
    let missing: Vec<String> = row
        .evidence
        .as_ref()
        .and_then(|e| e["missing"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|p| p.as_str())
        .map(permission_label)
        .collect();
    let list = if missing.is_empty() {
        "a permission it needs".to_string()
    } else {
        missing.join(", ")
    };
    (
        format!("{agent}'s GitHub App is missing permissions"),
        format!(
            "{agent}'s work needs {list}, which its GitHub App was never granted. Calls that need them fail with 403 until the App owner adds them in the App's settings on GitHub and the installation accepts."
        ),
    )
}

/// Read the installation's permissions from GitHub and store them, when
/// possible. Returns the scopes to compare against.
async fn live_scopes(
    db: &StorageBackend,
    encryption: Option<&EncryptionService>,
    github: &GitHubAppApi,
    app: &crate::storage::GitHubAppRow,
    connection: crate::storage::ActorConnectionRow,
) -> Option<String> {
    let Some(installation_id) = connection.installation_id else {
        return connection.scopes;
    };
    let credentials = match app_credentials(encryption, app) {
        Ok(credentials) => credentials,
        Err(_) => return connection.scopes,
    };
    let installation = match github.get_installation(&credentials, installation_id).await {
        Ok(installation) if installation.app_id == app.app_id => installation,
        Ok(_) => return connection.scopes,
        Err(error) => {
            tracing::warn!(error = %error.with_causes(), app_id = app.app_id, "Could not read a GitHub App installation");
            return connection.scopes;
        }
    };
    let scopes = scopes_from_permissions(&installation.permissions);
    if scopes != connection.scopes {
        let stored = db
            .upsert_actor_connection(CreateActorConnectionRow {
                actor_id: connection.actor_id,
                provider: connection.provider,
                connection_type: connection.connection_type,
                provider_user_id: connection.provider_user_id,
                provider_username: connection.provider_username,
                access_token_encrypted: connection.access_token_encrypted,
                refresh_token_encrypted: connection.refresh_token_encrypted,
                scopes: scopes.clone(),
                expires_at: connection.expires_at,
                installation_id: connection.installation_id,
                provider_metadata: connection.provider_metadata,
            })
            .await;
        if let Err(error) = stored {
            tracing::warn!(error = %error.with_causes(), "Could not store refreshed GitHub App permissions");
        }
    }
    scopes
}

/// Where the App's owner changes its permissions. The installation's account
/// type tells an organization's App from a personal one when the App lives on
/// the account it is installed on; otherwise the App's public page.
fn settings_url(
    web_url: &str,
    app: &crate::storage::GitHubAppRow,
    connection: &crate::storage::ActorConnectionRow,
) -> String {
    let account_type = connection
        .provider_metadata
        .as_ref()
        .and_then(|m| m["account_type"].as_str());
    match (
        app.owner_login.as_deref(),
        connection.provider_username.as_deref(),
    ) {
        (Some(owner), Some(account)) if owner.eq_ignore_ascii_case(account) => match account_type {
            Some("Organization") => app_settings_url(web_url, &app.slug, Some(owner)),
            Some("User") => app_settings_url(web_url, &app.slug, None),
            _ => app.html_url.clone(),
        },
        _ => app.html_url.clone(),
    }
}

/// One pass over every agent App installation.
pub async fn sweep(
    db: &StorageBackend,
    encryption: Option<&EncryptionService>,
    github: &GitHubAppApi,
) -> anyhow::Result<()> {
    let open = db.open_subject_health_issues(GITHUB_ACCESS).await?;
    let mut seen = Vec::new();
    for watched in db.agent_github_app_identities().await? {
        let identity = ActorId::from_uuid(watched.actor_id);
        let Some(connection) = db
            .get_actor_connection(identity, GITHUB_PROVIDER)
            .await?
            .filter(|c| c.connection_type == crate::github_apps::GITHUB_APP_CONNECTION_TYPE)
        else {
            continue;
        };
        let Some(app) = db
            .get_github_app_for_identity(watched.org_id, identity)
            .await?
        else {
            continue;
        };
        let url = settings_url(&github.endpoints().web_url, &app, &connection);
        let scopes = live_scopes(db, encryption, github, &app, connection).await;
        let needs =
            crate::domains::agents::github::identity_app_needs(db, watched.org_id, identity)
                .await
                .map_err(|error| anyhow::anyhow!("{error}"))?;
        let missing = missing_permissions(scopes.as_deref(), needs);
        if missing.is_empty() {
            continue;
        }
        let Some((public_id, name)) = db.agent_label(watched.agent_id).await? else {
            continue;
        };
        let subject = format!("github:{identity}");
        // A wider gap than people last heard about: tell them again.
        let resurface = open.iter().any(|issue| {
            issue.subject_id.as_deref() == Some(subject.as_str())
                && issue
                    .evidence
                    .as_ref()
                    .and_then(|e| e["missing"].as_array())
                    .is_some_and(|known| {
                        missing
                            .iter()
                            .any(|m| !known.iter().any(|k| k.as_str() == Some(m)))
                    })
        });
        let issue = SubjectHealthIssue {
            org_id: watched.org_id,
            code: GITHUB_ACCESS,
            subject_id: &subject,
            agent_id: Some(watched.agent_id),
            session_id: None,
            status: "open",
            evidence: serde_json::json!({
                "app": app.slug,
                "missing": missing,
                "settings_url": url,
            }),
            checked_at: Utc::now(),
        };
        let recipients = agent_recipients(db, watched.org_id, Some(watched.agent_id)).await;
        record(db, issue, recipients, Some((public_id, name)), resurface).await;
        seen.push((watched.org_id, subject));
    }
    for row in open {
        if !seen
            .iter()
            .any(|(org, id)| *org == row.org_id && Some(id.as_str()) == row.subject_id.as_deref())
        {
            resolve(db, &row).await?;
        }
    }
    Ok(())
}

/// Run [`sweep`] every 6 hours.
pub fn spawn_sweep(
    db: Arc<StorageBackend>,
    encryption: Option<Arc<EncryptionService>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let github = crate::github_apps::GitHubAppContext::from_env().api;
        loop {
            if let Err(error) = sweep(&db, encryption.as_deref(), &github).await {
                tracing::warn!(error = %error.with_causes(), "GitHub App access health sweep failed");
            }
            let jitter = Uuid::new_v4().as_u128() % 301;
            tokio::time::sleep(SWEEP_INTERVAL + Duration::from_secs(jitter as u64)).await;
        }
    })
}

/// The one step that fixes it, shown on the issue: update the App on GitHub.
pub fn fixer(row: &HealthIssueRow) -> Option<super::fixers::IssueFixer> {
    let evidence = row.evidence.as_ref()?;
    let href = evidence["settings_url"].as_str()?.to_string();
    let missing: Vec<String> = evidence["missing"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p.as_str())
        .map(permission_label)
        .collect();
    Some(super::fixers::IssueFixer {
        kind: "github.update_permissions".into(),
        label: "Update App permissions".into(),
        steps: vec![
            "Open the App's settings on GitHub (Permissions & events).".into(),
            format!("Set {}, then save.", missing.join(", ")),
            "Accept the new permissions on the installation (GitHub asks the account owner)."
                .into(),
            "Everruns reads the installation again within 6 hours, or when you press Check again."
                .into(),
        ],
        effect: "consent".into(),
        undoable: false,
        needs_provider_admin: true,
        // Only the App's owner can change it on GitHub; the card links the step.
        unavailable_reason: Some("Change the App's permissions on GitHub.".into()),
        unblock: Some(super::fixers::FixerUnblock {
            label: "Open App settings".into(),
            href,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(status: &str, evidence: serde_json::Value) -> HealthIssueRow {
        HealthIssueRow {
            id: Uuid::nil(),
            org_id: 1,
            channel_id: None,
            channel_public_id: None,
            agent_public_id: Some("agent_1".into()),
            agent_name: Some("Housekeeping".into()),
            code: GITHUB_ACCESS.into(),
            episode_id: Uuid::nil(),
            status: status.into(),
            missing_scopes: Vec::new(),
            error_code: None,
            channel_revision: None,
            first_detected_at: Utc::now(),
            last_checked_at: Utc::now(),
            subject_id: Some("github:x".into()),
            session_id: None,
            evidence: Some(evidence),
        }
    }

    #[test]
    fn copy_names_the_missing_permissions_in_githubs_words() {
        let (title, body) = copy(&row(
            "open",
            serde_json::json!({"missing": ["vulnerability_alerts:read", "workflows:write"]}),
        ));
        assert_eq!(title, "Housekeeping's GitHub App is missing permissions");
        assert!(
            body.contains("Dependabot alerts: Read-only, Workflows: Read and write"),
            "{body}"
        );
        assert_eq!(
            copy(&row("resolved", serde_json::json!({}))).0,
            "GitHub App permissions up to date"
        );
    }

    #[test]
    fn the_fixer_links_the_app_settings() {
        let url = "https://github.com/organizations/acme/settings/apps/hk";
        let card = fixer(&row(
            "open",
            serde_json::json!({"missing": ["vulnerability_alerts:read"], "settings_url": url}),
        ))
        .unwrap();
        assert_eq!(card.unblock.unwrap().href, url);
        assert!(card.steps[1].contains("Dependabot alerts: Read-only"));
        assert!(fixer(&row("open", serde_json::json!({"missing": []}))).is_none());
    }

    fn app(owner: Option<&str>) -> crate::storage::GitHubAppRow {
        crate::storage::GitHubAppRow {
            id: Uuid::nil(),
            org_id: 1,
            actor_id: ActorId::from_uuid(Uuid::nil()),
            app_id: 1,
            slug: "hk".into(),
            name: "hk".into(),
            html_url: "https://github.com/apps/hk".into(),
            owner_login: owner.map(str::to_string),
            client_id: None,
            client_secret_encrypted: None,
            private_key_encrypted: Vec::new(),
            webhook_secret_encrypted: None,
            created_by_user_id: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    fn connection(account: &str, account_type: &str) -> crate::storage::ActorConnectionRow {
        crate::storage::ActorConnectionRow {
            id: Uuid::nil(),
            actor_id: ActorId::from_uuid(Uuid::nil()),
            provider: "github".into(),
            owner_scope: "actor".into(),
            name: None,
            connection_type: "github_app".into(),
            provider_user_id: None,
            provider_username: Some(account.into()),
            access_token_encrypted: None,
            refresh_token_encrypted: None,
            scopes: None,
            expires_at: None,
            installation_id: Some(1),
            provider_metadata: Some(serde_json::json!({"account_type": account_type})),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn settings_url_follows_the_installation_account() {
        let web = "https://github.com";
        assert_eq!(
            settings_url(web, &app(Some("acme")), &connection("acme", "Organization")),
            "https://github.com/organizations/acme/settings/apps/hk"
        );
        assert_eq!(
            settings_url(web, &app(Some("mike")), &connection("mike", "User")),
            "https://github.com/settings/apps/hk"
        );
        assert_eq!(
            settings_url(web, &app(Some("mike")), &connection("acme", "Organization")),
            "https://github.com/apps/hk"
        );
    }
}
