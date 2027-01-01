//! Credential-only Daytona operations for the orphaned managed sandbox scan.
//!
//! Decision: these go through the generated Daytona client against the default
//! Daytona API. The scan has no Session, so it has no `provider_config` and
//! cannot honour a custom `api_base`; the server leaves accounts used with a
//! custom endpoint out of the scan rather than send their key elsewhere.

use std::collections::BTreeMap;

use crate::daytona::api::management::types::SandboxListItem;
use crate::daytona::client::DaytonaClient;
use everruns_contracts::session_sandbox::{OwnedSandbox, ProviderSandboxView, SandboxAdminError};

/// Daytona states that hold no compute. A sandbox in one of these needs no
/// stop, only the eventual delete.
const INACTIVE_STATES: &[&str] = &[
    "paused",
    "stopped",
    "stopping",
    "archived",
    "archiving",
    "error",
    "build_failed",
];
/// States of a sandbox that is gone or going; never reported.
const GONE_STATES: &[&str] = &["destroyed", "destroying"];

fn is_not_found(err: &str) -> bool {
    err.contains("404 Not Found") || err.contains("(404)") || err.contains("statusCode\":404")
}

fn owned(listed: SandboxListItem) -> Option<OwnedSandbox> {
    let state = listed
        .state
        .map(|state| state.0)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if GONE_STATES.contains(&state.as_str()) {
        return None;
    }
    Some(OwnedSandbox {
        external_id: listed.id.filter(|id| !id.is_empty())?,
        labels: listed.labels.unwrap_or_default().into_iter().collect(),
        active: !INACTIVE_STATES.contains(&state.as_str()),
        state,
        created_at: listed
            .created_at
            .as_deref()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .map(|at| at.with_timezone(&chrono::Utc)),
    })
}

/// `GET /sandbox?labels=<json>`: every sandbox of the account carrying all of
/// `labels`, across every page.
pub async fn list_owned(
    client: &DaytonaClient,
    labels: &BTreeMap<String, String>,
) -> Result<Vec<OwnedSandbox>, SandboxAdminError> {
    let filter = serde_json::to_string(labels)
        .map_err(|e| SandboxAdminError::Provider(format!("Invalid label filter: {e}")))?;
    let mut result = Vec::new();
    if client.prefers_v2() {
        let listed = client
            .v2()
            .map_err(SandboxAdminError::Provider)?
            .search_sandboxes(&filter)
            .await
            .map_err(SandboxAdminError::Provider)?;
        result.extend(
            listed
                .into_iter()
                .filter_map(|sandbox| {
                    let state = super::v2::state(&sandbox.status);
                    let labels = sandbox.labels.unwrap_or_default();
                    // Recheck containment locally; a stale search cannot broaden
                    // the credential-only orphan scan's ownership filter.
                    if GONE_STATES.contains(&state.as_str())
                        || !super::v2::is_sandbox_id(&sandbox.id)
                        || !labels
                            .iter()
                            .any(|(key, value)| key == "everruns" && value == "true")
                    {
                        return None;
                    }
                    Some(OwnedSandbox {
                        external_id: sandbox.id,
                        labels,
                        active: !INACTIVE_STATES.contains(&state.as_str()),
                        state,
                        created_at: timestamp(sandbox.created_at.as_deref()),
                    })
                })
                .filter(|sandbox| {
                    labels
                        .iter()
                        .all(|(key, value)| sandbox.labels.get(key) == Some(value))
                }),
        );
    }
    match client.list_sandboxes_by_labels(&filter).await {
        Ok(items) => result.extend(items.into_iter().filter_map(owned)),
        // v2-only API keys may have no old account. Do not suppress other
        // failures or return a partial list for an unavailable legacy API.
        Err(error)
            if client.prefers_v2()
                && (error.contains("401 Unauthorized")
                    || error.contains("403 Forbidden")
                    || error.contains("410 Gone")) => {}
        Err(error) => return Err(SandboxAdminError::Provider(error)),
    }
    Ok(result)
}

pub async fn stop(client: &DaytonaClient, external_id: &str) -> Result<(), SandboxAdminError> {
    match client.stop_sandbox(external_id).await {
        Err(err) if !is_not_found(&err) => Err(SandboxAdminError::Provider(err)),
        _ => Ok(()),
    }
}

pub async fn delete(client: &DaytonaClient, external_id: &str) -> Result<(), SandboxAdminError> {
    match client.delete_sandbox(external_id).await {
        Err(err) if !is_not_found(&err) => Err(SandboxAdminError::Provider(err)),
        _ => Ok(()),
    }
}

fn timestamp(at: Option<&str>) -> Option<chrono::DateTime<chrono::Utc>> {
    at.and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .map(|at| at.with_timezone(&chrono::Utc))
}

fn minutes(value: Option<f64>) -> Option<i64> {
    value.map(|v| v.round() as i64)
}

/// The allowlisted view of one Daytona sandbox. The record also carries the
/// agent's `env`, the egress proxy URL with its credential and the toolbox
/// URL; none of them is copied.
pub(crate) fn view(
    sandbox: crate::daytona::api::management::types::Sandbox,
) -> ProviderSandboxView {
    let state = sandbox
        .state
        .map(|state| state.0)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut details = BTreeMap::new();
    let mut put = |key: &str, value: Option<String>| {
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            details.insert(key.to_string(), value);
        }
    };
    put("cpu", sandbox.cpu.map(|v| v.to_string()));
    put("memory_gb", sandbox.memory.map(|v| v.to_string()));
    put("disk_gb", sandbox.disk.map(|v| v.to_string()));
    put("gpu", sandbox.gpu.map(|v| v.to_string()));
    put("target", sandbox.target);
    put("snapshot", sandbox.snapshot);
    put("runner_id", sandbox.runner_id);
    ProviderSandboxView {
        external_id: sandbox.id.unwrap_or_default(),
        exists: !GONE_STATES.contains(&state.as_str()),
        active: Some(
            !INACTIVE_STATES.contains(&state.as_str()) && !GONE_STATES.contains(&state.as_str()),
        ),
        state,
        desired_state: sandbox.desired_state.map(|s| s.0.to_ascii_lowercase()),
        error: sandbox.error_reason.filter(|e| !e.is_empty()),
        recoverable: sandbox.recoverable,
        created_at: timestamp(sandbox.created_at.as_deref()),
        updated_at: timestamp(sandbox.updated_at.as_deref()),
        last_activity_at: timestamp(sandbox.last_activity_at.as_deref()),
        auto_stop_minutes: minutes(sandbox.auto_stop_interval),
        auto_archive_minutes: minutes(sandbox.auto_archive_interval),
        auto_delete_minutes: minutes(sandbox.auto_delete_interval),
        ends_at: None,
        labels: ProviderSandboxView::everruns_labels(sandbox.labels.unwrap_or_default()),
        details,
    }
}

/// `GET /sandbox/{id}`: what Daytona reports about one sandbox.
pub async fn describe(
    client: &DaytonaClient,
    external_id: &str,
) -> Result<ProviderSandboxView, SandboxAdminError> {
    if client.prefers_v2() && super::v2::is_sandbox_id(external_id) {
        let sandbox = match client
            .v2()
            .map_err(SandboxAdminError::Provider)?
            .sandbox(external_id)
            .await
        {
            Ok(sandbox) => sandbox,
            Err(error) if is_not_found(&error) => {
                return Ok(ProviderSandboxView::missing(external_id));
            }
            Err(error) => return Err(SandboxAdminError::Provider(error)),
        };
        let state = super::v2::state(&sandbox.status);
        let mut details = BTreeMap::new();
        if let Some(cpu) = sandbox.cpu {
            details.insert("cpu".to_string(), cpu.to_string());
        }
        if let Some(memory) = sandbox.memory_mib {
            details.insert("memory_mib".to_string(), memory.to_string());
        }
        if let Some(disk) = sandbox.disk_mib {
            details.insert("disk_mib".to_string(), disk.to_string());
        }
        if let Some(image) = sandbox.image_ref {
            details.insert("image".to_string(), image);
        }
        return Ok(ProviderSandboxView {
            external_id: sandbox.id,
            exists: !GONE_STATES.contains(&state.as_str()),
            active: Some(
                !INACTIVE_STATES.contains(&state.as_str())
                    && !GONE_STATES.contains(&state.as_str()),
            ),
            state,
            desired_state: None,
            error: None,
            recoverable: None,
            created_at: timestamp(sandbox.created_at.as_deref()),
            updated_at: timestamp(sandbox.updated_at.as_deref()),
            last_activity_at: timestamp(sandbox.last_activity_at.as_deref()),
            auto_stop_minutes: None,
            auto_archive_minutes: None,
            auto_delete_minutes: None,
            ends_at: None,
            labels: ProviderSandboxView::everruns_labels(sandbox.labels.unwrap_or_default()),
            details,
        });
    }
    match client.get_sandbox_record(external_id).await {
        Ok(sandbox) => Ok(view(sandbox)),
        Err(err) if is_not_found(&err) => Ok(ProviderSandboxView::missing(external_id)),
        Err(err) => Err(SandboxAdminError::Provider(err)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn client(server: &MockServer) -> DaytonaClient {
        DaytonaClient::with_base_urls("key".to_string(), server.uri(), server.uri())
    }

    fn filter() -> BTreeMap<String, String> {
        BTreeMap::from([
            ("everruns".to_string(), "true".to_string()),
            ("everruns.managed".to_string(), "true".to_string()),
        ])
    }

    #[tokio::test]
    async fn lists_by_label_json_and_maps_state() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/sandbox"))
            .and(header("authorization", "Bearer key"))
            .and(query_param(
                "labels",
                r#"{"everruns":"true","everruns.managed":"true"}"#,
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "items": [
                    {"id": "sb-1", "state": "started", "createdAt": "2026-10-01T10:00:00.000Z",
                     "labels": {"everruns": "true", "everruns.managed": "true", "everruns.org_id": "org_1"}},
                    {"id": "sb-2", "state": "stopped", "labels": {"everruns": "true"}},
                    {"id": "sb-3", "state": "destroyed", "labels": {}}
                ],
                "nextCursor": null
            })))
            .expect(1)
            .mount(&server)
            .await;

        let listed = list_owned(&client(&server), &filter()).await.unwrap();
        assert_eq!(listed.len(), 2, "destroyed sandboxes are not reported");
        assert_eq!(listed[0].external_id, "sb-1");
        assert!(listed[0].active);
        assert_eq!(listed[0].labels["everruns.org_id"], "org_1");
        assert_eq!(
            listed[0].created_at.unwrap().to_rfc3339(),
            "2026-10-01T10:00:00+00:00"
        );
        assert_eq!(listed[1].state, "stopped");
        assert!(!listed[1].active);
        assert!(listed[1].created_at.is_none());
    }

    // The orphan scan must see every page: an account with more sandboxes than
    // one page holds would otherwise hide the rest from cleanup.
    #[tokio::test]
    async fn follows_next_cursor_across_pages_and_surfaces_errors() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/sandbox"))
            .and(query_param("cursor", "page-2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "items": [{"id": "sb-2", "state": "started", "labels": {}}],
                "nextCursor": null
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/sandbox"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "items": [{"id": "sb-1", "state": "started", "labels": {}}],
                "nextCursor": "page-2"
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/sandbox"))
            .respond_with(ResponseTemplate::new(401).set_body_string("unauthorized"))
            .mount(&server)
            .await;

        let client = client(&server);
        let listed = list_owned(&client, &filter()).await.unwrap();
        let ids: Vec<_> = listed.iter().map(|s| s.external_id.as_str()).collect();
        assert_eq!(ids, ["sb-1", "sb-2"]);
        assert!(matches!(
            list_owned(&client, &filter()).await,
            Err(SandboxAdminError::Provider(message)) if message.contains("401")
        ));
    }

    #[tokio::test]
    async fn stop_and_delete_treat_missing_sandbox_as_done() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/sandbox/sb-1/stop"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/sandbox/sb-gone"))
            .respond_with(ResponseTemplate::new(404).set_body_string("not found"))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/sandbox/sb-err"))
            .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
            .mount(&server)
            .await;

        let client = client(&server);
        stop(&client, "sb-1").await.unwrap();
        delete(&client, "sb-gone").await.unwrap();
        assert!(delete(&client, "sb-err").await.is_err());
    }

    // Daytona's record carries the agent's env, the egress proxy URL with its
    // credential and the toolbox URL; describe must copy none of them.
    #[tokio::test]
    async fn describe_reports_lifecycle_and_never_copies_secrets() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/sandbox/dtn-1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "dtn-1", "organizationId": "org", "name": "dtn-1", "user": "daytona",
                "state": "stopped", "desiredState": "stopped",
                "errorReason": null, "recoverable": false,
                "cpu": 2, "gpu": 0, "memory": 4, "disk": 10, "target": "us",
                "public": false, "snapshot": "everruns-base",
                "autoStopInterval": 15, "autoArchiveInterval": 10080, "autoDeleteInterval": -1,
                "createdAt": "2026-11-09T02:00:00.000Z", "updatedAt": "2026-11-09T02:25:00.000Z",
                "lastActivityAt": "2026-11-09T02:10:00.000Z",
                "env": {"OPENAI_API_KEY": "sk-env-secret-value-1234567890"},
                "outboundProxyUrl": "https://user:proxy-secret@egress.example.com",
                "toolboxProxyUrl": "https://toolbox-secret.example.com",
                "labels": {"everruns": "true", "everruns.org_id": "org_1", "team": "x"}
            })))
            .expect(1)
            .mount(&server)
            .await;

        let view = describe(&client(&server), "dtn-1").await.unwrap();
        assert!(view.exists);
        assert_eq!(view.state, "stopped");
        assert_eq!(view.active, Some(false));
        assert_eq!(view.auto_stop_minutes, Some(15));
        assert_eq!(
            view.labels.len(),
            2,
            "only everruns labels: {:?}",
            view.labels
        );
        assert_eq!(
            view.last_activity_at.unwrap().to_rfc3339(),
            "2026-11-09T02:10:00+00:00"
        );
        let text = serde_json::to_string(&view).unwrap();
        for secret in [
            "sk-env-secret",
            "proxy-secret",
            "toolbox-secret",
            "OPENAI_API_KEY",
        ] {
            assert!(!text.contains(secret), "{secret} leaked: {text}");
        }
    }

    #[tokio::test]
    async fn describe_reports_a_missing_sandbox() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/sandbox/gone"))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({
                "statusCode": 404, "message": "Sandbox not found"
            })))
            .mount(&server)
            .await;
        let view = describe(&client(&server), "gone").await.unwrap();
        assert!(!view.exists);
        assert_eq!(view.external_id, "gone");
    }
}
