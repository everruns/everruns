//! The calls the control plane's injected servers run for a session on a
//! data plane (`injected/hosted.rs`): a hosted capability's tools, the
//! platform commands, a session's Memory, the turn's person's MCP servers,
//! and the credentials of a session's native integrations. This is their
//! one dispatcher, run in process as the org's internal caller with the
//! org's feature flags: the same caller, checks and failures a v1 worker's
//! `ExecuteCommand` gets (a session of another org is not found).
//!
//! Decisions:
//! - A call is named here ([`CALLS`]), never by a data plane: the servers
//!   build each one from a session token the data plane signed, which names
//!   the session, its org and the person (`act`). Nothing crosses a link
//!   but MCP over TLS.
//! - A platform tool's call ([`PLATFORM_COMMAND`], Platform Chat) runs on
//!   the command catalog as the token's person, never as the internal
//!   caller: the session must resolve `platform` and the person must still
//!   be an org member, with their current role (THREAT[TM-AGENT-017]).
//! - A call that acts as the turn's person (a connection token, a GitHub
//!   token, the agent's service key, the person's MCP servers, a script
//!   save) records the turn's invocation first, from the token's person and
//!   the session's agent, as v1 records it when the message comes through
//!   its API ([`record_turn`]). A v2 session's messages reach the shard
//!   without the control plane, so without it every credential check that
//!   reads the invocation (which person's connection, which responder's
//!   service identity) would find none and answer nothing. Only for a
//!   session the data plane runs, once per turn; a person who is no longer
//!   a member records nothing, so the lookup acts as no one and asks again
//!   next time (fail closed).
//! - A Slack action ([`SLACK_ACTION`]) runs as the bot of the endpoint the
//!   session came through, resolved within the org; its token stays here.
//! - Each call is counted by name and outcome
//!   (`everruns_injected_calls_total`).

use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::typed_id::{MessageId, SessionId};

use super::ControlPlane;
use crate::domains::common::Ctx;

/// A call one of the injected servers runs.
#[derive(Debug, PartialEq, Eq)]
pub struct Call {
    pub name: &'static str,
    /// The v1 worker command that answers it, where one does.
    pub command: &'static str,
    /// Whether it acts as the turn's person ([`record_turn`]).
    pub person: bool,
}

pub const CONNECTION_TOKEN: &str = "connection_token";
pub const MCP_CONNECTION_TOKEN: &str = "mcp_connection_token";
pub const GITHUB_TOKEN: &str = "github_token";
pub const SERVICE_API_KEY: &str = "service_api_key";
pub const CREDENTIAL_SERVICE: &str = "credential_service";
pub const KNOWLEDGE: &str = "knowledge";
pub const POPPY_CALL: &str = "poppy_call";
pub const PLATFORM_COMMAND: &str = "platform_command";
pub const SLACK_ACTION: &str = "slack_action";
pub const MEMORY_FILE: &str = "memory_file";
pub const USER_MCP_STORE: &str = "user_mcp_store";
pub const USER_MCP_SERVERS: &str = "user_mcp_servers";
pub const SESSION_SPEND: &str = "session_spend";
pub const AGENT_SCRIPTS: &str = "agent_scripts";
pub const AGENT_SCRIPT_SAVE: &str = "agent_script_save";
pub const PLUGINS_CALL: &str = "plugins_call";
pub const SUBAGENT_SANDBOX: &str = "subagent_sandbox";
pub const PROVIDER_CREDENTIALS: &str = "provider_credentials";
pub const SELF_SETUP: &str = "self_setup";
pub const PERSONAL_BROWSER: &str = "personal_browser";
pub const SESSION_CREATION: &str = "session_creation";
pub const ROLES: &str = everruns_contracts::runtime::capabilities::injected::ROLES;
pub const PERMISSIONS: &str = everruns_contracts::runtime::capabilities::injected::PERMISSIONS;

const fn call(name: &'static str, command: &'static str, person: bool) -> Call {
    Call {
        name,
        command,
        person,
    }
}

/// Every call, by name.
pub const CALLS: &[Call] = &[
    call(CONNECTION_TOKEN, "worker_get_connection_token", true),
    call(
        MCP_CONNECTION_TOKEN,
        "worker_get_mcp_connection_token",
        true,
    ),
    call(GITHUB_TOKEN, "worker_get_github_token", true),
    call(
        SERVICE_API_KEY,
        "worker_get_service_api_key_connection",
        true,
    ),
    call(CREDENTIAL_SERVICE, "worker_credentials", true),
    call(KNOWLEDGE, "worker_knowledge", false),
    call(POPPY_CALL, "worker_poppy_call", false),
    // The person is the command catalog's caller, not a recorded turn.
    call(PLATFORM_COMMAND, "platform_command_surface", false),
    call(SLACK_ACTION, "slack_action", false),
    call(MEMORY_FILE, "memory_file", false),
    call(USER_MCP_STORE, "user_mcp_store", true),
    call(USER_MCP_SERVERS, "user_mcp_servers", true),
    call(SESSION_SPEND, "worker_get_session_spend", false),
    call(AGENT_SCRIPTS, "list_agent_scripts", false),
    call(AGENT_SCRIPT_SAVE, "agent_script_save", true),
    call(PLUGINS_CALL, "worker_plugins_call", false),
    // No v1 command: a v1 subagent's create pins its sandbox itself.
    call(SUBAGENT_SANDBOX, "subagent_sandbox", false),
    // No v1 command: a v1 worker asks the same resolver over its own rpc
    // (`GetDefaultProviderCredentials` and the model lookups).
    call(PROVIDER_CREDENTIALS, "provider_credentials", false),
    // Acts as the turn's person: their invocation is the one the check
    // reads, as a v1 worker's `AuthorizeSessionCreation` rpc reads it.
    call(SESSION_CREATION, "authorize_session_creation", true),
    // The person is the commands' caller, not a recorded turn. No v1 command.
    call(SELF_SETUP, "self_setup", false),
    // The person is the one recorded for the turn. No v1 command.
    call(PERSONAL_BROWSER, "personal_browser", false),
    // Acts as the turn's person: their recorded invocation is whose roles
    // count (`roles::worker`).
    call(ROLES, "worker_roles", true),
    // Acts as the turn's person: whose grants count and who may say yes for
    // them (`permissions::worker`).
    call(PERMISSIONS, "worker_permissions", true),
];

/// The call named `name`.
pub fn by_name(name: &str) -> Option<&'static Call> {
    CALLS.iter().find(|call| call.name == name)
}

/// A call's answer: a value, or a refusal with its
/// `proto::command_error::Kind`.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Value(serde_json::Value),
    Error { kind: i32, message: String },
}

/// Run `call` with `params` as `ctx` (the org's internal caller).
pub async fn answer(
    cp: &ControlPlane,
    ctx: &Ctx,
    call: &Call,
    params: serde_json::Value,
) -> anyhow::Result<Answer> {
    // THREAT[TM-AGENT-017]: a call is for the session its token names
    // (the hosted tools set `session_id` from the token, never from the
    // data plane's request), and that session must be the token's org's
    // own, whatever the command behind it checks. A token is scoped to what
    // its session may do, decided here against this control plane's
    // records (user, 2026-12-04).
    if let Some(session) = params["session_id"]
        .as_str()
        .and_then(|id| SessionId::parse(id).ok())
        && ctx.db.session_org_id(session).await? != Some(ctx.org_id())
    {
        return Ok(Answer::Error {
            kind: everruns_internal_protocol::proto::command_error::Kind::NotFound as i32,
            message: "Session not found".to_owned(),
        });
    }
    let recorded = if call.person {
        record_turn(cp, ctx, &params).await
    } else {
        Ok(())
    };
    let answer = match dispatch_after_recording(call, recorded, || run(cp, ctx, call, params)) {
        Ok(dispatch) => dispatch.await,
        Err(refused) => Ok(refused),
    };
    let outcome = match &answer {
        Ok(Answer::Value(_)) => "ok",
        Ok(Answer::Error { .. }) => "refused",
        Err(_) => "failed",
    };
    metrics::counter!(
        "everruns_injected_calls_total",
        "call" => call.name,
        "outcome" => outcome,
    )
    .increment(1);
    answer
}

/// A failed person record must not let a roles or permissions handler answer
/// as the agent.
/// Dispatch is lazy so no role query starts before this identity boundary.
fn dispatch_after_recording<T>(
    call: &Call,
    recorded: anyhow::Result<()>,
    dispatch: impl FnOnce() -> T,
) -> std::result::Result<T, Answer> {
    if let Err(error) = recorded {
        tracing::warn!(call = call.name, error = %error.with_causes(), "could not record the turn's invocation");
        if call.name == ROLES || call.name == PERMISSIONS {
            return Err(Answer::Error {
                kind: everruns_internal_protocol::proto::command_error::Kind::Unavailable as i32,
                message:
                    "Roles and permissions are unavailable until this turn's identity is recorded"
                        .into(),
            });
        }
    }
    Ok(dispatch())
}

async fn run(
    cp: &ControlPlane,
    ctx: &Ctx,
    call: &Call,
    params: serde_json::Value,
) -> anyhow::Result<Answer> {
    match call.name {
        // A platform tool's call (Platform Chat) is not an internal
        // command: it runs on the command catalog as the token's person.
        PLATFORM_COMMAND => Ok(
            match crate::worker_link::platform_command_surface::data_plane_call(ctx, &params).await
            {
                Ok(output) => Answer::Value(serde_json::Value::String(output)),
                Err((kind, message)) => Answer::Error {
                    kind: kind as i32,
                    message,
                },
            },
        ),
        MEMORY_FILE => Ok(Answer::Value(super::memory::answer(ctx, &params).await)),
        SLACK_ACTION => Ok(Answer::Value(slack_action(ctx, &params).await)),
        USER_MCP_STORE => Ok(Answer::Value(super::user_mcp::store(ctx, &params).await)),
        USER_MCP_SERVERS => Ok(Answer::Value(super::user_mcp::servers(ctx, &params).await)),
        AGENT_SCRIPTS => super::agent_scripts::list(cp, ctx, &params).await,
        AGENT_SCRIPT_SAVE => super::agent_scripts::save(cp, ctx, &params).await,
        SELF_SETUP => super::self_setup::answer(ctx, &params).await,
        PERSONAL_BROWSER => super::personal_browser::answer(ctx, &params).await,
        SUBAGENT_SANDBOX => super::subagents::sandbox(cp, ctx, &params).await,
        PROVIDER_CREDENTIALS => super::providers::credentials(ctx, &params).await,
        SESSION_CREATION => super::subagents::authorize_creation(cp, ctx, &params).await,
        // The v1 command takes the turn's input message as a bare UUID; a
        // scoped credential is never used outside a turn.
        CREDENTIAL_SERVICE => {
            let mut params = params;
            let Some(message) = params["input_message_id"].as_str().and_then(input_message) else {
                return Ok(Answer::Error {
                    kind: everruns_internal_protocol::proto::command_error::Kind::Forbidden as i32,
                    message: "Scoped credentials are only used inside a turn.".to_owned(),
                });
            };
            params["input_message_id"] = serde_json::Value::String(message.uuid().to_string());
            dispatch(call, params, ctx).await
        }
        _ => dispatch(call, params, ctx).await,
    }
}

/// `call`'s v1 worker command, run as `ctx`.
async fn dispatch(call: &Call, params: serde_json::Value, ctx: &Ctx) -> anyhow::Result<Answer> {
    Ok(
        match crate::domains::common::dispatch(call.command, params, ctx).await {
            Ok(json) => Answer::Value(serde_json::from_str(&json)?),
            Err(error) => {
                let error = crate::worker_link::grpc::command_error_to_proto(error);
                Answer::Error {
                    kind: error.kind,
                    message: error.message,
                }
            }
        },
    )
}

/// Record the invocation of the turn a call names (`input_message_id`) on
/// a session the data plane runs, as v1 does when the message comes
/// through its API: the token's person (`acting_user`,
/// `null` for a channel message or a trigger) with their default runtime
/// identity, and the session's agent as the responder. The checks are the
/// v1 ones (`record_runtime_invocation_with`): an active member, an active
/// agent of the org. A call outside a turn, a v1 session's, or one already
/// recorded is left alone.
async fn record_turn(
    cp: &ControlPlane,
    ctx: &Ctx,
    params: &serde_json::Value,
) -> anyhow::Result<()> {
    let Some(message) = params["input_message_id"].as_str().and_then(input_message) else {
        return Ok(());
    };
    let Some(session) = params["session_id"]
        .as_str()
        .and_then(|id| SessionId::parse(id).ok())
    else {
        return Ok(());
    };
    let org_id = ctx.org_id();
    if !super::sessions::runs_on_data_plane(cp, org_id, session).await?
        || ctx
            .db
            .runtime_invocation_exists(session, message.uuid())
            .await?
    {
        return Ok(());
    }
    // Another org's session: the call itself refuses it.
    let Some(row) = ctx.db.get_session(org_id, session).await? else {
        return Ok(());
    };
    let person = match params["acting_user"].as_str() {
        None => None,
        Some(user) => {
            let user = uuid::Uuid::parse_str(user)?;
            Some((user, ctx.db.default_actor(org_id, user).await?))
        }
    };
    ctx.db
        .record_runtime_invocation_with(
            org_id,
            session,
            message.uuid(),
            person.as_ref().map(|(_, subject)| subject.id),
            person.as_ref().map(|(user, _)| *user),
            row.agent_id.map(|agent| agent.uuid()),
            crate::storage::runtime_identity::InvocationRows {
                default_subject: person.as_ref().map(|(user, subject)| (*user, subject)),
                responder: None,
            },
        )
        .await
}

/// An input message id as a call names it: prefixed or a bare UUID.
pub(super) fn input_message(id: &str) -> Option<MessageId> {
    MessageId::parse(id)
        .ok()
        .or_else(|| uuid::Uuid::parse_str(id).ok().map(MessageId::from_uuid))
}

/// A Slack action for one session of the org (`SLACK_ACTION`), as the bot
/// of the Slack endpoint the session came through, as a v1 worker's
/// `InvokeSlackAction`: the session is read within the org, so another
/// org's session has no endpoint, and the bot token stays here.
async fn slack_action(ctx: &Ctx, params: &serde_json::Value) -> serde_json::Value {
    use everruns_contracts::slack_action::{SlackAction, SlackActionError};
    let session = params["session_id"]
        .as_str()
        .and_then(|id| everruns_contracts::typed_id::SessionId::parse(id).ok());
    let action = serde_json::from_value::<SlackAction>(params["action"].clone());
    let outcome = match (session, action) {
        (Some(session), Ok(action)) => {
            crate::channels::slack::actions::in_process_invoker(
                &ctx.db,
                ctx.encryption.as_ref(),
                ctx.egress_service.clone(),
                ctx.org_id(),
                session,
            )
            .invoke(action)
            .await
        }
        (None, _) => Err(SlackActionError::InvalidArgument(
            "invalid session_id".into(),
        )),
        (_, Err(error)) => Err(SlackActionError::InvalidArgument(format!(
            "invalid Slack action: {error}"
        ))),
    };
    match outcome {
        Ok(outcome) => serde_json::json!({ "outcome": outcome }),
        Err(error) => serde_json::json!({ "error": error }),
    }
}

#[cfg(test)]
mod role_recording_tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_failed_person_record_never_queries_roles_or_borrows_agent_authority() {
        let Some(call) = by_name(ROLES) else {
            panic!("roles call missing")
        };
        let queried = Cell::new(false);
        let result = dispatch_after_recording(
            call,
            Err(anyhow::anyhow!("invocation storage unavailable")),
            || {
                queried.set(true);
                Answer::Value(serde_json::json!({"kind": "authority", "roles": ["Owner"]}))
            },
        );
        assert!(
            !queried.get(),
            "the roles handler must not run after failed recording"
        );
        assert!(matches!(result, Err(Answer::Error { kind, .. })
            if kind == everruns_internal_protocol::proto::command_error::Kind::Unavailable as i32));
    }

    #[test]
    fn successful_person_and_unattended_records_keep_their_role_answers() {
        let Some(call) = by_name(ROLES) else {
            panic!("roles call missing")
        };
        for actor in ["bound speaker", "agent itself"] {
            let result = dispatch_after_recording(call, Ok(()), || {
                Answer::Value(serde_json::json!({"actor": actor, "roles": ["Maintainer"]}))
            });
            assert!(matches!(result, Ok(Answer::Value(value)) if value["actor"] == actor));
        }
    }

    #[test]
    fn unrelated_lookup_recording_failure_keeps_its_existing_dispatch_behavior() {
        let Some(call) = by_name(CONNECTION_TOKEN) else {
            panic!("connection call missing")
        };
        let result =
            dispatch_after_recording(call, Err(anyhow::anyhow!("recording failed")), || {
                Answer::Value(serde_json::json!("existing connection answer"))
            });
        assert!(matches!(result, Ok(Answer::Value(_))));
    }
}
