//! Whole tenant policy published by the controller. These values are not
//! connection records and cannot be selected or overridden by an agent.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::runtime::helper_models::HelperCatalog;
use crate::runtime::web_search::WebSearchOrgSettings;
use crate::tool_approval_policy::{OrgToolApprovalPolicy, PersonalToolApproval};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimePolicy {
    pub approval: OrgToolApprovalPolicy,
    /// Opaque controller actor keys. Only the recorded session owner selects one.
    pub personal_approval: BTreeMap<String, PersonalToolApproval>,
    pub egress: RuntimeEgressPolicy,
    pub helper_models: HelperCatalog,
    pub web_search: WebSearchOrgSettings,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeEgressPolicy {
    /// Controller publishes patterns only while their extension is granted.
    pub patterns: Vec<String>,
    pub open: bool,
}
