//! GitHub triggers: GitHub events delivered through the agent's own GitHub App.
//!
//! Design decisions:
//! - **No per-trigger secret.** A GitHub trigger listens on the webhook of the
//!   GitHub App its agent's identity created ("Connect GitHub",
//!   `crate::github_apps`). GitHub signs every delivery with that App's
//!   webhook secret, so the ingress authenticates the App once and fans the
//!   event out to the identity's GitHub triggers.
//! - **Same credential for events and actions.** The session runs as the
//!   agent's identity, whose `github` connection is that App's installation,
//!   so the agent answers with the identity that received the event.
//! - **Unsubscribed events are not recorded.** An App receives every event
//!   type it subscribes to; recording each one a trigger ignores would flood
//!   the delivery log. Repository and custom-filter misses are recorded as
//!   `filtered`, since those are the ones a user debugs.
//! - **The App never wakes itself.** Events sent by the App's own bot are
//!   dropped, so a comment the agent posts cannot trigger it again. CI results
//!   (`workflow_run`, `check_suite`, `check_run`, `status`) are the exception:
//!   GitHub names the pusher as their sender, but the result is CI's, so an
//!   agent can watch the checks on its own pull requests.
//! - **CI results are events too.** `workflow_run` and `check_suite`
//!   deliveries carry a `github.ci` object (workflow, branch, conclusion and a
//!   normalized `outcome`) and a per-workflow-and-branch subject, so a watcher
//!   keeps one conversation per thing it watches
//!   (knowledge/runtime-resources/proactive-agents.md, D1).
//! - Everything after normalization (dedupe on `X-GitHub-Delivery`, per pull
//!   request sessions, filters, delivery log) is the shared event pipeline in
//!   [`super::events`].

use super::events::{self, TriggerEvent, TriggerEventOutcome, TriggerEventRoute};
use super::queries as q;
use super::types::{CreateAgentTriggerRequest, UpdateAgentTriggerRequest};
use crate::domains::agent_triggers::record::{
    AgentTrigger, AgentTriggerType, GitHubTriggerConfig, TriggerEventFilter, TriggerFilterCondition,
};
use crate::domains::common::{CommandError, Ctx};
use crate::domains::messages::MessageService;
use crate::domains::sessions::SessionService;
use crate::github_apps::{EVERRUNS_APP_CONNECTION_TYPE, GITHUB_PROVIDER};
use crate::storage::AgentRow;
use crate::storage::AgentTriggerRow;
use crate::storage::GitHubAppRow;
use crate::storage::StorageBackend;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::typed_id::{ActorId, AgentId, TriggerId};
use serde_json::{Value, json};
use std::sync::Arc;

/// Events a GitHub trigger subscribes to when the request names none: the
/// moments a pull request summary is worth (re)writing.
pub const DEFAULT_EVENTS: &[&str] = &[
    "pull_request.opened",
    "pull_request.reopened",
    "pull_request.synchronize",
    "pull_request.ready_for_review",
];

const MAX_LIST_LEN: usize = 50;

pub use everruns_core::triggers_github::GitHubDelivery;

/// What one delivery did to one trigger.
#[derive(Debug)]
pub struct GitHubDispatch {
    pub trigger_id: TriggerId,
    pub outcome: Result<TriggerEventOutcome, CommandError>,
}

// ============================================================================
// Configuration
// ============================================================================

/// Build the stored config for a new GitHub trigger.
///
/// The agent's identity must already hold a GitHub App: without one, nothing
/// would ever deliver events to this trigger.
pub(super) async fn create_config(
    ctx: &Ctx,
    agent: &AgentRow,
    req: &CreateAgentTriggerRequest,
    target: Option<super::record::ScheduleTriggerTarget>,
) -> Result<Value, CommandError> {
    let identity_id = agent.actor_id.ok_or_else(connect_first)?;
    // The agent's own App, or a shared Everruns App link it chose: either has
    // a webhook that delivers events to this trigger.
    let has_app = ctx
        .db
        .get_github_app_for_identity(ctx.org_id(), identity_id)
        .await?
        .is_some();
    let chose_everruns_app = || async {
        ctx.db
            .get_actor_connection(identity_id, GITHUB_PROVIDER)
            .await
            .map(|row| row.is_some_and(|row| row.connection_type == EVERRUNS_APP_CONNECTION_TYPE))
    };
    if !has_app && !chose_everruns_app().await? {
        return Err(connect_first());
    }
    let config = GitHubTriggerConfig {
        events: normalize_events(req.github_events.clone())?,
        repositories: normalize_repositories(req.repositories.clone())?,
        session_mode: req.session_mode,
        message: require_message(&req.message)?,
        filter: events::optional_filter(req.filter.clone())?,
        target,
        script: req.script.clone(),
        wake_if: req.wake_if.clone(),
    };
    to_value(&config)
}

/// Apply a partial update to a stored GitHub trigger config.
pub(super) async fn update_config(
    ctx: &Ctx,
    agent: &AgentRow,
    trigger: &AgentTrigger,
    req: &UpdateAgentTriggerRequest,
) -> Result<Value, CommandError> {
    let mut config = trigger
        .github_config()
        .map_err(|_| CommandError::bad_request("Invalid stored GitHub trigger configuration"))?;
    if let Some(list) = &req.github_events {
        config.events = normalize_events(Some(list.clone()))?;
    }
    if let Some(list) = &req.repositories {
        config.repositories = normalize_repositories(Some(list.clone()))?;
    }
    if let Some(mode) = req.session_mode {
        events::validate_trigger_binding(mode, true)?;
        config.session_mode = mode;
    }
    if let Some(message) = &req.message {
        config.message = require_message(message)?;
    }
    if let Some(filter) = &req.filter {
        config.filter = events::optional_filter(Some(filter.clone()))?;
    }
    match super::channel_target::requested(
        req.target_channel_id.clone(),
        req.target_binding_key.clone(),
    )? {
        Some(Some((channel_id, binding_key))) => {
            config.target = Some(
                super::channel_target::validate(
                    ctx,
                    AgentTriggerType::GitHub,
                    agent,
                    &channel_id,
                    &binding_key,
                )
                .await?,
            );
        }
        Some(None) => config.target = None,
        None => {}
    }
    config.script =
        super::script_target::updated(ctx, agent, req.script.clone(), config.script).await?;
    config.wake_if = super::wake_check::updated(req.wake_if.clone(), config.wake_if)?;
    super::wake_check::validate_target(
        config.target.as_ref(),
        config.script.as_ref(),
        config.wake_if.as_ref(),
    )?;
    to_value(&config)
}

fn connect_first() -> CommandError {
    CommandError::bad_request(
        "A GitHub trigger needs GitHub connected on the agent's identity first",
    )
}

fn to_value(config: &GitHubTriggerConfig) -> Result<Value, CommandError> {
    serde_json::to_value(config).map_err(|e| CommandError::internal(e.into()))
}

fn require_message(message: &str) -> Result<String, CommandError> {
    if message.trim().is_empty() {
        return Err(CommandError::bad_request(
            "GitHub trigger requires a non-empty message",
        ));
    }
    Ok(message.to_string())
}

fn is_event_token(token: &str) -> bool {
    !token.is_empty()
        && token
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// `name` or `name.action`, lowercase; defaults when none are given.
fn normalize_events(events: Option<Vec<String>>) -> Result<Vec<String>, CommandError> {
    let mut events: Vec<String> = events
        .unwrap_or_default()
        .into_iter()
        .map(|event| event.trim().to_ascii_lowercase())
        .filter(|event| !event.is_empty())
        .collect();
    if events.is_empty() {
        return Ok(DEFAULT_EVENTS
            .iter()
            .map(|event| event.to_string())
            .collect());
    }
    if events.len() > MAX_LIST_LEN {
        return Err(CommandError::bad_request(format!(
            "A GitHub trigger may subscribe to at most {MAX_LIST_LEN} events"
        )));
    }
    for event in &events {
        let mut parts = event.splitn(2, '.');
        let name_ok = parts.next().is_some_and(is_event_token);
        let action_ok = parts.next().is_none_or(is_event_token);
        if !name_ok || !action_ok {
            return Err(CommandError::bad_request(format!(
                "Invalid GitHub event '{event}': use an event name such as pull_request, \
                 optionally with an action such as pull_request.opened"
            )));
        }
    }
    events.sort();
    events.dedup();
    Ok(events)
}

/// `owner/name`, compared case-insensitively as GitHub does.
pub(super) fn normalize_repositories(
    repositories: Option<Vec<String>>,
) -> Result<Vec<String>, CommandError> {
    let mut repositories: Vec<String> = repositories
        .unwrap_or_default()
        .into_iter()
        .map(|repo| repo.trim().to_ascii_lowercase())
        .filter(|repo| !repo.is_empty())
        .collect();
    if repositories.len() > MAX_LIST_LEN {
        return Err(CommandError::bad_request(format!(
            "A GitHub trigger may name at most {MAX_LIST_LEN} repositories"
        )));
    }
    let segment_ok = |segment: &str| {
        !segment.is_empty()
            && segment != "."
            && segment != ".."
            && segment
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    for repo in &repositories {
        let valid = repo
            .split_once('/')
            .is_some_and(|(owner, name)| segment_ok(owner) && segment_ok(name));
        if !valid {
            return Err(CommandError::bad_request(format!(
                "Invalid repository '{repo}': use owner/name"
            )));
        }
    }
    repositories.sort();
    repositories.dedup();
    Ok(repositories)
}

// ============================================================================
// Delivery
// ============================================================================

/// The normalized GitHub facts templates and filters read as `github.*`.
use everruns_core::triggers_github::{event_key, github_context, subject};

pub(super) fn subscribes(config: &GitHubTriggerConfig, event: &str, action: Option<&str>) -> bool {
    let with_action = event_key(event, action);
    config
        .events
        .iter()
        .any(|subscribed| subscribed == event || *subscribed == with_action)
}

/// Who one verified delivery may reach: the agents in one org whose service
/// actor acts through the App that received it.
///
/// Decision: an agent App's webhook reaches the one identity that created the
/// App; the shared Everruns App's webhook reaches every agent in the linking
/// org that chose that installation (`everruns_app` rows, D3). Both go through
/// the same trigger pipeline below.
#[derive(Debug, Clone)]
pub struct GitHubDeliveryRecipients {
    pub org_id: i64,
    /// The receiving App's bot (`<slug>[bot]`); its own events are dropped so
    /// an agent's comment never wakes it again. `None` when unknown.
    pub bot_login: Option<String>,
    /// Service actors whose agents' GitHub triggers are candidates.
    pub identities: Vec<ActorId>,
    /// The shared App installation an org link received this delivery for;
    /// it wakes Agent source bindings that read through that link.
    pub org_link_installation: Option<i64>,
}

impl GitHubDeliveryRecipients {
    /// A per-agent App's delivery: the identity that created it.
    pub fn agent_app(app: &GitHubAppRow) -> Self {
        Self {
            org_id: app.org_id,
            bot_login: Some(format!("{}[bot]", app.slug)),
            identities: vec![app.actor_id],
            org_link_installation: None,
        }
    }

    /// A shared Everruns App delivery for an installation `org_id` links:
    /// every agent in the org that chose it.
    pub async fn everruns_app(
        db: &StorageBackend,
        org_id: i64,
        installation_id: i64,
        app_slug: Option<&str>,
    ) -> Result<Self, CommandError> {
        Ok(Self {
            org_id,
            bot_login: app_slug.map(|slug| format!("{slug}[bot]")),
            identities: db
                .list_everruns_app_identities(org_id, installation_id)
                .await?,
            org_link_installation: Some(installation_id),
        })
    }
}

/// Whether the receiving App's own bot sent this event. CI results never
/// count: their sender is whoever pushed, not the author of the result.
fn sent_by_bot(bot_login: Option<&str>, event: &str, payload: &Value) -> bool {
    let Some(bot_login) = bot_login else {
        return false;
    };
    if matches!(
        event,
        "workflow_run" | "check_suite" | "check_run" | "status"
    ) {
        return false;
    }
    payload
        .pointer("/sender/login")
        .and_then(Value::as_str)
        .is_some_and(|login| login.eq_ignore_ascii_case(bot_login))
}

/// Hand one verified delivery to every GitHub trigger of the recipients.
pub async fn dispatch_github_delivery(
    db: &Arc<StorageBackend>,
    session_service: &SessionService,
    message_service: &MessageService,
    host: events::ChannelHost<'_>,
    recipients: &GitHubDeliveryRecipients,
    delivery: &GitHubDelivery,
    request_id: Option<String>,
) -> Result<Vec<GitHubDispatch>, CommandError> {
    // Source reconciliation also consumes pushes made by this App's own bot.
    // Only installation-scoped, signed recipients reach this routing boundary.
    if delivery.event == "push"
        && let (Some(repo), Some(branch)) = (
            delivery
                .payload
                .pointer("/repository/id")
                .and_then(Value::as_i64),
            delivery
                .payload
                .get("ref")
                .and_then(Value::as_str)
                .and_then(|r| r.strip_prefix("refs/heads/")),
        )
    {
        let identities: Vec<_> = recipients.identities.iter().map(|id| id.uuid()).collect();
        db.request_agent_source_push(
            recipients.org_id,
            &identities,
            recipients.org_link_installation,
            repo,
            branch,
        )
        .await?;
    }
    if recipients.identities.is_empty()
        || sent_by_bot(
            recipients.bot_login.as_deref(),
            &delivery.event,
            &delivery.payload,
        )
    {
        return Ok(Vec::new());
    }
    let triggers = db
        .list_agent_triggers(recipients.org_id, None, false)
        .await?
        .into_iter()
        .filter(|row| {
            row.enabled
                && row.status == "active"
                && row.trigger_type == AgentTriggerType::GitHub.to_string()
        });

    let mut results = Vec::new();
    for row in triggers {
        let Some(agent) = db
            .get_agent(row.org_id, row.agent_id)
            .await?
            .filter(|agent| agent.status == "active" && !agent.exposures_suspended)
            .filter(|agent| {
                agent
                    .actor_id
                    .is_some_and(|id| recipients.identities.contains(&id))
            })
        else {
            continue;
        };
        let Ok(agent_public) = agent.public_id.parse::<AgentId>() else {
            continue;
        };
        let trigger = q::row_to_trigger(row.clone(), agent_public, None);
        let Ok(config) = trigger.github_config() else {
            tracing::warn!(trigger_id = %row.id, "invalid GitHub trigger configuration");
            continue;
        };
        let action = delivery.payload.get("action").and_then(Value::as_str);
        if !subscribes(&config, &delivery.event, action) {
            continue;
        }
        let outcome = dispatch_to_trigger(
            db,
            session_service,
            message_service,
            GitHubTarget {
                row: &row,
                agent: &agent,
                config: &config,
            },
            host,
            delivery,
            None,
            request_id.clone(),
        )
        .await;
        if let Err(err) = &outcome {
            tracing::warn!(trigger_id = %row.id, error = %err.with_causes(), "GitHub trigger dispatch failed");
        }
        results.push(GitHubDispatch {
            trigger_id: row.id,
            outcome,
        });
    }
    Ok(results)
}

/// One GitHub trigger, with its agent and parsed configuration.
pub(super) struct GitHubTarget<'a> {
    pub row: &'a AgentTriggerRow,
    pub agent: &'a AgentRow,
    pub config: &'a GitHubTriggerConfig,
}

/// Hand one GitHub event to one trigger: repository scope, context, then the
/// shared pipeline. A manual fire (`manual`) takes the same path, so it gets
/// the same filter, message and per pull request session.
#[allow(clippy::too_many_arguments)]
pub(super) async fn dispatch_to_trigger(
    db: &Arc<StorageBackend>,
    session_service: &SessionService,
    message_service: &MessageService,
    target: GitHubTarget<'_>,
    host: events::ChannelHost<'_>,
    delivery: &GitHubDelivery,
    manual: Option<&super::manual::ManualFire>,
    request_id: Option<String>,
) -> Result<TriggerEventOutcome, CommandError> {
    let GitHubTarget { row, agent, config } = target;
    let action = delivery.payload.get("action").and_then(Value::as_str);
    let mut github = github_context(delivery);
    let subject = subject(&github);

    // Repository scope is a filter condition so a miss is recorded.
    let mut filter = config.filter.clone().unwrap_or_default();
    if !config.repositories.is_empty() {
        filter.conditions.push(TriggerFilterCondition {
            path: "github.repository_key".to_string(),
            any_of: config
                .repositories
                .iter()
                .map(|repo| Value::String(repo.clone()))
                .collect(),
        });
    }
    let filter: Option<TriggerEventFilter> =
        (!filter.conditions.is_empty() || filter.changes_only.is_some()).then_some(filter);

    github["repository_key"] = github
        .get("repository")
        .and_then(Value::as_str)
        .map(|repo| Value::String(repo.to_ascii_lowercase()))
        .unwrap_or(Value::Null);
    let source = super::manual::source_name(manual, "github");
    // A manual fire's payload is made up by whoever fired it, so it names no
    // sender; only a signed delivery does.
    let sender = match manual {
        Some(_) => None,
        None => sender(db, row.org_id, &delivery.payload).await,
    };
    let context = json!({
        "agent": { "id": agent.public_id, "name": agent.name },
        "trigger": { "id": row.id.to_string(), "type": "github" },
        "invocation": {
            "source": source,
            "triggered_at": chrono::Utc::now().to_rfc3339(),
        },
        "github": github,
        "payload": delivery.payload,
    });
    events::dispatch_trigger_event(
        db,
        session_service,
        message_service,
        TriggerEventRoute {
            trigger: row,
            agent,
            message_template: &config.message,
            // per_thread without a subject (App-level events) falls back to
            // one session per event in the pipeline.
            session_mode: config.session_mode,
            filter: filter.as_ref(),
            session_source: crate::domains::sessions::record::SessionSource::Webhook,
            script: config.script.as_ref(),
            wake_if: config.wake_if.as_ref(),
            // A trigger bound to a channel conversation speaks there: the
            // conversation's session receives the event as its next message.
            channel: host.run_in(config.target.as_ref()),
        },
        TriggerEvent {
            requested_by: manual.and_then(|f| f.requested_by),
            sender,
            source,
            event_id: super::manual::event_id(manual, Some(delivery.delivery_id.clone())),
            event_type: Some(event_key(&delivery.event, action)),
            subject,
            context,
        },
        request_id,
    )
    .await
}

/// The GitHub user who sent a signed delivery, as an end user of the org
/// (provider `github`, realm = the GitHub host, subject = their numeric id,
/// which unlike a login never changes hands), with their association to the
/// repository. `None` when the payload names no sender; a lookup failure is
/// logged and the event still runs, attributed to no one.
async fn sender(
    db: &Arc<StorageBackend>,
    org_id: i64,
    payload: &Value,
) -> Option<events::TriggerSender> {
    let id = payload.pointer("/sender/id").and_then(Value::as_i64)?;
    let login = payload
        .pointer("/sender/login")
        .and_then(Value::as_str)
        .unwrap_or("GitHub user");
    let realm = sender_realm(payload);
    let user = db
        .resolve_runtime_identity(crate::storage::runtime_identity::VerifiedRuntimeIdentity {
            org_id,
            provider: GITHUB_PROVIDER.into(),
            realm,
            subject: id.to_string(),
            name: login.into(),
            avatar_url: payload
                .pointer("/sender/avatar_url")
                .and_then(Value::as_str)
                .map(str::to_owned),
            management_user_id: None,
        })
        .await
        .inspect_err(|error| tracing::warn!(error = %error.with_causes(), "could not record the GitHub sender"))
        .ok()?;
    Some(events::TriggerSender {
        actor_id: user.id,
        association: everruns_core::triggers_github::author_association(payload),
    })
}

/// The GitHub host a sender belongs to (`github.com`, or an Enterprise
/// Server's), from their profile URL.
fn sender_realm(payload: &Value) -> String {
    payload
        .pointer("/sender/html_url")
        .and_then(Value::as_str)
        .and_then(|url| url::Url::parse(url).ok())
        .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
        .unwrap_or_else(|| "github.com".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_core::channel::SessionBinding;

    #[test]
    fn events_default_normalize_and_reject_garbage() {
        assert_eq!(normalize_events(None).unwrap(), DEFAULT_EVENTS);
        assert_eq!(
            normalize_events(Some(vec![
                " Pull_Request.Opened ".into(),
                "issue_comment".into(),
                "issue_comment".into()
            ]))
            .unwrap(),
            vec!["issue_comment", "pull_request.opened"]
        );
        for bad in [
            "pull request",
            "pull_request.",
            ".opened",
            "a.b.c",
            "pr;drop",
        ] {
            assert!(normalize_events(Some(vec![bad.into()])).is_err(), "{bad}");
        }
    }

    #[test]
    fn repositories_must_be_owner_slash_name() {
        assert_eq!(
            normalize_repositories(Some(vec!["Acme/API".into(), "acme/api".into()])).unwrap(),
            vec!["acme/api"]
        );
        for bad in ["acme", "acme/", "/api", "acme/../x", "acme/a b", "a/b/c"] {
            assert!(
                normalize_repositories(Some(vec![bad.into()])).is_err(),
                "{bad}"
            );
        }
    }

    fn delivery(event: &str, payload: Value) -> GitHubDelivery {
        GitHubDelivery {
            event: event.to_string(),
            delivery_id: "d-1".to_string(),
            payload,
        }
    }

    #[test]
    fn context_and_subject_for_pull_requests_issues_and_repo_events() {
        let pr = github_context(&delivery(
            "pull_request",
            json!({
                "action": "opened",
                "number": 12,
                "pull_request": {"number": 12, "title": "Fix", "html_url": "https://x/pull/12"},
                "repository": {"full_name": "acme/api"},
                "sender": {"login": "octo"}
            }),
        ));
        assert_eq!(pr["event_action"], "pull_request.opened");
        assert_eq!(pr["is_pull_request"], true);
        assert_eq!(subject(&pr).as_deref(), Some("acme/api#12"));

        let comment = github_context(&delivery(
            "issue_comment",
            json!({
                "action": "created",
                "issue": {"number": 7, "title": "Bug", "pull_request": {}},
                "repository": {"full_name": "acme/api"}
            }),
        ));
        assert_eq!(comment["is_pull_request"], true);
        assert_eq!(subject(&comment).as_deref(), Some("acme/api#7"));

        let push = github_context(&delivery(
            "push",
            json!({"repository": {"full_name": "acme/api"}}),
        ));
        assert_eq!(push["event_action"], "push");
        assert_eq!(subject(&push).as_deref(), Some("acme/api"));
        assert_eq!(subject(&github_context(&delivery("ping", json!({})))), None);
    }

    #[test]
    fn ci_results_carry_outcome_and_a_per_workflow_subject() {
        let run = github_context(&delivery(
            "workflow_run",
            json!({
                "action": "completed",
                "workflow_run": {
                    "name": "CI",
                    "head_branch": "main",
                    "head_sha": "abc",
                    "status": "completed",
                    "conclusion": "timed_out",
                    "html_url": "https://github.com/acme/api/actions/runs/1",
                    "run_number": 42,
                    "actor": {"login": "octo"}
                },
                "repository": {"full_name": "acme/api"}
            }),
        ));
        assert_eq!(run["event_action"], "workflow_run.completed");
        assert_eq!(run["ci"]["outcome"], "failure");
        assert_eq!(run["ci"]["conclusion"], "timed_out");
        assert_eq!(run["ci"]["actor"], "octo");
        assert_eq!(subject(&run).as_deref(), Some("acme/api@main:CI"));

        let suite = github_context(&delivery(
            "check_suite",
            json!({
                "action": "completed",
                "check_suite": {
                    "head_branch": "main",
                    "head_sha": "abc",
                    "conclusion": "cancelled",
                    "app": {"name": "Buildkite"}
                },
                "repository": {"full_name": "acme/api", "html_url": "https://github.com/acme/api"}
            }),
        ));
        assert_eq!(suite["ci"]["outcome"], Value::Null);
        assert_eq!(
            suite["ci"]["url"],
            "https://github.com/acme/api/commit/abc/checks"
        );
        assert_eq!(subject(&suite).as_deref(), Some("acme/api@main:Buildkite"));

        let pr = github_context(&delivery(
            "pull_request",
            json!({"repository": {"full_name": "acme/api"}}),
        ));
        assert_eq!(pr["ci"], Value::Null);
    }

    #[test]
    fn own_bot_events_are_dropped_except_ci_results() {
        let bot = Some("acme-agent[bot]");
        let from_bot = json!({"sender": {"login": "Acme-Agent[bot]"}});
        let from_person = json!({"sender": {"login": "octocat"}});
        assert!(sent_by_bot(bot, "issue_comment", &from_bot));
        assert!(sent_by_bot(bot, "pull_request", &from_bot));
        assert!(!sent_by_bot(bot, "issue_comment", &from_person));
        assert!(!sent_by_bot(None, "issue_comment", &from_bot));
        for ci in ["workflow_run", "check_suite", "check_run", "status"] {
            assert!(!sent_by_bot(bot, ci, &from_bot), "{ci}");
        }
    }

    #[test]
    fn subscription_matches_event_or_event_and_action() {
        let config = GitHubTriggerConfig {
            events: vec!["issue_comment".into(), "pull_request.opened".into()],
            repositories: vec![],
            session_mode: SessionBinding::Thread,
            message: "m".into(),
            filter: None,
            target: None,
            script: None,
            wake_if: None,
        };
        assert!(subscribes(&config, "pull_request", Some("opened")));
        assert!(!subscribes(&config, "pull_request", Some("closed")));
        assert!(subscribes(&config, "issue_comment", Some("edited")));
        assert!(!subscribes(&config, "push", None));
    }
}
