//! Shared materialization of human decisions and unattended approval outcomes.
use super::ToolApprovalDecision;
use chrono::{DateTime, Utc};
use everruns_contracts::execution_api::ToolApprovalAnswer;
use everruns_contracts::permissions::{
    MAX_NOTE_CHARS, PERMISSION_ANSWER_OPENS, PERMISSION_REQUEST_SECONDS, PermissionRequest,
    PermissionScope, clip,
};
use everruns_contracts::tool_approval_types::{
    StoredPermissionAnswer, StoredToolApproval, ToolApprovalRequired, always_decision_storage_key,
    one_off_decision_storage_key, permission_answer_storage_key,
};
/// How a pending request ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalOutcome {
    Decided(ToolApprovalDecision),
    /// Left out of a submission that answered its siblings.
    NotApproved,
    /// Nobody answered before the deadline.
    Expired,
}

impl ApprovalOutcome {
    pub fn label(self) -> &'static str {
        match self {
            Self::Decided(ToolApprovalDecision::Allow) => "allow",
            Self::Decided(ToolApprovalDecision::AllowAlways) => "allow_always",
            Self::Decided(ToolApprovalDecision::Reject) => "reject",
            Self::Decided(ToolApprovalDecision::RejectAlways) => "reject_always",
            Self::NotApproved => "not_approved",
            Self::Expired => "expired",
        }
    }

    pub fn allows(self) -> bool {
        matches!(
            self,
            Self::Decided(ToolApprovalDecision::Allow | ToolApprovalDecision::AllowAlways)
        )
    }

    /// What is recorded for the retried call to find. Silence records nothing:
    /// a retry asks again rather than inheriting a decision nobody made.
    pub fn stored_record(
        self,
        request: &ToolApprovalRequired,
        now: DateTime<Utc>,
    ) -> Option<(String, StoredToolApproval)> {
        let tool = request.tool.as_str();
        match self {
            Self::Decided(ToolApprovalDecision::Allow) => Some((
                one_off_decision_storage_key(&request.fingerprint),
                StoredToolApproval::one_off(tool, &request.fingerprint, true, now),
            )),
            Self::Decided(ToolApprovalDecision::Reject) => Some((
                one_off_decision_storage_key(&request.fingerprint),
                StoredToolApproval::one_off(tool, &request.fingerprint, false, now),
            )),
            Self::Decided(ToolApprovalDecision::AllowAlways) => Some((
                always_decision_storage_key(tool),
                StoredToolApproval::always(tool, true, now),
            )),
            Self::Decided(ToolApprovalDecision::RejectAlways) => Some((
                always_decision_storage_key(tool),
                StoredToolApproval::always(tool, false, now),
            )),
            Self::NotApproved | Self::Expired => None,
        }
    }

    /// The decision as the person would say it. The request is engine-authored,
    /// so nothing in the transcript claims the synthetic call and its result
    /// never reaches the model; this line is what does.
    pub fn spoken(self, tool: &str) -> String {
        match self {
            Self::Decided(ToolApprovalDecision::Allow) => format!(
                "I approved `{tool}` this once. Call it again now with exactly the same arguments."
            ),
            Self::Decided(ToolApprovalDecision::AllowAlways) => format!(
                "I approved `{tool}` for the rest of this session. Call it again now with the same arguments."
            ),
            Self::Decided(ToolApprovalDecision::Reject) => format!(
                "I rejected `{tool}`. Don't run it, and don't try to get the same result another way."
            ),
            Self::Decided(ToolApprovalDecision::RejectAlways) => {
                format!("I rejected `{tool}` for the rest of this session. Don't call it again.")
            }
            Self::NotApproved => {
                format!("I didn't approve `{tool}`, so it must not run.")
            }
            Self::Expired => format!(
                "I didn't answer the approval request for `{tool}` in time, so it is not approved. Don't run it."
            ),
        }
    }
}

/// Read a person's answer to a permission request: what they allowed and for
/// how long, or what they said with a no. `Err` is said to them.
///
/// Clients that only know allow and reject keep working: "allow always" means
/// this chat, the longest they were ever told it means.
pub fn permission_answer(
    request_id: &str,
    request: &PermissionRequest,
    answer: &ToolApprovalAnswer,
) -> Result<StoredPermissionAnswer, String> {
    let allow = matches!(
        answer.decision,
        ToolApprovalDecision::Allow | ToolApprovalDecision::AllowAlways
    );
    let chat = answer.scope.is_none()
        && answer.decision == ToolApprovalDecision::AllowAlways
        && request
            .choose(answer.permission.as_deref(), Some(PermissionScope::Chat))
            .is_ok();
    let (option, scope) = if allow {
        let scope = chat.then_some(PermissionScope::Chat).or(answer.scope);
        request.choose(answer.permission.as_deref(), scope)?
    } else {
        request.choose(None, None)?
    };
    Ok(StoredPermissionAnswer {
        option: option.clone(),
        scope,
        request_id: request_id.to_string(),
        reason: request.reason.clone(),
        note: (!allow)
            .then(|| {
                answer
                    .note
                    .as_deref()
                    .map(|note| clip(note, MAX_NOTE_CHARS))
            })
            .flatten()
            .filter(|note| !note.is_empty()),
    })
}

/// Turn a person's answer to a permission request into what the session keeps
/// and what the agent is told. Shared by every authority that parks a turn.
/// `Err` is said to the person.
pub fn settle_permission_answer(
    request_id: &str,
    required: &ToolApprovalRequired,
    answer: &ToolApprovalAnswer,
    authorizer: Option<uuid::Uuid>,
    turn: everruns_contracts::typed_id::TurnId,
    now: DateTime<Utc>,
) -> Result<(String, StoredToolApproval, String), String> {
    let request = required
        .permission
        .as_deref()
        .ok_or("the request asks for no permission")?;
    let chosen = permission_answer(request_id, request, answer)?;
    let allows = ApprovalOutcome::Decided(answer.decision).allows();
    // A request about one person's own account is theirs to answer, whoever
    // else can reach the session. A no is anyone's: it gives nothing away.
    let people = &request.approvers.people;
    let named = authorizer.is_some_and(|id| people.contains(&id.to_string()));
    if allows && !people.is_empty() && !named {
        return Err("only the person whose account this uses can allow it".into());
    }
    let said = permission_spoken(answer.decision, required, &chosen);
    let (key, mut record) =
        permission_record(answer.decision, required, request, chosen, turn, now);
    if record.allow {
        record.authorizer_user_id = authorizer;
    }
    Ok((key, record, said))
}

/// What the permission gate finds when the call is retried.
///
/// A yes for one call is keyed by that call. A longer yes, and any no, is
/// keyed by the permission and its target, so the retry finds it whatever the
/// arguments. Both belong to the turn they answer, whose person they are about;
/// only an explicit "reject always" outlasts it.
pub(crate) fn permission_record(
    decision: ToolApprovalDecision,
    required: &ToolApprovalRequired,
    request: &PermissionRequest,
    answer: StoredPermissionAnswer,
    turn: everruns_contracts::typed_id::TurnId,
    now: DateTime<Utc>,
) -> (String, StoredToolApproval) {
    let allow = matches!(
        decision,
        ToolApprovalDecision::Allow | ToolApprovalDecision::AllowAlways
    );
    let (key, mut record) = if allow && answer.scope == PermissionScope::Once {
        (
            one_off_decision_storage_key(&required.fingerprint),
            StoredToolApproval::one_off(&required.tool, &required.fingerprint, true, now),
        )
    } else {
        let mut record = StoredToolApproval::always(&required.tool, allow, now);
        if allow {
            record.expires_at =
                Some(now + chrono::Duration::seconds(PERMISSION_REQUEST_SECONDS as i64));
        }
        (
            permission_answer_storage_key(&request.permission, request.target.as_ref()),
            record,
        )
    };
    if decision != ToolApprovalDecision::RejectAlways {
        record.turn_id = Some(turn);
    }
    record.permission = Some(Box::new(answer));
    (key, record)
}

/// A permission answer as the person would say it.
fn permission_spoken(
    decision: ToolApprovalDecision,
    required: &ToolApprovalRequired,
    answer: &StoredPermissionAnswer,
) -> String {
    let what = match &answer.option.target {
        Some(target) => format!("\"{}\" ({})", answer.option.title, target.id),
        None => format!("\"{}\"", answer.option.title),
    };
    if matches!(
        decision,
        ToolApprovalDecision::Allow | ToolApprovalDecision::AllowAlways
    ) {
        let how_long = match answer.scope {
            PermissionScope::Once => "this once",
            PermissionScope::Chat => "for the rest of this chat",
            PermissionScope::Always => "from now on",
        };
        return format!(
            "{PERMISSION_ANSWER_OPENS} I allowed {what} {how_long}. It has not run yet: call `{}` again now with exactly the same arguments.",
            required.tool
        );
    }
    let note = answer
        .note
        .as_ref()
        .map(|note| format!(" {note}"))
        .unwrap_or_default();
    format!(
        "{PERMISSION_ANSWER_OPENS} I said no to {what}, so don't do it, and don't try to get the same result another way.{note}"
    )
}
