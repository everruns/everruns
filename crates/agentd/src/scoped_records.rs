//! Bounded cleanup of group-config credentials scoped to a deleted session.

use std::collections::BTreeMap;
use std::ops::Bound::{Excluded, Unbounded};
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use everruns_contracts::typed_id::SessionId;
use serde::{Deserialize, Serialize};

use crate::gateway::Gateway;
use crate::node::Node;
use crate::state::{Command, Response, ShardState};

type ApiError = (StatusCode, String);
const SCAN: usize = 2048;
const REMOVE: usize = 128;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScopedName {
    pub connection: bool,
    pub id: String,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Cursor {
    #[serde(default)]
    pub kind: u8,
    pub after: Option<String>,
}
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Page {
    names: Vec<ScopedName>,
    next: Option<Cursor>,
}
fn suffix(session: SessionId) -> String {
    format!("@{}", crate::install::session_scope(&session.to_string()))
}

impl Command {
    pub(crate) fn adds_deleted_scoped_record(
        &self,
        deleted: &std::collections::HashSet<SessionId>,
    ) -> bool {
        let Self::Config { update, .. } = self else {
            return false;
        };
        update.changes.iter().any(|change| {
            // Borrow only the routing id; parsing each sealed value here
            // would clone all ciphertext before the config reducer parses it.
            let id = match change["kind"].as_str() {
                Some("Secret") => change["secret_id"].as_str(),
                Some("Connection") => change["connection_id"].as_str(),
                _ => None,
            };
            id.and_then(|id| id.rsplit_once("@session."))
                .and_then(|(_, session)| session.parse::<SessionId>().ok())
                .is_some_and(|session| deleted.contains(&session))
        })
    }
}
impl ShardState {
    pub(super) fn delete_scoped_records(
        &mut self,
        org: &str,
        session: SessionId,
        names: Vec<ScopedName>,
    ) -> Response {
        let suffix = suffix(session);
        if names.len() > REMOVE
            || names
                .iter()
                .any(|name| name.id.len() > 1024 || !name.id.ends_with(&suffix))
        {
            return Response::Rejected {
                reason: "invalid session-scoped cleanup page".into(),
            };
        }
        // Reject an in-flight config push trying to reinstall these credentials
        // after a cleanup page commits, even when it retries a new config base.
        self.deleted.insert(session);
        if let Some(config) = self.orgs.orgs.get_mut(org) {
            for name in names {
                if name.connection {
                    config.connections.remove(&name.id);
                } else {
                    config.secrets.remove(&name.id);
                }
            }
        }
        Response::Ok
    }
}

fn select<V>(map: &BTreeMap<String, V>, cursor: &Cursor, session: SessionId) -> Page {
    let suffix = suffix(session);
    let mut names = Vec::new();
    let mut last = None;
    let lower = cursor.after.clone().map_or(Unbounded, Excluded);
    for (id, _) in map.range((lower, Unbounded)).take(SCAN) {
        last = Some(id.clone());
        if id.ends_with(&suffix) {
            names.push(ScopedName {
                connection: cursor.kind == 1,
                id: id.clone(),
            });
        }
        if names.len() == REMOVE {
            break;
        }
    }
    let more = last.as_ref().is_some_and(|id| {
        map.range((Excluded(id.clone()), Unbounded))
            .next()
            .is_some()
    });
    let next = if more {
        Some(Cursor {
            kind: cursor.kind,
            after: last,
        })
    } else if cursor.kind == 0 {
        Some(Cursor {
            kind: 1,
            after: None,
        })
    } else {
        None
    };
    Page { names, next }
}

pub(crate) async fn page(
    State(node): State<Arc<Node>>,
    Path((org, session)): Path<(String, String)>,
    Query(cursor): Query<Cursor>,
) -> Result<Json<Page>, ApiError> {
    let session = crate::gateway::parse(&session)?;
    if cursor.kind > 1
        || cursor
            .after
            .as_ref()
            .is_some_and(|after| after.len() > 1024)
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "invalid scoped-record cursor".into(),
        ));
    }
    crate::api_files::read_barrier(&node)
        .await
        .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
    let state = node.shared.state.read();
    let Some(config) = state.orgs.orgs.get(&org) else {
        return Ok(Json(Page {
            names: Vec::new(),
            next: None,
        }));
    };
    Ok(Json(if cursor.kind == 0 {
        select(&config.secrets, &cursor, session)
    } else {
        select(&config.connections, &cursor, session)
    }))
}

pub(crate) async fn cleanup(
    gateway: &Gateway,
    org: &str,
    session: SessionId,
) -> Result<(), ApiError> {
    let directory = gateway.directory_shard()?;
    let fence = Command::DeleteScopedRecords {
        org: org.into(),
        session,
        names: Vec::new(),
    };
    if !matches!(
        gateway.propose(directory, &fence).await?,
        Response::Ok | Response::Duplicate
    ) {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "scoped credential deletion fence is incomplete".into(),
        ));
    }
    let mut cursor = Cursor::default();
    loop {
        let path = {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            query.append_pair("kind", &cursor.kind.to_string());
            if let Some(after) = &cursor.after {
                query.append_pair("after", after);
            }
            format!(
                "/shard/orgs/{org}/session-scoped/{session}?{}",
                query.finish()
            )
        };
        let page: Page = gateway.call(directory, &path, None).await?;
        if !page.names.is_empty() {
            match gateway
                .propose(
                    directory,
                    &Command::DeleteScopedRecords {
                        org: org.into(),
                        session,
                        names: page.names,
                    },
                )
                .await?
            {
                Response::Ok | Response::Duplicate => {}
                response => {
                    return Err((
                        StatusCode::SERVICE_UNAVAILABLE,
                        format!("scoped credential cleanup incomplete: {response:?}"),
                    ));
                }
            }
        }
        match page.next {
            Some(next) => cursor = next,
            None => break,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_scan_can_advance_without_matches_and_never_removes_another_scope() {
        let session = SessionId::new();
        let other = SessionId::new();
        let mut records: BTreeMap<_, ()> = (0..3000).map(|n| (format!("a{n:04}"), ())).collect();
        let wanted = format!("z-secret{}", suffix(session));
        let foreign = format!("z-secret{}", suffix(other));
        records.insert(wanted.clone(), ());
        records.insert(foreign.clone(), ());
        let first = select(&records, &Cursor::default(), session);
        assert!(first.names.is_empty());
        assert!(first.next.is_some());
        let second = select(&records, &first.next.unwrap(), session);
        assert_eq!(second.names.len(), 1);
        assert_eq!(second.names[0].id, wanted);
        let mut state = ShardState::default();
        assert!(matches!(
            state.delete_scoped_records(
                "org",
                session,
                vec![ScopedName {
                    connection: false,
                    id: foreign
                }]
            ),
            Response::Rejected { .. }
        ));
        assert!(!state.deleted.contains(&session));
    }
    #[test]
    fn cleanup_fences_delayed_config_additions_and_preserves_other_sessions() {
        let session = SessionId::new();
        let other = SessionId::new();
        let mine = format!("key{}", suffix(session));
        let theirs = format!("key{}", suffix(other));
        let secret = |id: &str| serde_json::json!({"kind":"Secret","secret_id":id,"revision":1,"ciphertext":"cipher","nonce":"nonce","data_key_id":"key"});
        let config = |version, changes| Command::Config {
            org: "org".into(),
            update: crate::dp::ConfigUpdate {
                epoch: 1,
                version,
                base_version: version - 1,
                changes,
            },
            now_ms: 0,
        };
        let mut state = ShardState::default();
        let mut changes = Vec::new();
        state.apply(
            config(1, vec![secret(&mine), secret(&theirs)]),
            &mut changes,
        );
        assert!(matches!(
            state.delete_scoped_records(
                "org",
                session,
                vec![ScopedName {
                    connection: false,
                    id: mine.clone()
                }]
            ),
            Response::Ok
        ));
        let held = &state.orgs.orgs["org"].secrets;
        assert!(!held.contains_key(&mine));
        assert!(held.contains_key(&theirs));
        assert!(matches!(
            state.apply(config(2, vec![secret(&mine)]), &mut changes),
            Response::Rejected { .. }
        ));
        assert!(matches!(
            state.apply(config(2, vec![secret(&theirs)]), &mut changes),
            Response::Value { .. }
        ));
    }
}
