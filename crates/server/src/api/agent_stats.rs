// GET /v1/platform/agents/{agent_id}/stats/breakdown: the agent Stats tab split
// by agent.
//
// Decision: a sibling of `/stats`, not a change to it. `/stats` stays the
// shape Harness Stats shares; this read adds who worked in the agent's runs
// (`runs`) and who started the agent's own sessions (`started_by`), each with
// daily activity. Groups add up to the whole, so a client sums them for
// Whole runs and This agent only totals. Design: knowledge/ui/agent-stats.md.
//
// Decision: a period starts at local midnight in the caller's time zone, so
// the totals and the first bar of the daily chart cover the same days.

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
};
use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use everruns_contracts::typed_id::AgentId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::agents::AppState;
use super::common::{ApiResult, ApiResultExt, ErrorResponse, ResourceStatsResponse};
use crate::auth::ResolvedOrg;
use crate::domains::common::Command;
use crate::storage::{
    AgentBreakdownDayRow, AgentBreakdownGroupRow, AgentBreakdownNameRow, AgentBreakdownScope,
};

/// Days of daily activity returned for the all-time period.
const ALL_TIME_DAILY_DAYS: i64 = 90;

pub fn routes() -> Router<AppState> {
    Router::new().route(
        "/v1/platform/agents/{agent_id}/stats/breakdown",
        get(get_agent_stats_breakdown),
    )
}

/// Query for the agent stats breakdown.
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AgentStatsBreakdownQuery {
    /// `7d`, `30d` (default) or `all`.
    #[param(example = "30d")]
    pub period: Option<String>,
    /// IANA time zone the days are cut in. Defaults to UTC.
    #[param(example = "America/Chicago")]
    pub tz: Option<String>,
}

/// A recorded service/provider source. The list is extensible across meters;
/// it is not a complete provider invoice or a token-only price breakdown.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AgentStatsCostSource {
    /// Opaque stable key for combining the same source across disjoint groups.
    #[schema(example = "[\"sandbox_time\", \"provider:daytona\"]")]
    pub key: String,
    /// Human-readable service or provider label.
    #[schema(example = "Daytona")]
    pub label: String,
    /// Reported meter kind; new kinds do not require a Stats schema change.
    #[schema(example = "sandbox_time")]
    pub kind: String,
    /// Known USD subtotal. Unknown components contribute no invented amount.
    #[schema(example = 4.50)]
    pub cost_usd: f64,
    /// Usage records with any unknown cost component or unverified runtime.
    #[schema(example = 1u64)]
    pub unpriced_records: u64,
    /// Usage records represented by this source.
    #[schema(example = 3u64)]
    pub records: u64,
    /// Pricing provenance, or mixed when the records have different bases.
    #[schema(example = "list_price")]
    pub basis: String,
}

/// One group of sessions: an agent in this agent's runs, or who started this
/// agent's sessions.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AgentStatsGroup {
    /// Stable key that `daily` rows refer to: `self`, `copies`, `direct`,
    /// `other`, or the agent's public id.
    #[schema(example = "agent_01933b5a00007000800000000000001")]
    pub key: String,
    /// `self` (this agent's first sessions of its runs), `copies` (this agent
    /// again inside its own runs), `direct` (this agent's own runs, in
    /// `started_by`), `agent` (another agent) or `other` (no agent).
    #[schema(example = "agent")]
    pub kind: String,
    /// Public id of the other agent, for kind `agent`.
    #[schema(example = "agent_01933b5a00007000800000000000001")]
    pub agent_id: Option<String>,
    /// Display name of the other agent, for kind `agent`.
    #[schema(example = "Everruns Developer")]
    pub agent_name: Option<String>,
    /// The other agent was created as part of this one (`owner_agent_id`).
    pub created_here: bool,
    /// The other agent is archived or deleted; its past work still counts.
    pub archived: bool,
    /// Priced sandbox estimates posted in the selected period, separate from model cost.
    #[schema(example = 4.50)]
    pub sandbox_cost_usd: f64,
    /// Sandbox intervals with no reliable price or runtime; the estimate is partial.
    #[schema(example = 1u64)]
    pub unpriced_sandbox_records: u64,
    /// Every cost source recorded for these sessions in the selected posting window.
    pub cost_sources: Vec<AgentStatsCostSource>,
    /// Legacy execution and model-request history. Service costs are in `cost_sources`.
    pub stats: ResourceStatsResponse,
}

/// One group's activity on one day.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AgentStatsDay {
    #[schema(example = "2026-11-29")]
    pub day: NaiveDate,
    /// The `AgentStatsGroup.key` this row belongs to.
    #[schema(example = "self")]
    pub key: String,
    /// Turns started that day.
    #[schema(example = 12u64)]
    pub executions: u64,
    /// Input, output and cache tokens used that day.
    #[schema(example = 1_204_000u64)]
    pub tokens: u64,
    /// Known recorded cost posted that day in USD, across service sources.
    #[schema(example = 0.42)]
    pub cost_usd: f64,
    /// Sessions created that day.
    #[schema(example = 2u64)]
    pub sessions: u64,
}

/// Hand-offs started inside this agent's runs, by outcome.
#[derive(Debug, Clone, Default, Serialize, ToSchema)]
pub struct AgentHandoffCounts {
    /// Finished by the agent that took the work.
    #[schema(example = 19u64)]
    pub finished: u64,
    /// Failed, cancelled or handed back.
    #[schema(example = 2u64)]
    pub not_finished: u64,
    /// Still queued, running or waiting for input.
    #[schema(example = 2u64)]
    pub open: u64,
}

/// The agent's stats split by agent.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AgentStatsBreakdown {
    /// `7d`, `30d` or `all`.
    #[schema(example = "30d")]
    pub period: String,
    /// Start of the period. `None` for all time.
    pub since: Option<DateTime<Utc>>,
    /// Time zone the days are cut in.
    #[schema(example = "America/Chicago")]
    pub time_zone: String,
    /// First day `runs_daily` and `started_by_daily` cover.
    #[schema(example = "2026-10-31")]
    pub daily_from: NaiveDate,
    /// Last day the daily series cover (today in `time_zone`).
    #[schema(example = "2026-11-29")]
    pub daily_to: NaiveDate,
    /// Every session in runs this agent started, by the agent that ran it.
    pub runs: Vec<AgentStatsGroup>,
    /// This agent's own sessions, by who started their run.
    pub started_by: Vec<AgentStatsGroup>,
    pub runs_daily: Vec<AgentStatsDay>,
    pub started_by_daily: Vec<AgentStatsDay>,
    pub handoffs: AgentHandoffCounts,
}

/// Resolved period: totals since `since` (None = all time), daily from `daily_from`.
struct Window {
    period: &'static str,
    since: Option<DateTime<Utc>>,
    daily_since: DateTime<Utc>,
    daily_from: NaiveDate,
    today: NaiveDate,
}

fn window(
    period: Option<&str>,
    tz: chrono_tz::Tz,
    now: DateTime<Utc>,
) -> Result<Window, &'static str> {
    let (period, days) = match period.unwrap_or("30d") {
        "7d" => ("7d", 7),
        "30d" => ("30d", 30),
        "all" => ("all", ALL_TIME_DAILY_DAYS),
        _ => return Err("period must be 7d, 30d or all"),
    };
    let today = now.with_timezone(&tz).date_naive();
    let daily_from = today - Duration::days(days - 1);
    let midnight = daily_from.and_hms_opt(0, 0, 0).expect("midnight exists");
    // A DST gap at midnight resolves to the earliest valid instant.
    let daily_since = tz
        .from_local_datetime(&midnight)
        .earliest()
        .map(|t| t.with_timezone(&Utc))
        .unwrap_or_else(|| now - Duration::days(days));
    Ok(Window {
        period,
        since: (period != "all").then_some(daily_since),
        daily_since,
        daily_from,
        today,
    })
}

fn group_key(kind: &str, agent: Option<Uuid>) -> (String, String) {
    match (kind, agent) {
        ("agent", Some(id)) => (AgentId::from_uuid(id).to_string(), "agent".into()),
        ("agent", None) => ("other".into(), "other".into()),
        (kind, _) => (kind.to_string(), kind.to_string()),
    }
}

fn groups(
    rows: Vec<AgentBreakdownGroupRow>,
    names: &HashMap<Uuid, AgentBreakdownNameRow>,
    owner: Uuid,
) -> Vec<AgentStatsGroup> {
    rows.into_iter()
        .map(|row| {
            let (key, kind) = group_key(&row.grp_kind, row.grp_agent);
            let name = row.grp_agent.and_then(|id| names.get(&id));
            AgentStatsGroup {
                key,
                kind,
                agent_id: row.grp_agent.map(|id| AgentId::from_uuid(id).to_string()),
                agent_name: name.map(|n| n.name.clone()),
                created_here: name.is_some_and(|n| n.owner_agent_id == Some(owner)),
                archived: name.is_some_and(|n| n.archived),
                sandbox_cost_usd: row.sandbox_cost_usd,
                unpriced_sandbox_records: row.unpriced_sandbox_records.max(0) as u64,
                cost_sources: row
                    .cost_sources
                    .into_iter()
                    .map(|source| AgentStatsCostSource {
                        key: source.key,
                        label: source.label,
                        kind: source.kind,
                        cost_usd: source.cost_usd,
                        unpriced_records: source.unpriced_records.max(0) as u64,
                        records: source.records.max(0) as u64,
                        basis: source.basis,
                    })
                    .collect(),
                stats: row.stats.into(),
            }
        })
        .collect()
}

fn days(rows: Vec<AgentBreakdownDayRow>) -> Vec<AgentStatsDay> {
    rows.into_iter()
        .map(|row| AgentStatsDay {
            key: group_key(&row.grp_kind, row.grp_agent).0,
            day: row.day,
            executions: row.executions.max(0) as u64,
            tokens: row.tokens.max(0) as u64,
            cost_usd: row.cost_usd.max(0.0),
            sessions: row.sessions.max(0) as u64,
        })
        .collect()
}

/// GET /v1/platform/agents/{agent_id}/stats/breakdown - Agent stats split by agent
#[utoipa::path(
    get,
    path = "/v1/platform/agents/{agent_id}/stats/breakdown",
    params(
        ("agent_id" = String, Path, description = "Agent ID (prefixed) or name"),
        AgentStatsBreakdownQuery,
    ),
    responses(
        (status = 200, description = "Agent stats split by agent", body = AgentStatsBreakdown),
        (status = 400, description = "Unknown period or time zone", body = ErrorResponse),
        (status = 404, description = "Agent not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "agents"
)]
pub async fn get_agent_stats_breakdown(
    org: ResolvedOrg,
    State(state): State<AppState>,
    Path(agent_id_or_name): Path<String>,
    Query(query): Query<AgentStatsBreakdownQuery>,
) -> ApiResult<AgentStatsBreakdown> {
    let bad_request =
        |message: &str| ErrorResponse::new(message).into_response(StatusCode::BAD_REQUEST);
    let tz: chrono_tz::Tz = match query.tz.as_deref() {
        None | Some("") => chrono_tz::UTC,
        Some(name) => name
            .parse()
            .map_err(|_| bad_request("tz must be an IANA time zone name"))?,
    };
    let window = window(query.period.as_deref(), tz, Utc::now()).map_err(bad_request)?;

    // GetAgent authorizes the caller and resolves an id or a name.
    let agent = crate::domains::agents::GetAgent {
        id: agent_id_or_name,
    }
    .run(&state.ctx(&org))
    .await?;
    let agent_id = AgentId::from_uuid(agent.internal_id);
    let db = &state.db;
    let tz_name = tz.name();

    let (runs, started_by, runs_daily, started_by_daily, handoffs) = tokio::try_join!(
        db.agent_breakdown_groups(
            org.org_id,
            agent_id,
            AgentBreakdownScope::Runs,
            window.since
        ),
        db.agent_breakdown_groups(
            org.org_id,
            agent_id,
            AgentBreakdownScope::StartedBy,
            window.since
        ),
        db.agent_breakdown_daily(
            org.org_id,
            agent_id,
            AgentBreakdownScope::Runs,
            window.daily_since,
            tz_name
        ),
        db.agent_breakdown_daily(
            org.org_id,
            agent_id,
            AgentBreakdownScope::StartedBy,
            window.daily_since,
            tz_name
        ),
        db.agent_breakdown_handoffs(org.org_id, agent_id, window.since),
    )
    .log_internal_error_json("get agent stats breakdown")?;

    let ids: Vec<Uuid> = runs
        .iter()
        .chain(started_by.iter())
        .filter_map(|row| row.grp_agent)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let names: HashMap<Uuid, AgentBreakdownNameRow> = db
        .agent_breakdown_names(org.org_id, &ids)
        .await
        .log_internal_error_json("get agent stats breakdown names")?
        .into_iter()
        .map(|row| (row.id, row))
        .collect();

    Ok(Json(AgentStatsBreakdown {
        period: window.period.to_string(),
        since: window.since,
        time_zone: tz_name.to_string(),
        daily_from: window.daily_from,
        daily_to: window.today,
        runs: groups(runs, &names, agent.internal_id),
        started_by: groups(started_by, &names, agent.internal_id),
        runs_daily: days(runs_daily),
        started_by_daily: days(started_by_daily),
        handoffs: AgentHandoffCounts {
            finished: handoffs.finished.max(0) as u64,
            not_finished: handoffs.not_finished.max(0) as u64,
            open: handoffs.open.max(0) as u64,
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn thirty_days_start_at_local_midnight() {
        let tz: chrono_tz::Tz = "America/Chicago".parse().unwrap();
        // 23:00 UTC on Nov 29 is 17:00 Nov 29 in Chicago.
        let w = window(Some("30d"), tz, at("2026-11-29T23:00:00Z")).unwrap();
        assert_eq!(w.today, NaiveDate::from_ymd_opt(2026, 11, 29).unwrap());
        assert_eq!(w.daily_from, NaiveDate::from_ymd_opt(2026, 10, 31).unwrap());
        // Oct 31 is still daylight time (UTC-5).
        assert_eq!(w.since, Some(at("2026-10-31T05:00:00Z")));
    }

    #[test]
    fn all_time_has_no_since_but_still_draws_days() {
        let w = window(Some("all"), chrono_tz::UTC, at("2026-11-29T12:00:00Z")).unwrap();
        assert_eq!(w.since, None);
        assert_eq!(w.daily_from, NaiveDate::from_ymd_opt(2026, 9, 1).unwrap());
    }

    #[test]
    fn unknown_period_is_refused() {
        assert!(window(Some("1y"), chrono_tz::UTC, Utc::now()).is_err());
    }

    #[test]
    fn group_keys() {
        let id = Uuid::now_v7();
        assert_eq!(group_key("self", None).0, "self");
        assert_eq!(group_key("copies", None).1, "copies");
        assert_eq!(group_key("agent", None), ("other".into(), "other".into()));
        let (key, kind) = group_key("agent", Some(id));
        assert_eq!(key, AgentId::from_uuid(id).to_string());
        assert_eq!(kind, "agent");
    }
}
