//! Standalone record patches share Engine's trusted live configuration reducer.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use everruns::hosting::spi::session_commands::{self, SessionCommand, SessionConfiguration};
use everruns_contracts::typed_id::{EventId, SessionId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api::ShardReply;
use crate::gateway::{Gateway, parse};
use crate::state::{Change, Command, Response, ShardState};

type ApiError = (StatusCode, String);

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
    #[serde(default, skip_serializing_if = "zero", rename = "record_revision")]
    pub revision: u64,
}
impl SessionRecord {
    pub(crate) fn is_empty(&self) -> bool {
        self.revision == 0
            && self.title.is_none()
            && self.goal.is_none()
            && self.locale.is_none()
            && self.tags.is_empty()
            && self.metadata.is_none()
    }
}
fn zero(revision: &u64) -> bool {
    *revision == 0
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<EventId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable"
    )]
    pub title: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable"
    )]
    pub goal: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable"
    )]
    pub locale: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable"
    )]
    pub metadata: Option<Option<Value>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable",
        alias = "system_prompt"
    )]
    pub instructions: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_tools: Option<Vec<everruns_contracts::tool_types::ToolDefinition>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable"
    )]
    pub model: Option<Option<everruns_contracts::ModelBinding>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable"
    )]
    pub reasoning_effort: Option<Option<everruns_contracts::ReasoningEffort>>,
}
fn nullable<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    de: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(de).map(Some)
}

impl SessionPatch {
    fn configuration(&self) -> SessionConfiguration {
        SessionConfiguration {
            instructions: self.instructions.clone(),
            client_tools: self.client_tools.clone(),
            model: self.model.clone(),
            reasoning_effort: self.reasoning_effort,
            ..Default::default()
        }
    }
    fn validate(&self) -> Result<(), String> {
        if serde_json::to_vec(self)
            .map_err(|error| error.to_string())?
            .len()
            > 64 * 1024
            || self
                .title
                .as_ref()
                .and_then(Option::as_ref)
                .is_some_and(|title| title.len() > 1024)
            || self
                .locale
                .as_ref()
                .and_then(Option::as_ref)
                .is_some_and(|locale| locale.len() > 128)
            || self
                .tags
                .as_ref()
                .is_some_and(|tags| tags.len() > 64 || tags.iter().any(|tag| tag.len() > 128))
        {
            return Err("session patch exceeds its field or 64 KiB size limit".into());
        }
        self.configuration()
            .validate()
            .map_err(|error| error.to_string())
    }
}

impl ShardState {
    pub(crate) fn apply_patch(
        &mut self,
        session: SessionId,
        patch: SessionPatch,
        now_ms: i64,
        seed: EventId,
        changes: &mut Vec<Change>,
    ) -> Response {
        if let Err(reason) = patch.validate() {
            return Response::Rejected { reason };
        }
        let Some(state) = self.session_mut(session) else {
            return self.missing(session);
        };
        if state.placement != crate::state::Placement::Live {
            return Response::Frozen;
        }
        let id = patch.id.unwrap_or(seed);
        let key = format!("configuration:standalone_patch.{id}");
        let fingerprint = match serde_json::to_value(&patch) {
            Ok(value) => session_commands::fingerprint_digest(&value),
            Err(error) => {
                return Response::Rejected {
                    reason: error.to_string(),
                };
            }
        };
        if let Some(receipt) = state.authority.commands.get(&key) {
            return if receipt.fingerprint == fingerprint {
                Response::Value {
                    value: receipt.value.clone(),
                }
            } else {
                Response::Rejected {
                    reason: "patch id reused with different input".into(),
                }
            };
        }
        if patch
            .expected_revision
            .is_some_and(|expected| expected != state.record.revision)
        {
            return Response::Rejected {
                reason: "session record revision changed".into(),
            };
        }
        let Some(revision) = state.record.revision.checked_add(1) else {
            return Response::Rejected {
                reason: "session record revision exhausted".into(),
            };
        };
        let command = SessionCommand::Configure {
            id: format!("standalone_patch.{id}"),
            patch: patch.configuration(),
        };
        if let Err(reason) = state.command(session, command, now_ms, seed) {
            return Response::Rejected { reason };
        }
        if let Some(title) = patch.title {
            state.record.title = title;
        }
        if let Some(goal) = patch.goal {
            state.record.goal = goal;
        }
        if let Some(locale) = patch.locale {
            state.record.locale = locale;
        }
        if let Some(tags) = patch.tags {
            state.record.tags = tags;
        }
        if let Some(metadata) = patch.metadata {
            state.record.metadata = metadata;
        }
        state.record.revision = revision;
        // Retain only the immutable acknowledgement, not another copy of up
        // to 64 KiB of metadata per retry receipt.
        let value = json!({"record_revision":revision});
        if let Some(receipt) = state.authority.commands.get_mut(&key) {
            receipt.fingerprint = fingerprint;
            receipt.value = value.clone();
        }
        changes.push(Change::Session(session));
        Response::Value { value }
    }
}

/// The public configuration projection remains a whitelist if Engine grows
/// additional private settings later.
pub(crate) fn configuration_view(configuration: Value) -> Value {
    let mut public = serde_json::Map::new();
    for key in ["instructions", "client_tools", "model", "reasoning_effort"] {
        if let Some(value) = configuration.get(key) {
            public.insert(key.into(), value.clone());
        }
    }
    if public.is_empty() {
        Value::Null
    } else {
        Value::Object(public)
    }
}
pub(crate) fn empty_configuration(value: &Value) -> bool {
    value.is_null() || value.as_object().is_some_and(serde_json::Map::is_empty)
}

pub(crate) async fn patch(
    State(gateway): State<Arc<Gateway>>,
    Extension(_caller): Extension<crate::install::Caller>,
    Path(session): Path<String>,
    Json(mut body): Json<SessionPatch>,
) -> Result<Json<crate::session_dto::SessionResponse>, ApiError> {
    if gateway.install().is_none() {
        return Err((StatusCode::NOT_FOUND, "this gateway runs no install".into()));
    }
    let session = parse(&session)?;
    body.validate()
        .map_err(|reason| (StatusCode::BAD_REQUEST, reason))?;
    body.id.get_or_insert_with(EventId::new);
    let shard = gateway.locate(session).await?;
    crate::session::lifecycle::require_protocol(&gateway, shard).await?;
    gateway
        .session_command(session, "patch", &json!(body))
        .await?;
    let gw = gateway.clone();
    let view: crate::api::SessionView = gateway
        .with_shard(session, move |shard| {
            let gw = gw.clone();
            async move {
                gw.call(shard, &format!("/shard/sessions/{session}"), None)
                    .await
            }
        })
        .await?;
    Ok(Json(view.into()))
}

pub(crate) async fn node_patch(
    State(node): State<Arc<crate::node::Node>>,
    Path(session): Path<String>,
    Json(body): Json<SessionPatch>,
) -> Result<Json<ShardReply>, ApiError> {
    let session = parse(&session)?;
    body.validate()
        .map_err(|reason| (StatusCode::BAD_REQUEST, reason))?;
    let seed = body.id.unwrap_or_default();
    let (response, _) = node
        .propose(Command::PatchSession {
            session,
            patch: body,
            now_ms: crate::node::now_ms(),
            seed,
        })
        .await
        .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
    Ok(Json(match response {
        Response::Value { value } => ShardReply::Ok { value },
        Response::NotFound => ShardReply::NotFound,
        Response::Moved { shard } => ShardReply::Moved { shard },
        Response::Frozen => ShardReply::Frozen,
        Response::Rejected { reason } => ShardReply::Refused { reason },
        other => ShardReply::Refused {
            reason: format!("patch refused: {other:?}"),
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_patch_replay_cas_and_configuration_commit_together() {
        let session = SessionId::new();
        let mut shard = ShardState::default();
        let mut owned = crate::state::SessionState::default();
        owned.authority.binding = Some(everruns::hosting::SessionBinding {
            framework: 1,
            behavior: everruns::hosting::AgentBuild::new("agent", "build"),
            harness: None,
            environment: None,
            metadata: Value::Null,
        });
        shard.sessions.insert(session, owned);
        let mut changes = Vec::new();
        let first:SessionPatch = serde_json::from_value(json!({"id":EventId::new(),"title":"first","goal":"objective","metadata":{"customer":"a"},"instructions":"be concise","expected_revision":0})).unwrap();
        let apply = |shard: &mut ShardState, patch| {
            shard.apply(
                Command::PatchSession {
                    session,
                    patch,
                    now_ms: 1,
                    seed: EventId::new(),
                },
                &mut Vec::new(),
            )
        };
        assert!(matches!(
            apply(&mut shard, first.clone()),
            Response::Value { .. }
        ));
        assert!(matches!(
            apply(&mut shard, first.clone()),
            Response::Value { .. }
        ));
        assert_eq!(shard.sessions[&session].record.revision, 1);
        assert_eq!(
            shard.sessions[&session].authority.configuration()["instructions"],
            "be concise"
        );
        let mut changed = first.clone();
        changed.title = Some(Some("reused".into()));
        assert!(matches!(
            apply(&mut shard, changed),
            Response::Rejected { .. }
        ));
        let stale: SessionPatch = serde_json::from_value(
            json!({"title":"stale","instructions":"must not apply","expected_revision":0}),
        )
        .unwrap();
        assert!(matches!(
            apply(&mut shard, stale),
            Response::Rejected { .. }
        ));
        assert_eq!(
            shard.sessions[&session].authority.configuration()["instructions"],
            "be concise"
        );
        let clear: SessionPatch =
            serde_json::from_value(json!({"title":null,"instructions":null,"expected_revision":1}))
                .unwrap();
        assert!(matches!(apply(&mut shard, clear), Response::Value { .. }));
        assert!(shard.sessions[&session].record.title.is_none());
        assert_eq!(
            shard.sessions[&session].record.goal.as_deref(),
            Some("objective")
        );
        assert!(shard.sessions[&session].authority.configuration()["instructions"].is_null());
        assert_eq!(shard.sessions[&session].record.revision, 2);
        shard.apply(Command::DeletePrepare { session }, &mut changes);
        assert!(matches!(apply(&mut shard, first), Response::NotFound));
    }

    #[test]
    fn unsupported_fields_and_oversized_record_values_are_refused() {
        for value in [
            json!({"labels":{"org":"other"}}),
            json!({"model_id":"model_platform_only"}),
            json!({"unknown":true}),
        ] {
            assert!(serde_json::from_value::<SessionPatch>(value).is_err());
        }
        let patch = SessionPatch {
            title: Some(Some("x".repeat(1025))),
            ..Default::default()
        };
        assert!(patch.validate().is_err());
        let public = configuration_view(
            json!({"instructions":"ok","private_future_key":"hidden","model":null}),
        );
        assert_eq!(public, json!({"instructions":"ok","model":null}));
    }
}
