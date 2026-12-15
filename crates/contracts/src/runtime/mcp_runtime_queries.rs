//! Fixed host-runtime query operations. Context identity is signed by the
//! calling executor; no request carries an organization, actor, or session.
use crate::knowledge::{KnowledgeCatalogQuery, KnowledgeQuery};
use crate::typed_id::TurnId;
use serde::{Deserialize, Serialize};
pub const KNOWLEDGE_QUERY_TOOL: &str = "runtime_knowledge";
pub const SESSION_SPEND_TOOL: &str = "runtime_session_spend";
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum KnowledgeRequest {
    Search { query: KnowledgeQuery },
    Files { catalog: KnowledgeCatalogQuery },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpendRequest {
    pub turn_id: Option<TurnId>,
}
