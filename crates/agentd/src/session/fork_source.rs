//! Private, bounded source reads for an install's fork coordinator.
use everruns_contracts::error_causes::LogFault as _;
use std::collections::BTreeMap;
use std::ops::Bound::{Excluded, Unbounded};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{
    Json, Router,
    routing::{get, post},
};
use everruns_contracts::typed_id::SessionId;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::Lookup;
use crate::node::Node;
use crate::state::{Placement, SessionState};

type ApiError = (StatusCode, String);
pub(crate) const PAGE_BYTES: usize = 1 << 20;
const PAGE_ITEMS: usize = 128;

/// Local log indices are meaningful only within this exact history/placement.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SourceVersion {
    pub shard: crate::state::ShardId,
    pub incarnation: u64,
    pub generation: u64,
    pub branch: u64,
    pub revision: u64,
}

impl SourceVersion {
    fn of(state: &SessionState, shard: crate::state::ShardId, incarnation: u64) -> Self {
        Self {
            shard,
            incarnation,
            generation: state.generation,
            branch: state.branch,
            revision: state.state_revision,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Metadata {
    pub version: SourceVersion,
    pub head: i32,
    pub agent: String,
    pub definition: Value,
    pub binding: everruns::hosting::SessionBinding,
    pub configuration: everruns::hosting::spi::session_commands::SessionConfiguration,
    pub tenant: String,
    pub labels: BTreeMap<String, String>,
    pub agent_ref: Option<String>,
    pub memory: Vec<String>,
    pub servers: crate::platform::Servers,
    pub owner: Option<String>,
    pub record: crate::session_record::SessionRecord,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Page {
    pub version: SourceVersion,
    pub metadata: Option<Metadata>,
    pub items: Vec<(String, Value)>,
    pub more: bool,
    pub next: Option<String>,
}

#[derive(Default, Deserialize)]
struct SourceQuery {
    #[serde(default)]
    section: String,
    #[serde(default)]
    after: Option<String>,
    version: Option<SourceVersion>,
}

pub(crate) fn router(node: Arc<Node>) -> Router {
    Router::new()
        .route("/shard/sessions/{session}/fork-source", post(source))
        .route("/shard/sessions/{session}/fork-receipt", get(receipt))
        .route("/shard/orgs/{org}/fork-config/{session}", post(scoped))
        .with_state(node)
}

fn refused(status: StatusCode, reason: impl ToString) -> ApiError {
    (status, reason.to_string())
}

fn page<T: Serialize>(map: &BTreeMap<String, T>, after: Option<&str>) -> Result<Page, ApiError> {
    page_where(map, after, |_| true)
}

fn page_where<T: Serialize>(
    map: &BTreeMap<String, T>,
    after: Option<&str>,
    keep: impl Fn(&str) -> bool,
) -> Result<Page, ApiError> {
    let mut page = Page::default();
    let mut bytes = 0;
    let lower = after.map_or(Unbounded, |after| Excluded(after.to_owned()));
    for (scanned, (key, item)) in map.range((lower, Unbounded)).enumerate() {
        if key.len() > PAGE_BYTES {
            return Err(refused(
                StatusCode::PAYLOAD_TOO_LARGE,
                "fork cursor exceeds page budget",
            ));
        }
        if scanned == PAGE_ITEMS {
            page.more = true;
            break;
        }
        if keep(key) {
            let size = crate::payload::encoded_len(&(key, item));
            if size > PAGE_BYTES {
                return Err(refused(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "fork source item exceeds page budget",
                ));
            }
            if bytes + size > PAGE_BYTES {
                page.more = true;
                break;
            }
            bytes += size;
            page.items.push((
                key.clone(),
                serde_json::to_value(item)
                    .log_fault("serialize fork source")
                    .map_err(|_| {
                        refused(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "fork source is not serializable",
                        )
                    })?,
            ));
        }
        // An empty filtered page still advances without scanning the org's
        // entire credential catalog under its state lock.
        page.next = Some(key.clone());
    }
    Ok(page)
}

fn capture(
    state: &SessionState,
    query: &SourceQuery,
    shard: crate::state::ShardId,
    incarnation: u64,
) -> Result<Page, ApiError> {
    let version = SourceVersion::of(state, shard, incarnation);
    if state.placement != Placement::Live || state.importing {
        return Err(refused(
            StatusCode::CONFLICT,
            "parent is moving or being imported",
        ));
    }
    if query.version.is_some_and(|expected| expected != version) {
        return Err(refused(
            StatusCode::CONFLICT,
            "parent changed while reading fork; retry",
        ));
    }
    let mut result = match query.section.as_str() {
        "files" => page(&state.files.entries, query.after.as_deref())?,
        "values" => page(&state.authority.values, query.after.as_deref())?,
        "secrets" => page(&state.authority.secrets, query.after.as_deref())?,
        "" | "metadata" => {
            let metadata = Metadata {
                version,
                head: state.last_sequence().unwrap_or(0),
                agent: state.agent.clone(),
                definition: (*state.definition).clone(),
                binding: state.authority.binding.clone().ok_or_else(|| {
                    refused(StatusCode::CONFLICT, "parent has no executable binding")
                })?,
                configuration: serde_json::from_value(state.authority.configuration()).map_err(
                    |_| refused(StatusCode::CONFLICT, "parent configuration is invalid"),
                )?,
                tenant: state.tenant.clone().ok_or_else(|| {
                    refused(
                        StatusCode::NOT_FOUND,
                        "parent does not belong to this install",
                    )
                })?,
                labels: state.labels.clone(),
                agent_ref: state.platform.agent_ref.clone(),
                memory: state.platform.memory.clone(),
                servers: state.platform.servers.clone(),
                owner: state.platform.owner.clone(),
                record: state.record.clone(),
            };
            if crate::payload::encoded_len(&metadata) > PAGE_BYTES {
                return Err(refused(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "parent definition exceeds fork metadata budget",
                ));
            }
            Page {
                metadata: Some(metadata),
                ..Default::default()
            }
        }
        _ => {
            return Err(refused(
                StatusCode::BAD_REQUEST,
                "invalid fork source section",
            ));
        }
    };
    result.version = version;
    Ok(result)
}

async fn barrier(node: &Node) -> Result<(), ApiError> {
    crate::api_files::read_barrier(node)
        .await
        .map_err(|_| refused(StatusCode::SERVICE_UNAVAILABLE, "fork replica is not ready"))?;
    if node.shared.state.read().active_protocol_version() < crate::session::fork::PROTOCOL {
        return Err(refused(
            StatusCode::CONFLICT,
            "finalize shard protocol four before forking",
        ));
    }
    Ok(())
}

async fn source(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Json(query): Json<SourceQuery>,
) -> Result<Json<Lookup<Page>>, ApiError> {
    let id = crate::gateway::parse(&session)?;
    barrier(&node).await?;
    if query
        .after
        .as_ref()
        .is_some_and(|after| after.len() > PAGE_BYTES)
    {
        return Err(refused(
            StatusCode::BAD_REQUEST,
            "fork source cursor is too long",
        ));
    }
    if query.section == "files" {
        node.shared.load_files(id).await.map_err(|_| {
            refused(
                StatusCode::SERVICE_UNAVAILABLE,
                "parent workspace is unavailable",
            )
        })?;
    }
    // Token and session image come from the same lock acquisition: a restore
    // or placement change cannot pair old context with new session contents.
    let state = node.shared.state.read();
    Ok(Json(match state.sessions.get(&id) {
        Some(parent) => Lookup::Here(capture(parent, &query, node.cfg.shard, state.incarnation)?),
        None => match state.forwarded.get(&id) {
            Some(left) => Lookup::Moved { shard: left.shard },
            None => Lookup::Missing,
        },
    }))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ReceiptState {
    pub record: Option<Value>,
    pub placement: Placement,
    pub importing: bool,
    pub generation: u64,
}

async fn receipt(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
) -> Result<Json<Lookup<ReceiptState>>, ApiError> {
    let id = crate::gateway::parse(&session)?;
    barrier(&node).await?;
    Ok(Json(crate::api::lookup(&node, id, |state| ReceiptState {
        record: state
            .authority
            .records
            .get(crate::session::fork::RECEIPT)
            .cloned(),
        placement: state.placement,
        importing: state.importing,
        generation: state.generation,
    })))
}

/// Only records in the source session's scope leave this trusted route.
/// The complete org configuration never gets copied to the coordinator.
async fn scoped(
    State(node): State<Arc<Node>>,
    Path((org, session)): Path<(String, String)>,
    Json(query): Json<SourceQuery>,
) -> Result<Json<Page>, ApiError> {
    let id = crate::gateway::parse(&session)?;
    barrier(&node).await?;
    let state = node.shared.state.read();
    let config = state
        .orgs
        .orgs
        .get(&org)
        .ok_or_else(|| refused(StatusCode::NOT_FOUND, "parent group not found"))?;
    Ok(Json(credential_page(
        config,
        &query,
        id,
        node.cfg.shard,
        state.incarnation,
    )?))
}

fn credential_page(
    config: &crate::control::OrgConfig,
    query: &SourceQuery,
    id: SessionId,
    shard: crate::state::ShardId,
    incarnation: u64,
) -> Result<Page, ApiError> {
    let suffix = format!("@{}", crate::install::session_scope(&id.to_string()));
    if config.stopped() {
        return Err(refused(StatusCode::CONFLICT, "parent group is stopped"));
    }
    let version = SourceVersion {
        shard,
        incarnation,
        revision: config.credential_revision,
        ..Default::default()
    };
    if query.version.is_some_and(|expected| expected != version) {
        return Err(refused(
            StatusCode::CONFLICT,
            "group credentials changed while reading fork; retry",
        ));
    }
    if query
        .after
        .as_ref()
        .is_some_and(|after| after.len() > PAGE_BYTES)
    {
        return Err(refused(
            StatusCode::BAD_REQUEST,
            "fork credential cursor is too long",
        ));
    }
    let mut result = match query.section.as_str() {
        "secrets" => page_where(&config.secrets, query.after.as_deref(), |name| {
            name.ends_with(&suffix)
        })?,
        "connections" => page_where(&config.connections, query.after.as_deref(), |name| {
            name.ends_with(&suffix) && name != crate::session::fork::credential_receipt_id(id)
        })?,
        _ => {
            return Err(refused(
                StatusCode::BAD_REQUEST,
                "invalid credential section",
            ));
        }
    };
    result.version = version;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn pages_use_exclusive_cursors_and_refuse_oversized_items() {
        let values =
            BTreeMap::from_iter((0..257).map(|i| (format!("key-{i:04}"), "value".to_owned())));
        let first = page(&values, None).unwrap();
        assert_eq!(first.items.len(), 128);
        assert!(first.more);
        let second = page(&values, Some(&first.items.last().unwrap().0)).unwrap();
        assert_eq!(second.items.len(), 128);
        assert!(second.more);
        let third = page(&values, Some(&second.items.last().unwrap().0)).unwrap();
        assert_eq!(third.items.len(), 1);
        assert!(!third.more);
        let huge = BTreeMap::from([("huge".into(), json!("a".repeat(PAGE_BYTES + 1)))]);
        assert_eq!(
            page(&huge, None).unwrap_err().0,
            StatusCode::PAYLOAD_TOO_LARGE
        );
    }
}

#[cfg(test)]
mod revision_tests {
    use super::*;
    use crate::authority::{Holder, WriteOp};
    use crate::state::{Command, ShardState};

    #[test]
    fn source_revision_catches_storage_changes_without_any_new_event() {
        let id = SessionId::new();
        let mut parent = SessionState {
            state_revision: 5,
            ..Default::default()
        };
        parent.authority.fence = 1;
        parent.authority.holder = Some(Holder {
            name: "executor".into(),
            node: 1,
            fence: 1,
            expires_ms: 1000,
        });
        parent.authority.values.insert("value".into(), "old".into());
        let query = SourceQuery {
            section: "values".into(),
            after: None,
            version: Some(SourceVersion::of(&parent, 0, 0)),
        };
        assert_eq!(capture(&parent, &query, 0, 0).unwrap().items[0].1, "old");
        let head = parent.last_sequence();
        let mut shard = ShardState {
            active_protocol_version: crate::session::fork::PROTOCOL,
            ..Default::default()
        };
        shard.sessions.insert(id, parent);
        shard.last_applied = Some(crate::types::LogId::new(
            openraft::CommittedLeaderId::new(1, 1),
            6,
        ));
        shard.apply(
            Command::Write {
                session: id,
                fence: 1,
                change: WriteOp::SetValue {
                    key: "value".into(),
                    value: "new".into(),
                },
                now_ms: 100,
            },
            &mut Vec::new(),
        );
        let parent = &shard.sessions[&id];
        assert_eq!(parent.last_sequence(), head);
        assert_eq!(parent.state_revision, 6);
        assert_eq!(parent.authority.values["value"], "new");
        assert_eq!(
            capture(parent, &query, 0, 0).unwrap_err().0,
            StatusCode::CONFLICT
        );
    }

    #[test]
    fn equal_local_indices_cannot_reuse_a_snapshot_after_move_restore_or_revert() {
        let parent = SessionState {
            generation: 2,
            branch: 3,
            state_revision: 7,
            ..Default::default()
        };
        let expected = SourceVersion::of(&parent, 1, 4);
        let query = SourceQuery {
            section: "values".into(),
            version: Some(expected),
            ..Default::default()
        };
        assert!(capture(&parent, &query, 1, 4).is_ok());
        // A destination can import at index6 and mutate storage at index7,
        // equal to the source's old index. Generation still distinguishes it.
        let mut moved = parent.clone();
        moved.generation += 1;
        moved.authority.values.insert("later".into(), "new".into());
        assert_eq!(
            capture(&moved, &query, 2, 4).unwrap_err().0,
            StatusCode::CONFLICT
        );
        // Even a move back to the original shard cannot reuse the old token.
        assert_eq!(
            capture(&moved, &query, 1, 4).unwrap_err().0,
            StatusCode::CONFLICT
        );
        let mut reverted = parent.clone();
        reverted.branch += 1;
        assert_eq!(
            capture(&reverted, &query, 1, 4).unwrap_err().0,
            StatusCode::CONFLICT
        );
        assert_eq!(
            capture(&parent, &query, 1, 5).unwrap_err().0,
            StatusCode::CONFLICT
        );
        assert_eq!(
            capture(&parent, &query, 2, 4).unwrap_err().0,
            StatusCode::CONFLICT
        );
    }

    #[test]
    fn filtered_credential_pages_advance_even_when_no_record_matches() {
        let entries =
            BTreeMap::from_iter((0..256).map(|i| (format!("key-{i:04}"), "ciphertext".to_owned())));
        let first = page_where(&entries, None, |_| false).unwrap();
        assert!(first.items.is_empty());
        assert!(first.more);
        let second = page_where(&entries, first.next.as_deref(), |_| false).unwrap();
        assert!(second.items.is_empty());
        assert!(!second.more);
        assert!(second.next > first.next);
    }
}

#[cfg(test)]
mod credential_revision_tests {
    use super::*;
    use crate::dp::{SealedSecret, SecretSource};
    use crate::secrets::SecretOp;
    use crate::state::{Command, ShardState};

    fn first(shard: &ShardState, session: SessionId) -> Page {
        credential_page(
            &shard.orgs.orgs["group"],
            &SourceQuery {
                section: "secrets".into(),
                ..Default::default()
            },
            session,
            0,
            shard.incarnation,
        )
        .unwrap()
    }

    #[test]
    fn refreshed_secrets_and_scoped_cleanup_invalidate_pages_without_cp_version_changes() {
        let session = SessionId::new();
        let suffix = format!("@{}", crate::install::session_scope(&session.to_string()));
        let mut shard = ShardState {
            active_protocol_version: crate::session::fork::PROTOCOL,
            ..Default::default()
        };
        let config = shard.orgs.orgs.entry("group".into()).or_default();
        config.applied_version = 3;
        for i in 0..129 {
            let id = format!("secret-{i:03}{suffix}");
            config.secrets.insert(
                id.clone(),
                SealedSecret {
                    secret_id: id,
                    revision: 1,
                    ciphertext: "old ciphertext".into(),
                    nonce: "n".into(),
                    data_key_id: "key".into(),
                    source: SecretSource::Stored,
                },
            );
        }
        let id = format!("secret-000{suffix}");
        shard.apply(
            Command::Secret {
                org: "group".into(),
                now_ms: 100,
                request: SecretOp::Lease {
                    secret_id: id.clone(),
                    holder: "holder".into(),
                    revision: 1,
                },
            },
            &mut Vec::new(),
        );
        let page = first(&shard, session);
        assert_eq!(page.items.len(), 128);
        assert!(page.more);
        let query = SourceQuery {
            section: "secrets".into(),
            after: page.next,
            version: Some(page.version),
        };
        let mut refreshed = shard.orgs.orgs["group"].secrets[&id].clone();
        refreshed.revision = 2;
        refreshed.ciphertext = "new ciphertext".into();
        shard.apply(
            Command::Secret {
                org: "group".into(),
                now_ms: 101,
                request: SecretOp::Refreshed {
                    holder: "holder".into(),
                    secret: refreshed,
                },
            },
            &mut Vec::new(),
        );
        let config = &shard.orgs.orgs["group"];
        assert_eq!(config.applied_version, 3);
        assert_eq!(config.secrets[&id].ciphertext, "new ciphertext");
        assert_eq!(
            credential_page(config, &query, session, 0, 0)
                .unwrap_err()
                .0,
            StatusCode::CONFLICT
        );
        let page = first(&shard, session);
        let query = SourceQuery {
            section: "secrets".into(),
            after: page.next,
            version: Some(page.version),
        };
        shard.apply(
            Command::DeleteScopedRecords {
                org: "group".into(),
                session,
                names: vec![crate::scoped_records::ScopedName {
                    connection: false,
                    id: id.clone(),
                }],
            },
            &mut Vec::new(),
        );
        let config = &shard.orgs.orgs["group"];
        assert_eq!(config.applied_version, 3);
        assert!(!config.secrets.contains_key(&id));
        assert_eq!(
            credential_page(config, &query, session, 0, 0)
                .unwrap_err()
                .0,
            StatusCode::CONFLICT
        );
    }

    #[test]
    fn unrelated_org_commands_do_not_invalidate_a_source_and_counter_exhaustion_fences_writes() {
        let session = SessionId::new();
        let mut shard = ShardState {
            active_protocol_version: crate::session::fork::PROTOCOL,
            ..Default::default()
        };
        shard.orgs.orgs.entry("group".into()).or_default();
        shard.orgs.orgs.entry("other".into()).or_default();
        let original = first(&shard, session).version;
        let write = |org: &str| Command::Secret {
            org: org.into(),
            now_ms: 1,
            request: SecretOp::Refreshed {
                holder: "h".into(),
                secret: SealedSecret {
                    secret_id: "missing".into(),
                    revision: 1,
                    ciphertext: "c".into(),
                    nonce: "n".into(),
                    data_key_id: "key".into(),
                    source: SecretSource::Stored,
                },
            },
        };
        shard.apply(write("other"), &mut Vec::new());
        assert_eq!(first(&shard, session).version, original);
        shard
            .orgs
            .orgs
            .get_mut("group")
            .unwrap()
            .credential_revision = u64::MAX;
        let before = serde_json::to_value(&shard).unwrap();
        assert!(matches!(
            shard.apply(write("group"), &mut Vec::new()),
            crate::state::Response::Rejected { .. }
        ));
        assert_eq!(serde_json::to_value(&shard).unwrap(), before);
        shard.active_protocol_version = 3;
        shard
            .orgs
            .orgs
            .get_mut("group")
            .unwrap()
            .credential_revision = 0;
        shard.apply(write("group"), &mut Vec::new());
        let config = &shard.orgs.orgs["group"];
        assert_eq!(config.credential_revision, 0);
        assert!(
            serde_json::to_value(config)
                .unwrap()
                .get("credential_revision")
                .is_none()
        );
    }
}
