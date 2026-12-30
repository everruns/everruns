//! Stability: alpha — may change without a major bump; see [`stability`](crate::stability).
//!
//! What an agent may do by itself and what it asks a person for.
//!
//! A tool declares the [`ToolPermission`] it needs with
//! [`FunctionTool::permission`](crate::FunctionTool::permission).
//! [`Permissions`], set with
//! [`AgentBuilder::permissions`](crate::AgentBuilder::permissions), decide each
//! one: allow it, let a reviewer model decide, ask a person, or never allow it.
//! Without a setting the tool's own default applies, which is to ask.
//!
//! A person answers in one of two ways:
//!
//! - An [`Approver`] in the process, set with
//!   [`AgentBuilder::permission_approver`](crate::AgentBuilder::permission_approver),
//!   is asked while the turn waits.
//! - Without one the turn pauses. The app reads
//!   [`Session::permission_requests`](crate::Session::permission_requests) and
//!   answers with
//!   [`Session::answer_permission`](crate::Session::answer_permission).
//!
//! A yes covers one call, this session, or, when the app brings a
//! [`GrantStore`], every session until the app takes it back.

pub use async_trait::async_trait;
pub use everruns_contracts::permissions::{
    PermissionAccount, PermissionDetail, PermissionField, PermissionGrant, PermissionGroup,
    PermissionMode, PermissionOption, PermissionRequest, PermissionScope, PermissionSetting,
    PermissionSettings as Permissions, PermissionTarget, ToolPermission,
};
pub use everruns_core::builtins::{Answer, Approver, GrantStore};

/// A request a paused turn waits on.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct PendingPermission {
    /// Answer it by this id.
    pub id: String,
    /// The turn that waits.
    pub turn_id: crate::TurnId,
    /// The tool the agent called.
    pub tool: String,
    /// The call's arguments.
    pub arguments: serde_json::Value,
    /// What the person is asked.
    pub request: PermissionRequest,
}
