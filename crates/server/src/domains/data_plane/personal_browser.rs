//! A person's own browser: the queue between an agent's `personal_browser`
//! calls and the machine where the person runs `everruns browser`
//! (design: `knowledge/integrations/personal-browser.md`).
//!
//! Decisions:
//! - The machine asks for work over plain HTTPS, holding each request open for
//!   a while. Nothing listens on the person's computer, it works behind any
//!   router or proxy, and any API replica can serve either side: the queue is
//!   in the database, and [`WAKE`] only saves the wait within one process.
//! - One person has one browser: a new connection takes over, and the old one
//!   is told so instead of silently taking turns.
//! - THREAT[TM-AGENT-044]: a call reaches only the browser of the person the
//!   turn is recorded for, and only while they are alone with the agent. The
//!   other side names its connection, and that has to be the same person's.
//! - Payloads (typed text, screenshots) are cleared as soon as a call ends;
//!   the row stays, as a record that it happened.

use super::calls::Answer;
use super::personal;
use crate::domains::common::{CommandError, Ctx};
use crate::storage::StorageBackend;
use everruns_capabilities::capabilities::personal_browser::PersonalBrowserCall;
use everruns_contracts::runtime::network_access::{NetworkAccessList, merge_network_access};
use everruns_contracts::runtime::personal_browser::{BrowserAnswer, BrowserWork};
use everruns_contracts::typed_id::{ActorId, SessionId};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::Instant;
use uuid::Uuid;

/// How long a call waits for the person's machine. An action can wait 30 s
/// itself and load a page for 30 more.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(75);
/// How long a request for work is held open.
const POLL: Duration = Duration::from_secs(20);
/// A browser that asked for work this recently is connected. An action keeps
/// the machine from asking for up to [`CALL_TIMEOUT`].
const ONLINE_SECONDS: f64 = 90.0;
/// Between looks at the database, for work another replica queued.
const LOOK_EVERY: Duration = Duration::from_millis(700);
/// Longest machine name kept.
const MAX_NAME: usize = 80;

static WAKE: Notify = Notify::const_new();

const NOT_CONNECTED: &str = "The person's browser is not connected. Ask them to run `everruns browser` on their computer and leave it running, then try again.";

/// What a request for work gets.
#[derive(Debug)]
pub enum Next {
    Work(Box<BrowserWork>),
    /// Nothing for now: ask again.
    Idle,
    /// This connection was closed or replaced by a newer one.
    Closed,
}

/// Connect a browser for `person`, closing the one they had.
pub async fn connect(
    db: &StorageBackend,
    org_id: i64,
    person: ActorId,
    name: &str,
) -> anyhow::Result<Uuid> {
    let id = Uuid::now_v7();
    let name: String = name.trim().chars().take(MAX_NAME).collect();
    let mut tx = db.database().tx_pool().begin().await?;
    sqlx::query(
        "UPDATE personal_browsers SET closed_at = now()
          WHERE org_id = $1 AND actor_id = $2 AND closed_at IS NULL",
    )
    .bind(org_id)
    .bind(person)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO personal_browsers (id, org_id, actor_id, name) VALUES ($1, $2, $3, $4)",
    )
    .bind(id)
    .bind(org_id)
    .bind(person)
    .bind(name)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    WAKE.notify_waiters();
    Ok(id)
}

/// Close `browser`; calls waiting on it fail at once.
pub async fn disconnect(
    db: &StorageBackend,
    org_id: i64,
    person: ActorId,
    browser: Uuid,
) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE personal_browsers SET closed_at = now()
          WHERE id = $1 AND org_id = $2 AND actor_id = $3 AND closed_at IS NULL",
    )
    .bind(browser)
    .bind(org_id)
    .bind(person)
    .execute(db.database().tx_pool())
    .await?;
    WAKE.notify_waiters();
    Ok(())
}

/// The next action for `browser`, waiting up to [`POLL`] for one.
pub async fn next(
    db: &StorageBackend,
    org_id: i64,
    person: ActorId,
    browser: Uuid,
) -> anyhow::Result<Next> {
    next_within(db, org_id, person, browser, POLL).await
}

pub(super) async fn next_within(
    db: &StorageBackend,
    org_id: i64,
    person: ActorId,
    browser: Uuid,
    wait: Duration,
) -> anyhow::Result<Next> {
    let deadline = Instant::now() + wait;
    loop {
        // Listening starts before the look, so a call queued in between wakes it.
        let mut woken = std::pin::pin!(WAKE.notified());
        woken.as_mut().enable();
        let open = sqlx::query(
            "UPDATE personal_browsers SET last_seen_at = now()
              WHERE id = $1 AND org_id = $2 AND actor_id = $3 AND closed_at IS NULL",
        )
        .bind(browser)
        .bind(org_id)
        .bind(person)
        .execute(db.database().tx_pool())
        .await?;
        if open.rows_affected() == 0 {
            return Ok(Next::Closed);
        }
        // An action nobody waits for any more (its replica went away) must not
        // run when the machine wakes up an hour later.
        let taken: Option<(Uuid, Value)> = sqlx::query_as(
            "UPDATE personal_browser_calls SET status = 'taken', taken_at = now()
              WHERE id = (SELECT id FROM personal_browser_calls
                           WHERE browser_id = $1 AND status = 'queued'
                             AND created_at > now() - make_interval(secs => $2)
                           ORDER BY created_at LIMIT 1 FOR UPDATE SKIP LOCKED)
              RETURNING id, request",
        )
        .bind(browser)
        .bind(CALL_TIMEOUT.as_secs_f64())
        .fetch_optional(db.database().tx_pool())
        .await?;
        if let Some((call_id, mut request)) = taken {
            request["call_id"] = json!(call_id);
            return Ok(Next::Work(Box::new(serde_json::from_value(request)?)));
        }
        if Instant::now() >= deadline {
            return Ok(Next::Idle);
        }
        let _ = tokio::time::timeout_at(deadline.min(Instant::now() + LOOK_EVERY), woken).await;
    }
}

/// Take the machine's answer to `call`; `false` when nobody waits for it.
pub async fn finish(
    db: &StorageBackend,
    org_id: i64,
    person: ActorId,
    browser: Uuid,
    call: Uuid,
    answer: &BrowserAnswer,
) -> anyhow::Result<bool> {
    let saved = sqlx::query(
        "UPDATE personal_browser_calls c SET status = 'answered', answer = $5, request = NULL
           FROM personal_browsers b
          WHERE c.id = $1 AND c.browser_id = $2 AND c.status = 'taken'
            AND b.id = c.browser_id AND b.org_id = $3 AND b.actor_id = $4",
    )
    .bind(call)
    .bind(browser)
    .bind(org_id)
    .bind(person)
    .bind(serde_json::to_value(answer)?)
    .execute(db.database().tx_pool())
    .await?;
    WAKE.notify_waiters();
    Ok(saved.rows_affected() == 1)
}

/// Queue `work` for the person's browser and wait for its answer.
pub(super) async fn run(
    db: &StorageBackend,
    org_id: i64,
    person: ActorId,
    session: SessionId,
    request: Value,
    wait: Duration,
) -> anyhow::Result<Result<BrowserAnswer, &'static str>> {
    let browser: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM personal_browsers
          WHERE org_id = $1 AND actor_id = $2 AND closed_at IS NULL
            AND last_seen_at > now() - make_interval(secs => $3)
          ORDER BY connected_at DESC LIMIT 1",
    )
    .bind(org_id)
    .bind(person)
    .bind(ONLINE_SECONDS)
    .fetch_optional(db.database().tx_pool())
    .await?;
    let Some(browser) = browser else {
        return Ok(Err(NOT_CONNECTED));
    };
    let call = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO personal_browser_calls (id, browser_id, session_id, request)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(call)
    .bind(browser)
    .bind(session)
    .bind(request)
    .execute(db.database().tx_pool())
    .await?;
    WAKE.notify_waiters();

    let deadline = Instant::now() + wait;
    loop {
        let mut woken = std::pin::pin!(WAKE.notified());
        woken.as_mut().enable();
        let row: (Option<Value>, bool) = sqlx::query_as(
            "SELECT CASE WHEN c.status = 'answered' THEN c.answer END, b.closed_at IS NOT NULL
               FROM personal_browser_calls c JOIN personal_browsers b ON b.id = c.browser_id
              WHERE c.id = $1",
        )
        .bind(call)
        .fetch_one(db.database().tx_pool())
        .await?;
        let outcome = match row {
            (Some(answer), _) => Some(Ok(serde_json::from_value(answer)?)),
            (None, true) => Some(Err(NOT_CONNECTED)),
            _ if Instant::now() >= deadline => Some(Err(
                "The person's browser did not answer in time. The action may still have run: look at the page before you repeat it.",
            )),
            _ => None,
        };
        if let Some(outcome) = outcome {
            let status = if outcome.is_ok() { "done" } else { "expired" };
            sqlx::query(
                "UPDATE personal_browser_calls
                    SET status = $2, request = NULL, answer = NULL, finished_at = now()
                  WHERE id = $1",
            )
            .bind(call)
            .bind(status)
            .execute(db.database().tx_pool())
            .await?;
            return Ok(outcome);
        }
        let _ = tokio::time::timeout_at(deadline.min(Instant::now() + LOOK_EVERY), woken).await;
    }
}

/// Answer one `personal_browser` call.
pub async fn answer(ctx: &Ctx, params: &Value) -> anyhow::Result<Answer> {
    Ok(match perform(ctx, params, CALL_TIMEOUT).await {
        Ok(answer) => Answer::Value(serde_json::to_value(answer)?),
        Err(error) => {
            let error = crate::worker_link::grpc::command_error_to_proto(error);
            Answer::Error {
                kind: error.kind,
                message: error.message,
            }
        }
    })
}

pub(super) async fn perform(
    ctx: &Ctx,
    params: &Value,
    wait: Duration,
) -> Result<BrowserAnswer, CommandError> {
    let (db, org) = (&ctx.db, ctx.org_id());
    let session = params["session_id"]
        .as_str()
        .and_then(|id| SessionId::parse(id).ok())
        .ok_or_else(|| CommandError::bad_request("Invalid session_id"))?;
    let call: PersonalBrowserCall = serde_json::from_value(params["call"].clone())
        .map_err(|_| CommandError::bad_request("Invalid browser call"))?;
    let session = db
        .get_session(org, session)
        .await?
        .ok_or_else(|| CommandError::not_found("Session"))?;
    let message = params["input_message_id"]
        .as_str()
        .and_then(super::calls::input_message)
        .map(|id| id.uuid());
    let person = personal::alone_with(db, org, session.id, message)
        .await?
        .map_err(CommandError::forbidden)?;
    let agent = match session.agent_id {
        Some(agent) => db.get_agent(org, agent).await?,
        None => None,
    };
    // The lists the owner put on the agent and the session count in the
    // person's browser too: both have to allow an address.
    let list = |value: Option<&Value>| {
        value
            .map(|value| serde_json::from_value::<NetworkAccessList>(value.clone()))
            .transpose()
            .map_err(|e| CommandError::from(anyhow::Error::from(e)))
    };
    let network_access = merge_network_access(
        list(agent.as_ref().and_then(|a| a.network_access.as_ref()))?.as_ref(),
        list(session.network_access.as_ref())?.as_ref(),
    );
    let request = json!({
        "session_id": session.id,
        "agent": agent.map(|a| a.display_name.unwrap_or(a.name)).unwrap_or_default(),
        "arguments": call.arguments,
        "config": call.config,
        "network_access": network_access,
    });
    run(db, org, person, session.id, request, wait)
        .await?
        .map_err(CommandError::bad_request)
}
