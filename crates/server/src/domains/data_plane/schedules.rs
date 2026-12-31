//! Session schedules on data plane v2: the session's shard is its only
//! schedule store.
//!
//! Decisions (2026-12-09):
//! - A v2 session's schedules live on its shard, where the agent's
//!   `schedule_*` tools and the console's list read them. A session moved
//!   from v1 kept its schedules in the control plane's table, where the
//!   control plane went on firing them while neither the agent nor the
//!   console could see them (prod: an agent's `list_schedules` returned
//!   nothing for its daily briefing). The sweep here adopts each such
//!   schedule into the shard under the same id, with its times, runs and
//!   budget, then marks the control plane's row deleted
//!   (`stop_reason = moved_to_data_plane`); records are never purged.
//! - Adoption takes the row from the control plane's scheduler first
//!   (`claimed_by = ADOPTION`), so the two never fire the same occurrence,
//!   and skips a row due within a minute, which the scheduler fires as
//!   before. The scheduler never takes a row the adoption holds, however
//!   old the claim: when the shard's answer to the create is lost (a
//!   timeout, a 5xx, an unreadable body) the shard may hold the schedule
//!   already, so the claim stays and the next sweep sends the create again
//!   (same id, idempotent) until the shard confirms, past the row's due time
//!   too (the shard fires an overdue schedule once). A first attempt hands
//!   the row back only when the shard certainly has nothing (it answered
//!   4xx, or the request never reached it). A retry hands it back only on a
//!   4xx answer: the shard looked and has no such schedule. That a retry
//!   could not connect says nothing about the attempt before it.
//! - A v2 session bound to a Slack conversation: only the control plane
//!   holds the conversation, so its shard is told
//!   (`Op::ChannelDelivery`) before any schedule moves in, and its fires
//!   come back on the feed (`Record::ScheduleFire`). They are kept in
//!   `dp_schedule_fires` and sent through the channel host by the session
//!   scheduler, which owns the channels, as the control plane's own fires
//!   are (`channels::slack::session_schedules`). A shard that admitted them
//!   ran turns nobody posted.
//! - The console's changes to a v2 session's schedule (pause, resume, new
//!   limits, delete, run now) are shard commands (`change`), the same ones
//!   the agent's tools make there.

use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::session_commands;
use everruns_contracts::typed_id::{ScheduleId, SessionId};
use everruns_core::session_schedule::SessionSchedule;
use serde_json::{Value, json};

use super::{ControlPlane, for_org, org_public};
use crate::domains::session_schedules::SessionScheduleService;

/// The control plane's scheduler id while the sweep adopts a row.
pub const ADOPTION: &str = crate::storage::SESSION_SCHEDULE_ADOPTION_CLAIM;

/// Why an adopted row stopped on the control plane.
pub const MOVED: &str = "moved_to_data_plane";

/// Rows per kind per sweep.
const SWEEP_BATCH: i64 = 50;

/// Send `op` (a shard platform op, `{"op": ...}`) to `session`'s schedules
/// on its data plane; the shard's answer.
pub async fn change(
    cp: &ControlPlane,
    org_id: i64,
    session: SessionId,
    op: Value,
) -> anyhow::Result<Value> {
    for_org(cp, org_id)
        .await?
        .session_command(
            &org_public(org_id),
            session,
            &session_commands::SCHEDULE_CHANGE,
            &json!({ "action": op }),
        )
        .await
}

/// Whether a shard's refusal says the schedule is not there.
pub fn not_found(error: &anyhow::Error) -> bool {
    format!("{error:#}").contains("schedule not found")
}

/// One pass: tell shards about their Slack sessions, then adopt the control
/// plane's schedules of v2 sessions. Returns (sessions told, schedules
/// adopted).
pub async fn sweep(cp: &ControlPlane) -> anyhow::Result<(usize, usize)> {
    let told = tell_channel_sessions(cp).await?;
    let adopted = adopt(cp).await?;
    Ok((told, adopted))
}

/// v2 sessions bound to a Slack conversation whose shard was not told yet.
async fn tell_channel_sessions(cp: &ControlPlane) -> anyhow::Result<usize> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT DISTINCT d.session_id, d.org_id
           FROM channel_bindings b
           JOIN sessions s ON s.id = b.session_id AND s.deleted_at IS NULL
           JOIN dp_session_summaries d
             ON d.session_id = 'session_' || replace(b.session_id::text, '-', '')
          WHERE (b.binding_key LIKE 'slack:user:%' OR b.binding_key LIKE 'slack:channel:%')
            AND NOT EXISTS (SELECT 1 FROM dp_channel_delivery c WHERE c.session_id = d.session_id)
          LIMIT $1",
    )
    .bind(SWEEP_BATCH)
    .fetch_all(cp.db.pool())
    .await?;
    let mut told = 0;
    for (session_id, org_id) in rows {
        let Ok(session) = session_id.parse::<SessionId>() else {
            continue;
        };
        match change(
            cp,
            org_id,
            session,
            json!({"op": "channel_delivery", "on": true}),
        )
        .await
        {
            Ok(_) => {
                sqlx::query(
                    "INSERT INTO dp_channel_delivery (session_id, org_id) VALUES ($1, $2)
                     ON CONFLICT (session_id) DO NOTHING",
                )
                .bind(&session_id)
                .bind(org_id)
                .execute(cp.db.pool())
                .await?;
                told += 1;
            }
            Err(error) => tracing::warn!(
                org_id,
                %session,
                error = %error.with_causes(),
                "the data plane was not told the session posts to Slack"
            ),
        }
    }
    Ok(told)
}

/// Adopt the control plane's live schedules of v2 sessions into their
/// shards. A Slack session's schedules wait until its shard was told.
async fn adopt(cp: &ControlPlane) -> anyhow::Result<usize> {
    let rows: Vec<(uuid::Uuid, i64, uuid::Uuid, bool)> = sqlx::query_as(
        "SELECT s.id, s.org_id, s.session_id, s.claimed_by IS NOT DISTINCT FROM $3
           FROM session_schedules s
           JOIN dp_session_summaries d
             ON d.session_id = 'session_' || replace(s.session_id::text, '-', '')
          WHERE s.deleted_at IS NULL
            AND (s.next_trigger_at IS NULL OR s.next_trigger_at > NOW() + INTERVAL '1 minute'
                 OR s.claimed_by = $3)
            AND (s.claimed_by IS NULL OR s.claimed_at IS NULL
                 OR s.claimed_at < NOW() - ($2 * INTERVAL '1 second')
                 OR s.claimed_by = $3)
            AND (NOT EXISTS (
                     SELECT 1 FROM channel_bindings b
                      WHERE b.session_id = s.session_id
                        AND (b.binding_key LIKE 'slack:user:%' OR b.binding_key LIKE 'slack:channel:%'))
                 OR EXISTS (SELECT 1 FROM dp_channel_delivery c WHERE c.session_id = d.session_id))
          ORDER BY s.created_at
          LIMIT $1",
    )
    .bind(SWEEP_BATCH)
    .bind(crate::storage::SESSION_SCHEDULE_CLAIM_LEASE_SECONDS)
    .bind(ADOPTION)
    .fetch_all(cp.db.pool())
    .await?;
    let service = SessionScheduleService::new(cp.db.clone());
    let mut adopted = 0;
    for (id, org_id, session, retry) in rows {
        let schedule_id = ScheduleId::from_uuid(id);
        let session = SessionId::from_uuid(session);
        if !claim(cp, id).await? {
            continue;
        }
        let schedule = service
            .list(org_id, session)
            .await?
            .into_iter()
            .find(|s| s.id == schedule_id && s.deleted_at.is_none());
        let Some(schedule) = schedule else {
            release(cp, id).await?;
            continue;
        };
        match change(cp, org_id, session, create_op(&schedule)).await {
            Ok(_) => {
                sqlx::query(
                    "UPDATE session_schedules
                        SET deleted_at = NOW(), enabled = false, next_trigger_at = NULL,
                            stop_reason = $2, claimed_by = NULL, claimed_at = NULL,
                            updated_at = NOW()
                      WHERE id = $1 AND deleted_at IS NULL",
                )
                .bind(id)
                .bind(MOVED)
                .execute(cp.db.pool())
                .await?;
                adopted += 1;
                tracing::info!(org_id, %session, %schedule_id, "schedule moved to the session's data plane");
            }
            Err(error) if hand_back(&error, retry) => {
                release(cp, id).await?;
                tracing::warn!(
                    org_id,
                    %session,
                    %schedule_id,
                    error = %error.with_causes(),
                    "schedule not moved to the session's data plane; the control plane keeps firing it"
                );
            }
            Err(error) => {
                tracing::warn!(
                    org_id,
                    %session,
                    %schedule_id,
                    error = %error.with_causes(),
                    "the data plane's answer to a schedule move was lost; held until the next sweep asks again"
                );
            }
        }
    }
    Ok(adopted)
}

/// How a failed shard command ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Failed {
    /// The data plane answered 4xx: it looked and changed nothing.
    Refused,
    /// The request was not admitted: no connection, no data plane for the
    /// org, or the gateway turned it away before the shard saw it (408 or
    /// 429 Busy). It says nothing about an earlier attempt.
    NotSent,
    /// A timeout, a 5xx or an unreadable answer: the shard may have made
    /// the change.
    Unknown,
}

fn failed(error: &anyhow::Error) -> Failed {
    use reqwest::StatusCode;
    match error.downcast_ref::<reqwest::Error>() {
        Some(e)
            if matches!(
                e.status(),
                Some(StatusCode::TOO_MANY_REQUESTS | StatusCode::REQUEST_TIMEOUT)
            ) =>
        {
            Failed::NotSent
        }
        Some(e) if e.status().is_some_and(|s| s.is_client_error()) => Failed::Refused,
        Some(e) if e.is_connect() => Failed::NotSent,
        Some(_) => Failed::Unknown,
        // The link's own report of a 404 answer.
        None if format!("{error:#}").contains("the data plane answered HTTP") => Failed::Refused,
        None => Failed::NotSent,
    }
}

/// Whether a failed adoption hands the row back to the control plane's
/// scheduler. `retry`: an earlier attempt may have reached the shard.
fn hand_back(error: &anyhow::Error, retry: bool) -> bool {
    decide(failed(error), retry)
}

fn decide(failed: Failed, retry: bool) -> bool {
    match failed {
        Failed::Refused => true,
        Failed::NotSent => !retry,
        Failed::Unknown => false,
    }
}

/// The shard op that adopts `schedule` as it is (id, times, runs, budget).
pub fn create_op(schedule: &SessionSchedule) -> Value {
    json!({ "op": "create_schedule", "schedule": schedule })
}

/// Take row `id` from the control plane's scheduler for the adoption.
async fn claim(cp: &ControlPlane, id: uuid::Uuid) -> anyhow::Result<bool> {
    let claimed = sqlx::query(
        "UPDATE session_schedules SET claimed_by = $2, claimed_at = NOW()
          WHERE id = $1 AND deleted_at IS NULL
            AND (claimed_by IS NULL OR claimed_at IS NULL
                 OR claimed_at < NOW() - ($3 * INTERVAL '1 second')
                 OR claimed_by = $2)",
    )
    .bind(id)
    .bind(ADOPTION)
    .bind(crate::storage::SESSION_SCHEDULE_CLAIM_LEASE_SECONDS)
    .execute(cp.db.pool())
    .await?;
    Ok(claimed.rows_affected() == 1)
}

async fn release(cp: &ControlPlane, id: uuid::Uuid) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE session_schedules SET claimed_by = NULL, claimed_at = NULL
          WHERE id = $1 AND claimed_by = $2",
    )
    .bind(id)
    .bind(ADOPTION)
    .execute(cp.db.pool())
    .await?;
    Ok(())
}

/// A fire a shard sent back for its Slack session ([`Record::ScheduleFire`]),
/// kept until the session scheduler sends it. Once per message id.
///
/// [`Record::ScheduleFire`]: everruns_contracts::dataplane::Record::ScheduleFire
pub async fn record_fire(
    cp: &ControlPlane,
    org_id: i64,
    session_id: &str,
    schedule_id: &str,
    message_id: &str,
    text: &str,
    metadata: &Value,
) -> anyhow::Result<()> {
    crate::storage::transaction::scope(
        &cp.db,
        async {
            // THREAT[TM-TENANT]: only a session of the org the record names.
            if super::session_records::owned(cp, org_id, session_id)
                .await?
                .is_none()
            {
                return Ok(());
            }
            sqlx::query(
                "INSERT INTO dp_schedule_fires (message_id, org_id, session_id, schedule_id, text, metadata)
                 VALUES ($1, $2, $3, $4, $5, $6)
                 ON CONFLICT (message_id) DO NOTHING",
            )
            .bind(message_id)
            .bind(org_id)
            .bind(session_id)
            .bind(schedule_id)
            .bind(text)
            .bind(metadata)
            .execute(cp.db.database().tx_pool())
            .await?;
            Ok(())
        },
        |error| error,
    )
    .await
}

/// A fire waiting to be sent.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct PendingFire {
    pub message_id: String,
    pub org_id: i64,
    pub session_id: String,
    pub schedule_id: String,
    pub text: String,
    pub metadata: Value,
    pub attempts: i32,
}

/// Claim up to `limit` unsent fires (a lease, like the scheduler's).
pub async fn claim_fires(cp: &ControlPlane, limit: i64) -> anyhow::Result<Vec<PendingFire>> {
    Ok(sqlx::query_as(
        "WITH due AS (
             SELECT message_id FROM dp_schedule_fires
              WHERE sent_at IS NULL
                AND (claimed_at IS NULL OR claimed_at < NOW() - INTERVAL '2 minutes')
              ORDER BY created_at
              LIMIT $1
              FOR UPDATE SKIP LOCKED
         )
         UPDATE dp_schedule_fires f
            SET claimed_at = NOW(), attempts = f.attempts + 1
           FROM due
          WHERE f.message_id = due.message_id
         RETURNING f.message_id, f.org_id, f.session_id, f.schedule_id, f.text, f.metadata,
                   f.attempts",
    )
    .bind(limit)
    .fetch_all(cp.db.pool())
    .await?)
}

/// `message_id` was sent `via` (`channel`, `session` or `failed`).
pub async fn fire_sent(cp: &ControlPlane, message_id: &str, via: &str) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE dp_schedule_fires SET sent_at = NOW(), sent_via = $2 WHERE message_id = $1",
    )
    .bind(message_id)
    .bind(via)
    .execute(cp.db.database().tx_pool())
    .await?;
    Ok(())
}

/// The control plane's live schedules of a v2 session the sweep has not
/// adopted yet, for reads in the meantime.
pub async fn not_yet_adopted(
    cp: &ControlPlane,
    org_id: i64,
    session: SessionId,
) -> anyhow::Result<Vec<SessionSchedule>> {
    Ok(SessionScheduleService::new(cp.db.clone())
        .list(org_id, session)
        .await?
        .into_iter()
        .filter(|s| s.deleted_at.is_none())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Once an attempt may have reached the shard, only the shard's own
    /// "no" hands the row back: a retry that could not connect proves
    /// nothing about the attempt before it.
    #[test]
    fn a_retry_hands_the_row_back_only_on_the_shards_refusal() {
        assert!(decide(Failed::Refused, false));
        assert!(decide(Failed::NotSent, false));
        assert!(!decide(Failed::Unknown, false));
        assert!(decide(Failed::Refused, true));
        assert!(
            !decide(Failed::NotSent, true),
            "first attempt may have committed"
        );
        assert!(!decide(Failed::Unknown, true));
        let no_plane = anyhow::anyhow!("org 2 has no data plane");
        assert_eq!(failed(&no_plane), Failed::NotSent);
        let answered =
            anyhow::anyhow!("the data plane answered HTTP 404 Not Found: session not found");
        assert_eq!(failed(&answered), Failed::Refused);
    }

    #[test]
    fn an_adopted_schedule_keeps_its_id_and_times() {
        let session = SessionId::new();
        let mut schedule = schedule(session);
        schedule.trigger_count = 7;
        let op = create_op(&schedule);
        assert_eq!(op["op"], "create_schedule");
        assert_eq!(op["schedule"]["id"], json!(schedule.id));
        assert_eq!(op["schedule"]["trigger_count"], 7);
        assert_eq!(
            op["schedule"]["next_trigger_at"],
            json!(schedule.next_trigger_at)
        );
    }

    #[test]
    fn a_missing_schedule_reads_as_not_found() {
        assert!(not_found(&anyhow::anyhow!(
            "data plane refused: schedule not found"
        )));
        assert!(!not_found(&anyhow::anyhow!("connection refused")));
    }

    pub(super) fn schedule(session: SessionId) -> SessionSchedule {
        let now = chrono::Utc::now();
        serde_json::from_value(json!({
            "id": ScheduleId::new(),
            "session_id": session,
            "owner_principal_id": everruns_contracts::typed_id::PrincipalId::from_seed(1),
            "description": "brief the family",
            "schedule_type": "recurring",
            "cron_expression": "0 7 * * *",
            "timezone": "America/Chicago",
            "enabled": true,
            "next_trigger_at": now + chrono::Duration::hours(3),
            "trigger_count": 0,
            "created_at": now,
            "updated_at": now,
        }))
        .expect("a schedule")
    }
}
