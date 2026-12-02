// PostgreSQL repository: advanced (filtered, cursor-paged) event listing,
// including the byte-bounded page readers use to walk a session.

use super::rows::{EventRow, ListEventsParams};
use crate::storage::repositories::Database;
use anyhow::Result;

/// Cursor predicates of `list_events_advanced` (not its `around_id` branch).
fn push_cursor_filters(qb: &mut sqlx::QueryBuilder<sqlx::Postgres>, params: &ListEventsParams) {
    // since_id resolves to a sequence subquery, scoped to this session.
    // A foreign id matches no row → `sequence > NULL` is false → empty result.
    if let Some(id) = params.since_id {
        qb.push(" AND sequence > (SELECT sequence FROM events WHERE id = ");
        qb.push_bind(id.uuid());
        qb.push(" AND session_id = ");
        qb.push_bind(params.session_id.uuid());
        qb.push(")");
    }
    if let Some(seq) = params.after_sequence {
        qb.push(" AND sequence > ");
        qb.push_bind(seq);
    }
    if let Some(seq) = params.before_sequence {
        qb.push(" AND sequence < ");
        qb.push_bind(seq);
    }
}

fn advanced_limit(params: &ListEventsParams) -> i64 {
    i64::from(params.limit.unwrap_or(1_000).clamp(1, 10_000))
}

/// Shared filter builder for `list_events_advanced` (and its `around_id` branch).
/// Pushes type/time/context/tag/tool/search predicates onto the running query.
fn push_common_filters(qb: &mut sqlx::QueryBuilder<sqlx::Postgres>, params: &ListEventsParams) {
    if !params.filter_types.is_empty() {
        qb.push(" AND event_type = ANY(");
        qb.push_bind(params.filter_types.clone());
        qb.push(")");
    }
    if !params.exclude_types.is_empty() {
        qb.push(" AND event_type <> ALL(");
        qb.push_bind(params.exclude_types.clone());
        qb.push(")");
    }
    if let Some(from) = params.from_ts {
        qb.push(" AND created_at >= ");
        qb.push_bind(from);
    }
    if let Some(to) = params.to_ts {
        qb.push(" AND created_at <= ");
        qb.push_bind(to);
    }
    if let Some(turn_id) = params.turn_id.as_deref() {
        qb.push(" AND context->>'turn_id' = ");
        qb.push_bind(turn_id.to_string());
    }
    if let Some(exec_id) = params.exec_id.as_deref() {
        qb.push(" AND context->>'exec_id' = ");
        qb.push_bind(exec_id.to_string());
    }
    if let Some(trace_id) = params.trace_id.as_deref() {
        qb.push(" AND context->>'trace_id' = ");
        qb.push_bind(trace_id.to_string());
    }
    if !params.tags.is_empty() {
        qb.push(" AND tags && ");
        qb.push_bind(params.tags.clone());
    }
    if let Some(tool_name) = params.tool_name.as_deref() {
        qb.push(" AND data->>'tool_name' = ");
        qb.push_bind(tool_name.to_string());
    }
    if let Some(q) = params.q.as_deref() {
        qb.push(" AND search_vector @@ plainto_tsquery('english', ");
        qb.push_bind(q.to_string());
        qb.push(")");
    }
}

impl Database {
    /// Advanced event listing for debugging.
    ///
    /// Supports time range, context-id filters (turn/exec/trace), tags, tool name,
    /// full-text search, around-id windowing, and direction. Builds dynamic SQL
    /// via `QueryBuilder` so filters are pushed to the database.
    ///
    /// `since_id` and `around_id` lookups are scoped to `params.session_id` so a
    /// foreign event id silently produces an empty result rather than anchoring
    /// in another session.
    ///
    /// When `order_desc` is true, rows are returned newest-first.
    pub async fn list_events_advanced(&self, params: &ListEventsParams) -> Result<Vec<EventRow>> {
        // around_id: resolve to its sequence (within this session) and return
        // [seq-window, seq+window]. Other cursors are rejected at the command
        // layer when around_id is set.
        if let Some(anchor) = params.around_id {
            const DEFAULT_WINDOW: i32 = 50;
            const MAX_WINDOW: i32 = 500;
            let window = params.window.unwrap_or(DEFAULT_WINDOW).clamp(1, MAX_WINDOW);
            let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new(
                "WITH anchor AS (SELECT sequence FROM events WHERE id = ",
            );
            qb.push_bind(anchor.uuid());
            qb.push(" AND session_id = ");
            qb.push_bind(params.session_id.uuid());
            qb.push(") SELECT id, session_id, sequence, event_type, ts, context, data, metadata, tags, created_at FROM events WHERE session_id = ");
            qb.push_bind(params.session_id.uuid());
            qb.push(" AND sequence BETWEEN (SELECT sequence FROM anchor) - ");
            qb.push_bind(window);
            qb.push(" AND (SELECT sequence FROM anchor) + ");
            qb.push_bind(window);
            push_common_filters(&mut qb, params);
            qb.push(" ORDER BY sequence ASC LIMIT ");
            qb.push_bind((window as i64) * 2 + 1);
            return Ok(qb
                .build_query_as::<EventRow>()
                .fetch_all(&self.pool)
                .await?);
        }

        let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new(
            "SELECT id, session_id, sequence, event_type, ts, context, data, metadata, tags, created_at FROM events WHERE session_id = ",
        );
        qb.push_bind(params.session_id.uuid());
        push_cursor_filters(&mut qb, params);
        push_common_filters(&mut qb, params);
        let order = if params.order_desc { "DESC" } else { "ASC" };
        qb.push(format_args!(" ORDER BY sequence {order} LIMIT "));
        qb.push_bind(advanced_limit(params));

        Ok(qb
            .build_query_as::<EventRow>()
            .fetch_all(&self.pool)
            .await?)
    }

    /// [`list_events_advanced`](Self::list_events_advanced), with the page
    /// also cut at `max_bytes` of stored event data (always at least one row),
    /// and whether more rows follow. Readers that page through a session use
    /// this: a row cap alone is no memory bound when one turn writes 300 KB
    /// rows (prod 2026-12-01, 500 rows of `llm.generation` ~ 2 GB in memory).
    ///
    /// The sizes are read first, from `pg_column_size` (the stored, possibly
    /// compressed size; it reads no payload), and only the rows that fit are
    /// fetched. `around_id` windows are bounded by their own cap and returned
    /// whole.
    pub async fn list_events_advanced_page(
        &self,
        params: &ListEventsParams,
        max_bytes: i64,
    ) -> Result<(Vec<EventRow>, bool)> {
        if params.around_id.is_some() {
            return Ok((self.list_events_advanced(params).await?, false));
        }
        #[derive(sqlx::FromRow)]
        struct SizedRow {
            #[sqlx(flatten)]
            row: EventRow,
            candidates: i64,
        }
        let order = if params.order_desc { "DESC" } else { "ASC" };
        let limit = advanced_limit(params);
        let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new(
            "WITH sized AS (SELECT sequence, pg_column_size(data)::bigint AS bytes FROM events WHERE session_id = ",
        );
        qb.push_bind(params.session_id.uuid());
        push_cursor_filters(&mut qb, params);
        push_common_filters(&mut qb, params);
        qb.push(format_args!(" ORDER BY sequence {order} LIMIT "));
        qb.push_bind(limit);
        qb.push(format_args!(
            "), kept AS (SELECT sequence, SUM(bytes) OVER (ORDER BY sequence {order} ROWS UNBOUNDED PRECEDING) - bytes AS before FROM sized) \
             SELECT id, session_id, sequence, event_type, ts, context, data, metadata, tags, created_at, \
             (SELECT COUNT(*) FROM sized) AS candidates FROM events WHERE session_id = "
        ));
        qb.push_bind(params.session_id.uuid());
        qb.push(" AND sequence IN (SELECT sequence FROM kept WHERE before < ");
        qb.push_bind(max_bytes);
        qb.push(format_args!(") ORDER BY sequence {order}"));
        let rows = qb
            .build_query_as::<SizedRow>()
            .fetch_all(&self.pool)
            .await?;
        let candidates = rows.first().map_or(0, |row| row.candidates);
        let rows: Vec<EventRow> = rows.into_iter().map(|sized| sized.row).collect();
        let more = (rows.len() as i64) < candidates || candidates == limit;
        Ok((rows, more))
    }
}
