//! What a piece of code costs the database, for tests that hold it to a
//! budget.
//!
//! Decision (2026-12-16): a periodic loop (the agent publish sweep, Dreaming,
//! runtime refresh) pays its database cost on every pass, for every org,
//! forever. A pass that changed nothing must read and write almost nothing.
//! Prod found two loops that broke this only after release (RDS egress
//! 0.14 -> 2.4 MB/s, 2026-12-13), and each fix needed another release to
//! verify. [`measure`] records every statement a future runs, from sqlx's own
//! `sqlx::query` events, so a test states the budget of a no-op pass and a
//! regression fails in CI instead.
//!
//! The recorder is the thread's default subscriber while the future runs, so
//! measure on the test's own task (`#[tokio::test]` is single-threaded);
//! statements of tasks spawned onto other threads are not counted.

use std::fmt::Write as _;
use std::future::Future;
use std::sync::{Arc, Mutex};
use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};

/// One statement and what it moved.
#[derive(Debug, Clone, Default)]
pub struct Statement {
    pub sql: String,
    pub rows_returned: u64,
    pub rows_affected: u64,
}

impl Statement {
    /// Whether the statement changed rows or took row locks. Postgres reports
    /// a SELECT's row count as affected too, so only writing verbs count.
    pub fn writes(&self) -> bool {
        let sql = self.sql.to_ascii_uppercase();
        let locks = sql.contains("FOR UPDATE") || sql.contains("FOR NO KEY UPDATE");
        let verb = ["INSERT INTO", "UPDATE ", "DELETE FROM"]
            .iter()
            .any(|verb| sql.contains(verb));
        locks || (verb && self.rows_affected > 0)
    }
}

/// Every statement a measured future ran.
#[derive(Debug, Default)]
pub struct Spent {
    pub statements: Vec<Statement>,
}

impl Spent {
    pub fn rows_read(&self) -> u64 {
        self.statements.iter().map(|s| s.rows_returned).sum()
    }

    pub fn writes(&self) -> Vec<&Statement> {
        self.statements.iter().filter(|s| s.writes()).collect()
    }

    /// Statements whose SQL contains `needle`.
    pub fn matching(&self, needle: &str) -> Vec<&Statement> {
        self.statements
            .iter()
            .filter(|s| s.sql.contains(needle))
            .collect()
    }

    /// Fails with every statement listed when the pass wrote anything, ran
    /// a statement containing one of `forbidden`, ran more than
    /// `max_statements` statements or read more than `max_rows` rows.
    pub fn assert_within(&self, max_statements: usize, max_rows: u64, forbidden: &[&str]) {
        let mut problems = Vec::new();
        if !self.writes().is_empty() {
            problems.push(format!("{} writing statements", self.writes().len()));
        }
        for needle in forbidden {
            if !self.matching(needle).is_empty() {
                problems.push(format!("ran `{needle}`"));
            }
        }
        if self.statements.len() > max_statements {
            problems.push(format!(
                "{} statements (budget {max_statements})",
                self.statements.len()
            ));
        }
        if self.rows_read() > max_rows {
            problems.push(format!(
                "{} rows read (budget {max_rows})",
                self.rows_read()
            ));
        }
        assert!(problems.is_empty(), "{}\n{}", problems.join("; "), self);
    }
}

impl std::fmt::Display for Spent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for s in &self.statements {
            let sql: String = s.sql.split_whitespace().collect::<Vec<_>>().join(" ");
            writeln!(
                f,
                "  [{} rows{}] {}",
                s.rows_returned,
                if s.writes() { ", WRITES" } else { "" },
                sql.chars().take(240).collect::<String>()
            )?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Fields {
    summary: String,
    statement: String,
    rows_returned: u64,
    rows_affected: u64,
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "summary" => self.summary = value.to_owned(),
            "db.statement" => self.statement = value.to_owned(),
            _ => {}
        }
    }
    fn record_u64(&mut self, field: &Field, value: u64) {
        match field.name() {
            "rows_returned" => self.rows_returned = value,
            "rows_affected" => self.rows_affected = value,
            _ => {}
        }
    }
    fn record_i64(&mut self, field: &Field, value: i64) {
        self.record_u64(field, value.max(0) as u64);
    }
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let mut text = String::new();
        let _ = write!(text, "{value:?}");
        match field.name() {
            "summary" | "db.statement" => self.record_str(field, text.trim_matches('"')),
            _ => {}
        }
    }
}

struct Recorder(Arc<Mutex<Vec<Statement>>>);

impl<S: tracing::Subscriber> Layer<S> for Recorder {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        if event.metadata().target() != "sqlx::query" {
            return;
        }
        let mut fields = Fields::default();
        event.record(&mut fields);
        // sqlx leaves `db.statement` empty when the summary is the whole SQL.
        let sql = if fields.statement.trim().is_empty() {
            fields.summary
        } else {
            fields.statement
        };
        self.0.lock().unwrap().push(Statement {
            sql: sql.trim().to_owned(),
            rows_returned: fields.rows_returned,
            rows_affected: fields.rows_affected,
        });
    }
}

/// Run `future`, recording every statement it runs on this thread.
pub async fn measure<T>(future: impl Future<Output = T>) -> (T, Spent) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::registry().with(Recorder(seen.clone()));
    let out = {
        let _guard = tracing::subscriber::set_default(subscriber);
        future.await
    };
    let statements = std::mem::take(&mut *seen.lock().unwrap());
    (out, Spent { statements })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::StorageBackend;

    #[tokio::test]
    async fn it_counts_statements_rows_and_writes() {
        let db = StorageBackend::test_database();
        let ((), spent) = measure(async {
            sqlx::query("SELECT generate_series(1, 3)")
                .fetch_all(db.pool())
                .await
                .unwrap();
            sqlx::query("CREATE TEMP TABLE budget_probe (id int)")
                .execute(db.pool())
                .await
                .unwrap();
        })
        .await;
        let reads = spent.matching("generate_series");
        assert_eq!(reads.len(), 1, "{spent}");
        assert_eq!(reads[0].rows_returned, 3, "{spent}");
        assert!(spent.writes().is_empty(), "{spent}");

        let ((), spent) = measure(async {
            sqlx::query("CREATE TABLE IF NOT EXISTS budget_probe_rows (id int)")
                .execute(db.pool())
                .await
                .unwrap();
            sqlx::query("INSERT INTO budget_probe_rows VALUES (1), (2)")
                .execute(db.pool())
                .await
                .unwrap();
        })
        .await;
        assert_eq!(spent.writes().len(), 1, "{spent}");
    }
}
