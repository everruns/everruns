//! Neutral contracts for capability-contributed per-tool execution hooks.

use crate::runtime::tool_context::ToolContext;
use crate::tool_types::{ToolCall, ToolDefinition, ToolResult};
use async_trait::async_trait;

/// Decision returned by a [`BeforeToolHook`] before a tool is dispatched.
// Large only when a dependency turns on `serde_json/preserve_order`.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum BeforeToolDecision {
    /// Continue with the possibly transformed call.
    Continue(ToolCall),
    /// Block this call without affecting sibling calls in the batch.
    Block {
        /// Call that was blocked.
        tool_call: ToolCall,
        /// Error text recorded for the model and audit stream.
        reason: String,
        /// Optional message for a user-facing runtime.
        user_message: Option<String>,
    },
    /// Do not run this call yet; record `result` as its outcome instead.
    ///
    /// For gates that park the turn on a durable request rather than answer
    /// in-process (hosted tool approval): `result` carries a structured payload
    /// that a post-act hook turns into a pause, and its `error` is what the
    /// model reads. Like `Block`, the tool is never invoked and the chain stops.
    Defer {
        /// Call that was deferred.
        tool_call: ToolCall,
        /// Outcome recorded for the call in place of running it.
        result: ToolResult,
    },
}

/// Capability hook invoked before each individual tool execution.
#[async_trait]
pub trait BeforeToolHook: Send + Sync {
    /// Transform or block a tool call before dispatch.
    async fn before_exec(
        &self,
        tool_call: ToolCall,
        tool_def: &ToolDefinition,
        context: &ToolContext,
    ) -> BeforeToolDecision;

    /// Whether this hook's decision authorizes the exact call it saw (tool
    /// approval, guardrails), rather than transforming or observing it.
    ///
    /// The engine runs every policy gate after all other hooks, so a gate
    /// always decides on the arguments that will execute (EVE-1184). Wrap a
    /// hook in [`PolicyGate`] to mark it.
    fn policy_gate(&self) -> Option<&dyn ToolPolicyGate> {
        None
    }

    /// Whether this gate decides the permissions tools declare
    /// ([`crate::permissions`]). It runs before every other gate, so one
    /// question to a person covers the call, and the engine refuses a call
    /// that needs a yes when no such gate is there to ask.
    fn decides_permissions(&self) -> bool {
        false
    }

    /// Whether this hook would hold the call, judged without running it and
    /// without side effects: no prompt, no consumed answer, no outbound call.
    /// `Some` is the outcome [`before_exec`](Self::before_exec) would give a
    /// held call; `None` means it would not hold it, or cannot tell. Lets a
    /// script runner stop a script before it starts (tools in shell D7).
    async fn preview(
        &self,
        _tool_call: &ToolCall,
        _tool_def: &ToolDefinition,
        _context: &ToolContext,
    ) -> Option<ToolResult> {
        None
    }
}

/// Only transforms return a new call. A gate cannot replace the call being authorized.
// Large only when a dependency turns on `serde_json/preserve_order`.
#[allow(clippy::large_enum_variant)]
pub enum GateDecision {
    Allow,
    Block {
        reason: String,
        user_message: Option<String>,
    },
    Defer(ToolResult),
}

impl GateDecision {
    pub fn apply(self, tool_call: ToolCall) -> BeforeToolDecision {
        match self {
            Self::Allow => BeforeToolDecision::Continue(tool_call),
            Self::Block {
                reason,
                user_message,
            } => BeforeToolDecision::Block {
                tool_call,
                reason,
                user_message,
            },
            Self::Defer(result) => BeforeToolDecision::Defer { tool_call, result },
        }
    }
}

#[async_trait]
pub trait ToolPolicyGate: Send + Sync {
    /// See [`BeforeToolHook::decides_permissions`].
    fn decides_permissions(&self) -> bool {
        false
    }

    async fn authorize(
        &self,
        call: &ToolCall,
        def: &ToolDefinition,
        context: &ToolContext,
    ) -> GateDecision;
}

#[async_trait]
impl BeforeToolHook for std::sync::Arc<dyn ToolPolicyGate> {
    async fn before_exec(
        &self,
        tool_call: ToolCall,
        tool_def: &ToolDefinition,
        context: &ToolContext,
    ) -> BeforeToolDecision {
        self.authorize(&tool_call, tool_def, context)
            .await
            .apply(tool_call)
    }

    fn policy_gate(&self) -> Option<&dyn ToolPolicyGate> {
        Some(self.as_ref())
    }
}

/// Marks a [`BeforeToolHook`] as a policy gate: its `Continue` is an
/// authorization for that exact call, so it must see the final arguments.
///
/// THREAT[TM-HOOK-007]: a transforming hook that ran after a gate could
/// otherwise rewrite an approved call into one nobody approved.
pub struct PolicyGate<H>(pub H);

#[async_trait]
impl<H: BeforeToolHook> BeforeToolHook for PolicyGate<H> {
    async fn before_exec(
        &self,
        tool_call: ToolCall,
        tool_def: &ToolDefinition,
        context: &ToolContext,
    ) -> BeforeToolDecision {
        self.authorize(&tool_call, tool_def, context)
            .await
            .apply(tool_call)
    }

    fn policy_gate(&self) -> Option<&dyn ToolPolicyGate> {
        Some(self)
    }

    fn decides_permissions(&self) -> bool {
        self.0.decides_permissions()
    }

    async fn preview(
        &self,
        tool_call: &ToolCall,
        tool_def: &ToolDefinition,
        context: &ToolContext,
    ) -> Option<ToolResult> {
        self.0.preview(tool_call, tool_def, context).await
    }
}

#[async_trait]
impl<H: BeforeToolHook> ToolPolicyGate for PolicyGate<H> {
    fn decides_permissions(&self) -> bool {
        self.0.decides_permissions()
    }

    async fn authorize(
        &self,
        call: &ToolCall,
        def: &ToolDefinition,
        context: &ToolContext,
    ) -> GateDecision {
        // A capability can contribute the same hook to different hosts. At the
        // authorization boundary even a misregistered transform fails closed.
        match self.0.before_exec(call.clone(), def, context).await {
            BeforeToolDecision::Continue(actual) if actual == *call => GateDecision::Allow,
            BeforeToolDecision::Block {
                reason,
                user_message,
                ..
            } => GateDecision::Block {
                reason,
                user_message,
            },
            BeforeToolDecision::Defer { tool_call, result } if tool_call == *call => {
                GateDecision::Defer(result)
            }
            _ => GateDecision::Block {
                reason: "policy gate attempted to rewrite a tool call".into(),
                user_message: None,
            },
        }
    }
}

/// Ordering for capability-contributed post-tool hooks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AfterToolHookPriority {
    /// Inspect or block output before normal mutating hooks.
    Guardrail = 0,
    /// Default ordering for transformation and observability hooks.
    Normal = 100,
}

/// Capability hook invoked after each individual tool execution.
#[async_trait]
pub trait AfterToolHook: Send + Sync {
    /// Ordering within the capability-contributed hook phase.
    fn priority(&self) -> AfterToolHookPriority {
        AfterToolHookPriority::Normal
    }

    /// Inspect or transform one tool result before engine event emission.
    async fn after_exec(
        &self,
        tool_call: &ToolCall,
        tool_def: &ToolDefinition,
        result: &mut ToolResult,
        context: &ToolContext,
    );
}

/// The act phase's per-call policy, handed to a tool that runs another tool on
/// the model's behalf (`spawn_background`, shell code mode).
///
/// THREAT[TM-TOOL-055]: hooks see the outer call, so without this a nested
/// target call skips the target tool's approval, guardrail, and user hook
/// decisions (EVE-1186). The engine installs it on every act-phase
/// [`ToolContext`]; a dispatching tool runs its nested call through it and
/// refuses to dispatch when it is absent.
#[async_trait]
pub trait NestedToolPolicy: Send + Sync {
    /// Run the pre-tool chain on a nested call, exactly as for a direct one.
    ///
    /// `Ok` is the call to run, possibly rewritten by hooks; only it may be
    /// executed. `Err` is the outcome to record instead (a block, or a
    /// deferral such as a hosted approval request).
    async fn authorize(
        &self,
        tool_call: ToolCall,
        tool_def: &ToolDefinition,
        context: &ToolContext,
    ) -> Result<ToolCall, ToolResult>;

    /// Run the post-tool chain on the nested call's result.
    async fn after_exec(
        &self,
        tool_call: &ToolCall,
        tool_def: &ToolDefinition,
        result: &mut ToolResult,
        context: &ToolContext,
    );

    /// The outcome the pre-tool chain would hold `tool_call` with, judged
    /// without running anything (see [`BeforeToolHook::preview`]). `None`
    /// when nothing would hold it or nobody can tell.
    async fn preview(
        &self,
        _tool_call: &ToolCall,
        _tool_def: &ToolDefinition,
        _context: &ToolContext,
    ) -> Option<ToolResult> {
        None
    }
}
