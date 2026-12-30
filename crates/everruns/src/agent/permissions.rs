use std::sync::Arc;

use everruns_core::builtins::{Approver, GrantStore, PermissionsCapability};

use super::AgentBuilder;
use crate::permissions::Permissions;

/// What an app said about permissions before the Agent is built.
#[derive(Clone, Default)]
pub(super) struct PermissionsParts {
    settings: Option<Permissions>,
    approver: Option<Arc<dyn Approver>>,
    store: Option<Arc<dyn GrantStore>>,
}

impl PermissionsParts {
    /// The gate and its config, when anything here needs one. An agent whose
    /// tools declare nothing and whose app says nothing keeps no extra tool.
    pub(super) fn build(
        self,
        declared: bool,
    ) -> Option<(PermissionsCapability, serde_json::Value)> {
        let Self {
            settings,
            approver,
            store,
        } = self;
        if !declared && settings.is_none() && approver.is_none() && store.is_none() {
            return None;
        }
        let mut capability = PermissionsCapability::new();
        if let Some(approver) = approver {
            capability = capability.with_approver(approver);
        }
        if let Some(store) = store {
            capability = capability.with_grant_store(store);
        }
        let config = serde_json::json!({ "permissions": settings.unwrap_or_default() });
        Some((capability, config))
    }
}

impl AgentBuilder {
    /// Decide what the agent may do by itself and what it asks a person for.
    ///
    /// Names are permissions (`github.pull_request.merge`), groups
    /// (`mcp.manage`) or patterns (`mcp.linear.*`). An undeclared tool goes by
    /// `tool.<name>`. Calling this again replaces the earlier settings.
    ///
    /// Stability: alpha — may change without a major bump; see
    /// [`stability`](crate::stability).
    ///
    /// # Example
    ///
    /// ```
    /// use everruns::permissions::{
    ///     Answer, Approver, PermissionRequest, PermissionScope, Permissions, ToolPermission,
    ///     async_trait,
    /// };
    /// use everruns::{Agent, FunctionTool, Model, SessionId, ToolCall};
    /// use serde_json::{Value, json};
    ///
    /// struct Desk;
    ///
    /// #[async_trait]
    /// impl Approver for Desk {
    ///     async fn ask(
    ///         &self,
    ///         _session: SessionId,
    ///         request: &PermissionRequest,
    ///         _call: &ToolCall,
    ///     ) -> Answer {
    ///         println!("{}: {:?}", request.title, request.target);
    ///         Answer::allow(PermissionScope::Once)
    ///     }
    /// }
    ///
    /// let refund = FunctionTool::new(
    ///     "refund",
    ///     "Refund an order.",
    ///     json!({ "type": "object", "properties": { "order": { "type": "string" } } }),
    ///     |_args: Value| async move { Ok::<_, String>(json!({ "refunded": true })) },
    /// )
    /// .permission(ToolPermission::new("orders.refund").target("order", "{order}"));
    ///
    /// let agent = Agent::builder()
    ///     .instructions("Help customers.")
    ///     .model(Model::simulated("Done."))
    ///     .tool(refund)
    ///     .permissions(Permissions::new().ask_up_to("orders.refund", PermissionScope::Once))
    ///     .permission_approver(Desk)
    ///     .build()?;
    /// # let _ = agent;
    /// # Ok::<(), everruns::BuildError>(())
    /// ```
    pub fn permissions(mut self, permissions: Permissions) -> Self {
        self.permissions.settings = Some(permissions);
        self
    }

    /// Ask `approver` while the turn waits. Without one the turn pauses until
    /// [`Session::answer_permission`](crate::Session::answer_permission).
    ///
    /// Stability: alpha — may change without a major bump; see
    /// [`stability`](crate::stability).
    pub fn permission_approver(mut self, approver: impl Approver + 'static) -> Self {
        self.permissions.approver = Some(Arc::new(approver));
        self
    }

    /// Let people allow something for good, and keep that in `store`. Without
    /// one a yes lasts for this session at most.
    ///
    /// Stability: alpha — may change without a major bump; see
    /// [`stability`](crate::stability).
    pub fn grant_store(mut self, store: impl GrantStore + 'static) -> Self {
        self.permissions.store = Some(Arc::new(store));
        self
    }
}
