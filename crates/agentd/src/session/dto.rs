//! Versioned public session responses, independent of shard snapshot types.

use everruns_contracts::typed_id::SessionId;
use serde::{Deserialize, Serialize};

/// Existing session fields remain stable within this public API version.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionResponse {
    #[serde(default, flatten)]
    pub record: crate::session_record::SessionRecord,
    #[serde(
        default,
        skip_serializing_if = "crate::session_record::empty_configuration"
    )]
    pub configuration: serde_json::Value,
    #[serde(default)]
    pub api_version: ApiVersion,
    pub id: SessionId,
    pub agent: String,
    pub last_sequence: i32,
    pub inbox: usize,
    pub active: Option<Execution>,
    pub turns_completed: u64,
    /// The count includes failures and cancellations. Report the last
    /// committed outcome separately, including when events were unloaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_turn_succeeded: Option<bool>,
    pub placement: Placement,
    pub tenant: Option<String>,
    pub detached: usize,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum ApiVersion {
    #[default]
    #[serde(rename = "v1")]
    V1,
}

/// Public execution diagnostics. Changes to the shard's holder do not add fields here.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Execution {
    pub name: String,
    pub node: u64,
    pub fence: u64,
    pub expires_ms: i64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    Live,
    Frozen,
    Prepared,
}

impl From<crate::api::SessionView> for SessionResponse {
    fn from(view: crate::api::SessionView) -> Self {
        Self {
            api_version: ApiVersion::V1,
            id: view.id,
            record: view.record,
            configuration: view.configuration,
            agent: view.agent,
            last_sequence: view.last_sequence,
            inbox: view.inbox,
            active: view.active.map(|holder| Execution {
                name: holder.name,
                node: holder.node,
                fence: holder.fence,
                expires_ms: holder.expires_ms,
            }),
            turns_completed: view.turns_completed,
            last_turn_succeeded: view.last_turn_succeeded,
            placement: match view.placement {
                crate::state::Placement::Live => Placement::Live,
                crate::state::Placement::Frozen => Placement::Frozen,
                crate::state::Placement::Prepared => Placement::Prepared,
            },
            tenant: view.tenant,
            detached: view.detached,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn v1_session_contract_keeps_diagnostics_and_explicit_version() {
        let id = SessionId::new();
        let view = crate::api::SessionView {
            id,
            agent: "helper".into(),
            last_sequence: 7,
            inbox: 2,
            active: Some(crate::authority::Holder {
                name: "executor".into(),
                node: 4,
                fence: 9,
                expires_ms: 123,
            }),
            turns_completed: 3,
            last_turn_succeeded: Some(false),
            placement: crate::state::Placement::Live,
            tenant: Some("group-a".into()),
            detached: 1,
            files: Default::default(),
            record: Default::default(),
            configuration: serde_json::Value::Null,
        };
        let dto = SessionResponse::from(view);
        let wire = serde_json::to_value(&dto).expect("session JSON");
        assert_eq!(
            wire,
            json!({
                "api_version": "v1", "id": id, "agent": "helper", "last_sequence": 7,
                "inbox": 2, "active": {"name": "executor", "node": 4, "fence": 9, "expires_ms": 123},
                "turns_completed": 3, "last_turn_succeeded": false, "placement": "live", "tenant": "group-a", "detached": 1,
            })
        );
        assert_eq!(
            serde_json::from_value::<SessionResponse>(wire).expect("public response"),
            dto
        );
        let mut legacy = serde_json::to_value(&dto).expect("legacy fixture");
        legacy
            .as_object_mut()
            .expect("object")
            .remove("api_version");
        assert_eq!(
            serde_json::from_value::<SessionResponse>(legacy).expect("legacy response"),
            dto
        );
    }
}
