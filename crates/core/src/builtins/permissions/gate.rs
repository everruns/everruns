// The permission gate: setting, then grant, then a person's answer, then a
// request. See the module's decisions.

use everruns_contracts::error_causes::WithCauses as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use everruns_contracts::permissions::{
    AuthorizePermission, DetailField, EffectiveSetting, MAX_REASON_CHARS, MCP_PERMISSION_PREFIX,
    PERMISSION_ANSWER_OPENS, PERMISSION_REQUEST_SECONDS, PermissionApprovers, PermissionCatalog,
    PermissionDetail, PermissionGrant, PermissionMode, PermissionOption, PermissionRequest,
    PermissionScope, PermissionSettings, PermissionTarget, PermissionsAnswer, PermissionsQuery,
    PermissionsRequest, REQUEST_PERMISSION_TOOL, TOOL_PERMISSION_PREFIX, ToolPermission,
    bound_details, clip,
};
use everruns_contracts::tool_approval_types::{
    StoredToolApproval, one_off_decision_storage_key, permission_answer_storage_key,
};
use serde_json::Value;

use super::session_grants::{add_session_grant, session_grants};
use super::{Answer, Approver, GrantStore, PERMISSION_RISK, PermissionsConfig};
use crate::builtins::tool_approval::{ApprovalMode, park, session_policy};
use crate::builtins::tool_approval_durable::{
    answered_for_this_call, approval_fingerprint, record_answered, turn_of,
};
use crate::builtins::tool_hooks::{BeforeToolDecision, BeforeToolHook};
use crate::builtins::tool_review::{ReviewVerdict, ToolReviewer, build_review_request};
use crate::builtins::tool_types::{ToolCall, ToolDefinition, ToolResult};
use crate::tool_context::ToolContext;

/// Longest text of one argument on a card. Long enough for the ones people
/// have to read, such as a skill or a script.
const MAX_FIELD_CHARS: usize = 2_000;

/// An argument as the card shows it. A cut is marked: nobody should allow a
/// text believing they have seen all of it.
pub(super) fn shown(text: &str) -> String {
    let text = text.trim();
    match text.chars().count().saturating_sub(MAX_FIELD_CHARS) {
        0 => text.to_string(),
        more => format!(
            "{}\n[{more} more characters are not shown here]",
            clip(text, MAX_FIELD_CHARS)
        ),
    }
}

/// Longest a capability may take to say what a call is about.
const DETAILS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

pub(super) struct PermissionGate {
    pub(super) config: PermissionsConfig,
    pub(super) approver: Option<Arc<dyn Approver>>,
    pub(super) store: Option<Arc<dyn GrantStore>>,
    pub(super) reviewer: Arc<dyn ToolReviewer>,
}

/// What a call needs, after settings.
struct Need {
    permission: ToolPermission,
    target: Option<PermissionTarget>,
    setting: EffectiveSetting,
    /// Set when the agent asked by name: a group's members, or the permission.
    ahead: bool,
    group: Option<Vec<String>>,
    reason: Option<String>,
}

/// What is known before a person is asked.
struct Standing {
    allowed: bool,
    grant: Option<PermissionGrant>,
    requested_for: Option<String>,
    approvers: PermissionApprovers,
    longest: PermissionScope,
}

enum Verdict {
    Run,
    /// Run; a person's yes covers the call for later gates too.
    Allowed(Option<uuid::Uuid>),
    Block {
        reason: String,
        said: Option<String>,
    },
    Ask(Box<PermissionRequest>, Option<String>),
}

fn block(reason: impl Into<String>) -> Verdict {
    Verdict::Block {
        reason: reason.into(),
        said: None,
    }
}

impl PermissionGate {
    /// The permission `call` needs, or `None` when it needs none.
    fn need(
        &self,
        call: &ToolCall,
        def: &ToolDefinition,
        org: &PermissionSettings,
        context: &ToolContext,
    ) -> Result<Option<Need>, String> {
        if call.name == REQUEST_PERMISSION_TOOL {
            return self.requested(call, org, context).map(Some);
        }
        let settings = &self.config.permissions;
        let permission = match &def.hints().permission {
            Some(declared) => declared.for_call(&call.arguments).clone(),
            None => match undeclared(call, def)
                .into_iter()
                .find(|p| names(settings, p) || names(org, p))
            {
                // A setting names it, so the default never applies.
                Some(permission) => permission.default_mode(PermissionMode::Allow),
                None => return Ok(None),
            },
        };
        Ok(Some(Need {
            target: permission.target_of(&call.arguments),
            setting: settings.effective(org, &permission),
            permission,
            ahead: false,
            group: None,
            reason: None,
        }))
    }

    /// What `request_permission` asks for, found among the tools on offer.
    fn requested(
        &self,
        call: &ToolCall,
        org: &PermissionSettings,
        context: &ToolContext,
    ) -> Result<Need, String> {
        let text = |key: &str| {
            call.arguments
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
        };
        let name = text("permission").ok_or("`permission` is required")?;
        let catalog = context.extension::<PermissionCatalog>().unwrap_or_default();
        let reason = text("reason").map(|text| clip(text, MAX_REASON_CHARS));
        let settings = &self.config.permissions;
        if let Some(permission) = catalog.find(name) {
            let target = match (&permission.target, text("target")) {
                (None, _) => None,
                (Some(spec), Some(id)) => Some(PermissionTarget::new(
                    spec.kind.clone(),
                    if spec.ignore_case {
                        id.to_lowercase()
                    } else {
                        id.to_string()
                    },
                )),
                (Some(spec), None) => {
                    return Err(format!(
                        "`{name}` is given for one {}; name it in `target`",
                        spec.kind.replace('_', " ")
                    ));
                }
            };
            let setting = settings.effective(org, permission);
            if setting.mode == PermissionMode::Ask && setting.longest == PermissionScope::Once {
                return Err(format!(
                    "`{name}` is allowed one call at a time. Call the tool itself; the person is \
                     asked then"
                ));
            }
            return Ok(Need {
                permission: permission.clone(),
                target,
                setting,
                ahead: true,
                group: None,
                reason,
            });
        }
        let group = catalog
            .0
            .iter()
            .flat_map(|permission| &permission.groups)
            .find(|group| group.name == name)
            .ok_or_else(|| {
                let mut known: Vec<&str> = catalog.0.iter().map(|p| p.name.as_str()).collect();
                known.sort_unstable();
                if known.is_empty() {
                    "none of your tools need a permission you can ask for".to_string()
                } else {
                    format!(
                        "no tool of yours needs `{name}`. You can ask for: {}",
                        known.join(", ")
                    )
                }
            })?;
        let (mode, longest) = self.group_limit(group, org, &catalog);
        if mode != PermissionMode::Never && longest == PermissionScope::Once {
            return Err(format!("`{name}` cannot be allowed as a whole here"));
        }
        let mut permission = ToolPermission::new(group.name.clone()).title(group.title.clone());
        if let Some(member) = catalog.0.iter().find(|p| p.groups.contains(group)) {
            permission.acts_as = member.acts_as;
        }
        Ok(Need {
            permission,
            target: None,
            setting: EffectiveSetting { mode, longest },
            ahead: true,
            group: Some(group.includes.clone()),
            reason,
        })
    }

    /// The most careful setting among a group's members, and the longest every
    /// one of them allows.
    fn group_limit(
        &self,
        group: &everruns_contracts::permissions::PermissionGroup,
        org: &PermissionSettings,
        catalog: &PermissionCatalog,
    ) -> (PermissionMode, PermissionScope) {
        let mut mode = PermissionMode::Allow;
        let mut longest = group.longest;
        for name in &group.includes {
            // A member whose tool is not on offer is judged by name alone.
            let member = catalog
                .find(name)
                .cloned()
                .unwrap_or_else(|| ToolPermission::new(name.clone()).group(group.clone()));
            let setting = self.config.permissions.effective(org, &member);
            mode = mode.max(setting.mode);
            longest = longest.min(setting.longest);
        }
        (mode, longest)
    }

    fn query(&self, call: &ToolCall, need: &Need, request: PermissionsRequest) -> PermissionsQuery {
        PermissionsQuery {
            permission: need.permission.name.clone(),
            groups: need
                .permission
                .groups
                .iter()
                .map(|group| group.name.clone())
                .collect(),
            tool: call.name.clone(),
            target: need.target.clone(),
            acts_as: need.permission.acts_as,
            request,
        }
    }

    async fn ask_keeper(
        &self,
        context: &ToolContext,
        query: PermissionsQuery,
    ) -> Result<Option<PermissionsAnswer>, String> {
        let Some(resolver) = context.connection_resolver.as_ref() else {
            return Ok(None);
        };
        resolver
            .permissions(context.session_id, query)
            .await
            .map_err(|error| {
                tracing::warn!(session_id = %context.session_id, error = %error.with_causes(), "permission lookup failed");
                "permissions could not be checked right now; try again later".to_string()
            })
    }

    async fn standing(
        &self,
        call: &ToolCall,
        need: &Need,
        context: &ToolContext,
    ) -> Result<Standing, String> {
        match self
            .ask_keeper(context, self.query(call, need, PermissionsRequest::Check))
            .await?
        {
            Some(PermissionsAnswer::Standing {
                allowed,
                grant,
                requested_for,
                approvers,
                longest,
            }) => Ok(Standing {
                allowed,
                grant,
                requested_for,
                approvers,
                longest,
            }),
            Some(PermissionsAnswer::Refused { reason }) => Err(reason),
            Some(PermissionsAnswer::Granted { .. }) => {
                Err("permissions could not be checked".into())
            }
            None => {
                let target = need.target.as_ref();
                let covers = |grant: &PermissionGrant| match &need.group {
                    None => grant.covers(&need.permission.name, target),
                    Some(members) => members.iter().all(|name| grant.covers(name, None)),
                };
                let mut grant = kept_in_session(context)
                    .await?
                    .into_iter()
                    .find(|grant| covers(grant));
                if grant.is_none()
                    && let Some(store) = &self.store
                {
                    grant = store
                        .find(&need.permission.name, target)
                        .await?
                        .filter(covers);
                }
                Ok(Standing {
                    allowed: false,
                    grant,
                    requested_for: None,
                    approvers: PermissionApprovers::default(),
                    longest: if self.store.is_some() {
                        PermissionScope::Always
                    } else {
                        PermissionScope::Chat
                    },
                })
            }
        }
    }

    /// Verify and record a yes. `Err` is why it does not count.
    async fn authorize(
        &self,
        call: &ToolCall,
        need: &Need,
        yes: AuthorizePermission,
        context: &ToolContext,
    ) -> Result<(), String> {
        let request = PermissionsRequest::Authorize(Box::new(yes.clone()));
        match self
            .ask_keeper(context, self.query(call, need, request))
            .await?
        {
            Some(PermissionsAnswer::Granted { .. }) => Ok(()),
            Some(PermissionsAnswer::Refused { reason }) => Err(reason),
            Some(PermissionsAnswer::Standing { .. }) => {
                Err("the answer could not be checked".into())
            }
            None if yes.scope == PermissionScope::Once => Ok(()),
            None => {
                let grant = PermissionGrant {
                    id: format!("grant_{}", uuid::Uuid::now_v7().simple()),
                    permission: yes.option.permission,
                    title: yes.option.title,
                    includes: yes.option.includes,
                    target: yes.option.target,
                    scope: yes.scope,
                    approved_by: yes.approver,
                    granted_for: None,
                    created_at: Utc::now(),
                };
                match (&self.store, yes.scope) {
                    (Some(store), PermissionScope::Always) => store.save(grant).await,
                    (None, PermissionScope::Always) => {
                        Err("nothing here can keep a permission beyond this chat".into())
                    }
                    _ => match context.storage_store.as_ref() {
                        Some(store) => {
                            add_session_grant(store.as_ref(), context.session_id, grant).await
                        }
                        None => Err("this session cannot keep a permission".into()),
                    },
                }
            }
        }
    }

    /// What may be allowed, shortest and narrowest first.
    fn options(
        &self,
        need: &Need,
        longest: PermissionScope,
        org: &PermissionSettings,
        context: &ToolContext,
    ) -> Vec<PermissionOption> {
        let scopes = |limit: PermissionScope, once: bool| -> Vec<PermissionScope> {
            limit
                .min(longest)
                .up_to()
                .into_iter()
                .filter(|scope| once || *scope != PermissionScope::Once)
                .collect()
        };
        // Nothing runs yet when asked ahead, so there is no call for "once".
        let mut options = vec![PermissionOption {
            permission: need.permission.name.clone(),
            title: need.permission.title.clone(),
            includes: need
                .group
                .clone()
                .unwrap_or_else(|| vec![need.permission.name.clone()]),
            target: need.target.clone(),
            scopes: scopes(need.setting.longest, !need.ahead),
        }];
        let catalog = context.extension::<PermissionCatalog>().unwrap_or_default();
        for group in &need.permission.groups {
            let (mode, limit) = self.group_limit(group, org, &catalog);
            if mode != PermissionMode::Never {
                options.push(PermissionOption {
                    permission: group.name.clone(),
                    title: group.title.clone(),
                    includes: group.includes.clone(),
                    target: None,
                    scopes: scopes(limit.min(need.setting.longest), false),
                });
            }
        }
        options.retain(|option| !option.scopes.is_empty());
        options
    }

    async fn request(
        &self,
        call: &ToolCall,
        need: &Need,
        standing: Standing,
        org: &PermissionSettings,
        context: &ToolContext,
    ) -> Result<PermissionRequest, String> {
        let options = self.options(need, standing.longest, org, context);
        if options.is_empty() {
            return Err("nobody here may allow it for longer than one call".into());
        }
        let mut details = Vec::new();
        let fields: Vec<DetailField> = need
            .permission
            .fields
            .iter()
            .filter_map(|field| {
                let value = match call.arguments.get(&field.argument)? {
                    Value::Null => return None,
                    Value::String(text) => shown(text),
                    other => shown(&other.to_string()),
                };
                (!value.is_empty()).then(|| DetailField {
                    label: field.label.clone(),
                    value,
                })
            })
            .collect();
        if !need.ahead {
            if !fields.is_empty() {
                details.push(PermissionDetail::Fields { fields });
            }
            if let Some(tool) = context
                .tool_registry
                .as_ref()
                .and_then(|registry| registry.get(&call.name))
            {
                match tokio::time::timeout(
                    DETAILS_TIMEOUT,
                    tool.permission_details(&call.arguments, context),
                )
                .await
                {
                    Ok(more) => details.extend(more),
                    Err(_) => tracing::debug!(tool = %call.name, "permission details timed out"),
                }
            }
        }
        Ok(PermissionRequest {
            permission: need.permission.name.clone(),
            title: need.permission.title.clone(),
            target: need.target.clone(),
            acts_as: need.permission.acts_as,
            requested_for: standing.requested_for,
            details: bound_details(details),
            reason: need.reason.clone(),
            options,
            approvers: standing.approvers,
            then: need.permission.then.clone(),
            ahead: need.ahead,
        })
    }

    /// The answer a person gave through the host's API, if any. A yes is used
    /// up; `look` only reads.
    async fn stored_answer(
        &self,
        call: &ToolCall,
        need: &Need,
        context: &ToolContext,
        look: bool,
    ) -> Result<Option<(String, StoredToolApproval)>, String> {
        let Some(store) = context.storage_store.as_ref() else {
            return Ok(None);
        };
        let turn = turn_of(context);
        let fingerprint = approval_fingerprint(call);
        let failed = |error: everruns_contracts::error::AgentLoopError| {
            tracing::warn!(session_id = %context.session_id, error = %error.with_causes(), "permission answer unreadable");
            "permission answers could not be read; try again later".to_string()
        };
        let live = |raw: Option<String>| {
            raw.and_then(|raw| serde_json::from_str::<StoredToolApproval>(&raw).ok())
                .filter(|record| record.tool == call.name)
                .filter(|record| record.expires_at.is_none_or(|at| Utc::now() < at))
                .filter(|record| record.turn_id.is_none_or(|bound| Some(bound) == turn))
        };
        let once = one_off_decision_storage_key(&fingerprint);
        // THREAT[TM-TOOL-008]: destructive read, so one yes runs one call.
        let raw = if look {
            store.get_value(context.session_id, &once).await
        } else {
            store.take_value(context.session_id, &once).await
        }
        .map_err(failed)?;
        if let Some(record) =
            live(raw).filter(|record| record.fingerprint.as_deref() == Some(fingerprint.as_str()))
        {
            return Ok(Some((once, record)));
        }
        let key = permission_answer_storage_key(&need.permission.name, need.target.as_ref());
        let raw = store
            .get_value(context.session_id, &key)
            .await
            .map_err(failed)?;
        // A no holds for the permission, whichever tool or arguments come next.
        let record = raw
            .and_then(|raw| serde_json::from_str::<StoredToolApproval>(&raw).ok())
            .filter(|record| record.permission.is_some())
            .filter(|record| record.expires_at.is_none_or(|at| Utc::now() < at))
            .filter(|record| record.turn_id.is_none_or(|bound| Some(bound) == turn));
        Ok(record.map(|record| (key, record)))
    }

    /// Settle `call` by an answer that is already there.
    async fn settle(
        &self,
        call: &ToolCall,
        need: &Need,
        (key, record): (String, StoredToolApproval),
        context: &ToolContext,
    ) -> Verdict {
        let answer = record.permission.as_deref();
        if !record.allow {
            return refused(call, need, answer.and_then(|a| a.note.as_deref()));
        }
        let scope = answer.map_or(PermissionScope::Once, |answer| answer.scope);
        let yes = AuthorizePermission {
            approver: record.authorizer_user_id.map(|id| id.to_string()),
            option: answer.map_or_else(|| single(need), |answer| answer.option.clone()),
            scope,
            fingerprint: approval_fingerprint(call),
            request_id: answer.map_or_else(|| call.id.clone(), |answer| answer.request_id.clone()),
            reason: answer.and_then(|answer| answer.reason.clone()),
        };
        let outcome = self.authorize(call, need, yes, context).await;
        if scope != PermissionScope::Once
            && let Some(store) = context.storage_store.as_ref()
            && let Err(error) = store.delete_value(context.session_id, &key).await
        {
            tracing::warn!(session_id = %context.session_id, error = %error.with_causes(), "used permission answer stays");
        }
        match outcome {
            Ok(()) => Verdict::Allowed(record.authorizer_user_id),
            Err(why) => Verdict::Block {
                reason: format!(
                    "a person said yes to `{}`, but it does not count: {why}. Tell the person.",
                    need.permission.name
                ),
                said: Some(format!("`{}` still needs permission: {why}", call.name)),
            },
        }
    }

    async fn decide(
        &self,
        call: &ToolCall,
        def: &ToolDefinition,
        context: &ToolContext,
        look: bool,
    ) -> Verdict {
        let policy = session_policy(context).await;
        let none = PermissionSettings::new();
        let org = policy.as_deref().map_or(&none, |p| &p.org.permissions);
        let need = match self.need(call, def, org, context) {
            Ok(Some(need)) => need,
            Ok(None) => return Verdict::Run,
            Err(reason) => return block(reason),
        };
        let mut note = None;
        match need.setting.mode {
            PermissionMode::Allow => return Verdict::Run,
            PermissionMode::Never => {
                return block(format!(
                    "`{}` is not allowed for this agent, and nobody can allow it from a chat. Do \
                     not look for a way around it.",
                    need.permission.name
                ));
            }
            // A reviewer may let a call run, never hand out a permission.
            PermissionMode::Auto if !need.ahead => {
                if look {
                    return Verdict::Run;
                }
                if !answered_for_this_call(call, context) {
                    match self.review(call, &need, policy.as_deref(), context).await {
                        Ok(verdict) => return verdict,
                        Err(why) => note = Some(why),
                    }
                }
            }
            PermissionMode::Auto | PermissionMode::Ask => {}
        }
        let standing = match self.standing(call, &need, context).await {
            Ok(standing) => standing,
            Err(reason) => return block(reason),
        };
        if standing.allowed {
            return Verdict::Run;
        }
        if let Some(grant) = &standing.grant
            && !need.permission.every_call
        {
            let by = grant.approved_by.as_deref();
            return Verdict::Allowed(by.and_then(|id| id.parse().ok()));
        }
        match self.stored_answer(call, &need, context, look).await {
            Err(reason) => return block(reason),
            Ok(Some(_)) if look => return Verdict::Run,
            Ok(Some(found)) => return self.settle(call, &need, found, context).await,
            // The same call passing through again, with its yes already used.
            Ok(None) if answered_for_this_call(call, context) => return Verdict::Run,
            Ok(None) => {}
        }
        let request = match self.request(call, &need, standing, org, context).await {
            Ok(request) => request,
            Err(reason) => return block(reason),
        };
        let Some(approver) = self.approver.as_ref().filter(|_| !look) else {
            return Verdict::Ask(Box::new(request), note);
        };
        match approver.ask(context.session_id, &request, call).await {
            Answer::Later => Verdict::Ask(Box::new(request), note),
            Answer::Deny { note } => refused(call, &need, note.as_deref()),
            Answer::Allow { permission, scope } => {
                let (option, scope) = match request.choose(permission.as_deref(), scope) {
                    Ok((option, scope)) => (option.clone(), scope),
                    Err(why) => return block(format!("the answer was not usable: {why}")),
                };
                let yes = AuthorizePermission {
                    approver: None,
                    option,
                    scope,
                    fingerprint: approval_fingerprint(call),
                    request_id: call.id.clone(),
                    reason: request.reason.clone(),
                };
                match self.authorize(call, &need, yes, context).await {
                    Ok(()) => Verdict::Allowed(None),
                    Err(why) => block(why),
                }
            }
        }
    }

    /// `Ok` decides; `Err` is what the person should weigh instead.
    async fn review(
        &self,
        call: &ToolCall,
        need: &Need,
        policy: Option<&everruns_contracts::tool_approval_policy::SessionToolApprovalPolicy>,
        context: &ToolContext,
    ) -> Result<Verdict, String> {
        let mut notes = policy
            .map(|p| p.org.trust_notes.clone())
            .unwrap_or_default();
        notes.extend(self.config.notes.iter().cloned());
        let risk = format!("permission {}", need.permission.name);
        let request = build_review_request(call, &risk, notes, context).await;
        let verdict = self.reviewer.review(&request, context).await;
        tracing::info!(
            target: "permissions.auto_review",
            session_id = %context.session_id,
            tool = %call.name,
            permission = %need.permission.name,
            ?verdict,
            "auto review"
        );
        match verdict {
            ReviewVerdict::Allow { .. } => Ok(Verdict::Run),
            ReviewVerdict::Block { reason, .. } => Ok(Verdict::Block {
                reason: format!(
                    "auto review refused `{}`: {reason}. Do not repeat the call unchanged.",
                    call.name
                ),
                said: Some(format!("Auto review refused `{}`: {reason}", call.name)),
            }),
            ReviewVerdict::AskPerson { reason, .. } => Err(reason),
            ReviewVerdict::Unavailable { .. } => {
                Err("Auto review could not decide, so a person decides".into())
            }
        }
    }

    fn defer(
        &self,
        call: ToolCall,
        def: &ToolDefinition,
        request: Box<PermissionRequest>,
        note: Option<String>,
    ) -> BeforeToolDecision {
        let (name, permission) = (call.name.clone(), request.permission.clone());
        park(
            call,
            def,
            PERMISSION_REQUEST_SECONDS,
            ApprovalMode::Normal,
            PERMISSION_RISK.into(),
            note,
            Some(request),
            |expires| {
                format!(
                    "This needs permission `{permission}`, so it did not run. A person has been \
                     asked. Their answer reaches you as a message that starts with \
                     \"{PERMISSION_ANSWER_OPENS}\"; after a yes, call `{name}` again with exactly the same \
                     arguments. If nobody answers by {expires}, treat it as \
                     a no. Do not try to reach the same outcome another way."
                )
            },
        )
    }
}

fn single(need: &Need) -> PermissionOption {
    PermissionOption {
        permission: need.permission.name.clone(),
        title: need.permission.title.clone(),
        includes: vec![need.permission.name.clone()],
        target: need.target.clone(),
        scopes: vec![PermissionScope::Once],
    }
}

fn refused(call: &ToolCall, need: &Need, note: Option<&str>) -> Verdict {
    let note = note
        .filter(|note| !note.trim().is_empty())
        .map(|note| format!(" They wrote: {note}"))
        .unwrap_or_default();
    Verdict::Block {
        reason: format!(
            "a person refused `{}`, so `{}` did not run.{note} Do not ask again or reach the same \
             outcome another way unless a person brings it up.",
            need.permission.name, call.name
        ),
        said: Some(format!("Refused: {}", need.permission.title)),
    }
}

fn names(settings: &PermissionSettings, permission: &ToolPermission) -> bool {
    settings
        .lookup(&permission.name, std::iter::empty())
        .is_some()
}

/// The names a tool without a declaration goes by, most telling first.
fn undeclared(call: &ToolCall, def: &ToolDefinition) -> Vec<ToolPermission> {
    let title = def.display_name().unwrap_or(&call.name).to_string();
    let named = |name: String| ToolPermission::new(name).title(title.clone());
    let mut all = Vec::new();
    if let Some((server, tool)) =
        everruns_contracts::runtime::mcp_server::parse_mcp_tool_name(def.name())
    {
        // Decision: GitHub's own MCP server merges the same pull requests as
        // the built-in tool, so one setting covers both.
        if server == "github" && tool == "merge_pull_request" {
            all.push(
                ToolPermission::new("github.pull_request.merge")
                    .title("Merge pull requests")
                    .target("github_repository", "{owner}/{repo}")
                    .ignore_target_case(),
            );
        }
        all.push(named(format!("{MCP_PERMISSION_PREFIX}{server}.{tool}")));
    } else {
        all.push(named(format!("{TOOL_PERMISSION_PREFIX}{}", call.name)));
    }
    all
}

async fn kept_in_session(context: &ToolContext) -> Result<Vec<PermissionGrant>, String> {
    match context.storage_store.as_ref() {
        Some(store) => session_grants(store.as_ref(), context.session_id).await,
        None => Ok(Vec::new()),
    }
}

#[async_trait]
impl BeforeToolHook for PermissionGate {
    async fn before_exec(
        &self,
        tool_call: ToolCall,
        tool_def: &ToolDefinition,
        context: &ToolContext,
    ) -> BeforeToolDecision {
        match self.decide(&tool_call, tool_def, context, false).await {
            Verdict::Run => BeforeToolDecision::Continue(tool_call),
            Verdict::Allowed(approver) => {
                record_answered(&tool_call, context, approver);
                BeforeToolDecision::Continue(tool_call)
            }
            Verdict::Block { reason, said } => BeforeToolDecision::Block {
                tool_call,
                reason,
                user_message: said,
            },
            Verdict::Ask(request, note) => self.defer(tool_call, tool_def, request, note),
        }
    }

    fn decides_permissions(&self) -> bool {
        true
    }

    async fn preview(
        &self,
        tool_call: &ToolCall,
        tool_def: &ToolDefinition,
        context: &ToolContext,
    ) -> Option<ToolResult> {
        // With someone to ask on the spot, only asking tells.
        if self.approver.is_some() {
            return None;
        }
        match self.decide(tool_call, tool_def, context, true).await {
            Verdict::Ask(request, note) => {
                match self.defer(tool_call.clone(), tool_def, request, note) {
                    BeforeToolDecision::Defer { result, .. } => Some(result),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}
