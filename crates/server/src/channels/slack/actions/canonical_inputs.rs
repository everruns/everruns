//! Slack's existing authorization rules read the journal owner. V2 never
//! rebuilds an unbounded conversation in CP or trusts copied message arguments.
use super::*;
use crate::{domains::data_plane::session_plane::SessionPlane, storage::EventRow};
use everruns_contracts::{dataplane::SessionEventRow, typed_id::MessageId};
fn projected(
    invoker: &DbSlackActionInvoker,
    row: SessionEventRow,
) -> Result<EventRow, SlackActionError> {
    let mut projected = EventRow {
        id: row
            .id
            .parse()
            .map_err(|_| SlackActionError::Transient("invalid canonical event id".into()))?,
        session_id: invoker.session_id,
        sequence: row.sequence,
        event_type: row.event_type,
        ts: row.ts,
        created_at: row.ts,
        context: row.context,
        data: row.data,
        metadata: None,
        tags: None,
    };
    projected.metadata = crate::domains::messages::trusted_provenance::open(
        invoker.encryption.as_deref(),
        invoker.org_id,
        &projected,
    );
    Ok(projected)
}
fn failed(e: impl std::fmt::Display) -> SlackActionError {
    SlackActionError::Transient(format!("canonical input lookup: {e}"))
}
impl DbSlackActionInvoker {
    async fn plane(&self) -> Result<Option<SessionPlane>, SlackActionError> {
        SessionPlane::of(&self.db, self.org_id, self.session_id)
            .await
            .map_err(failed)
    }
    pub(super) async fn canonical_input(
        &self,
        id: MessageId,
    ) -> Result<Option<EventRow>, SlackActionError> {
        let Some(plane) = self.plane().await? else {
            return self
                .db
                .find_input_message_event(self.session_id, id)
                .await
                .map_err(failed);
        };
        let rows = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            plane.canonical_inputs_page(1, i32::MAX, &[id.to_string()], None),
        )
        .await
        .map_err(failed)?
        .map_err(failed)?;
        rows.events
            .into_iter()
            .filter(|r| r.event_type == "input.message")
            .map(|r| projected(self, r))
            .next()
            .transpose()
    }
    /// The session's newest input.
    pub(super) async fn canonical_newest(&self) -> Result<Option<EventRow>, SlackActionError> {
        let Some(plane) = self.plane().await? else {
            return self
                .db
                .latest_input_message_event_since(self.session_id, 0)
                .await
                .map_err(failed);
        };
        let page = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            plane.canonical_inputs_page(1, i32::MAX, &[], Some(1)),
        )
        .await
        .map_err(failed)?
        .map_err(failed)?;
        page.events
            .into_iter()
            .last()
            .map(|r| projected(self, r))
            .transpose()
    }
    pub(super) async fn canonical_recent(
        &self,
        endpoint: &str,
    ) -> Result<Vec<EventRow>, SlackActionError> {
        let Some(plane) = self.plane().await? else {
            return self
                .db
                .recent_input_message_events_for_channel(self.session_id, endpoint, 20)
                .await
                .map_err(failed);
        };
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let mut recent = Vec::new();
            let mut to = i32::MAX;
            while recent.len() < 20 {
                let Some((page, next)) = newest_inputs(&plane, to).await? else {
                    break;
                };
                for row in page.into_iter().rev() {
                    if row.data["message"]["metadata"]["_channel_id"] == endpoint
                        && recent.len() < 20
                    {
                        recent.push(projected(self, row)?);
                    }
                }
                to = next;
            }
            Ok(recent)
        })
        .await
        .map_err(failed)?
    }
    pub(super) async fn canonical_reply_target(
        &self,
        reference: &str,
        ingress: &str,
        endpoint: &str,
    ) -> Result<Option<(String, String)>, SlackActionError> {
        let Some(plane) = self.plane().await? else {
            return Ok(self
                .db
                .channel_inputs_for_slack_ts(self.session_id, endpoint, reference)
                .await
                .map_err(failed)?
                .iter()
                .find_map(|row| {
                    super::post_message::slack_target(row, ingress, endpoint)
                        .ok()
                        .flatten()
                }));
        };
        let posted = slack_ts_time(reference);
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let mut to = i32::MAX;
            loop {
                let Some((page, next)) = newest_inputs(&plane, to).await? else {
                    return Ok(None);
                };
                for row in page.into_iter().rev() {
                    if posted.is_some_and(|posted| appended_before_posted(row.ts, posted)) {
                        return Ok(None);
                    }
                    let meta = &row.data["message"]["metadata"];
                    if meta["_channel_id"] == endpoint
                        && (meta["slack_ts"] == reference || meta["slack_thread_ts"] == reference)
                    {
                        let row = projected(self, row)?;
                        if let Ok(Some(target)) =
                            super::post_message::slack_target(&row, ingress, endpoint)
                        {
                            return Ok(Some(target));
                        }
                    }
                }
                to = next;
            }
        })
        .await
        .map_err(failed)?
    }
}

/// How far an input's append time may run ahead of the Slack timestamp of
/// the message it carries (clock skew between Slack and the data plane).
const SLACK_CLOCK_SKEW: chrono::Duration = chrono::Duration::minutes(5);

/// The time a Slack message timestamp (`<seconds>.<micros>`) names.
fn slack_ts_time(reference: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let seconds = reference.split_once('.')?.0.parse::<i64>().ok()?;
    chrono::DateTime::from_timestamp(seconds, 0)
}

/// Whether an input appended at `appended` is older than any input that
/// could carry a Slack message posted at `posted`.
///
/// Decision (2026-12-17): the newest-first reply lookup stops here. A
/// reference that is not one of the session's inputs (the agent's own
/// earlier post, a message from another conversation) otherwise walked a
/// 39k-event session's whole input history, ran past the 10 s deadline and
/// reached the agent as an internal error on every retry instead of the
/// "not a Slack message of this conversation" answer it can act on. A
/// message is appended after Slack stamps it, so nothing older can match.
fn appended_before_posted(
    appended: chrono::DateTime<chrono::Utc>,
    posted: chrono::DateTime<chrono::Utc>,
) -> bool {
    appended < posted - SLACK_CLOCK_SKEW
}

/// Inputs one newest-first lookup page holds.
const NEWEST_INPUTS_PAGE: usize = 100;

/// The newest inputs at or before `to`, oldest first, and the bound for
/// the page before them; `None` when none are left.
///
/// Decision (2026-12-15): the lookups walk back from the newest input. The
/// conversation and the message a reply names are almost always recent, and
/// walking forward from sequence 1 read a 35k-event session's whole log on
/// every post, past the 10 s deadline, so every Slack post failed.
async fn newest_inputs(
    plane: &SessionPlane,
    to: i32,
) -> Result<Option<(Vec<SessionEventRow>, i32)>, SlackActionError> {
    if to < 1 {
        return Ok(None);
    }
    let page = plane
        .canonical_inputs_page(1, to, &[], Some(NEWEST_INPUTS_PAGE))
        .await
        .map_err(failed)?;
    let Some(first) = page.events.first().map(|row| row.sequence) else {
        return Ok(None);
    };
    let next = if page.events.len() < NEWEST_INPUTS_PAGE {
        0
    } else {
        first.saturating_sub(1)
    };
    Ok(Some((page.events, next)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    #[test]
    fn a_slack_timestamp_names_its_second() {
        assert_eq!(
            slack_ts_time("1797494812.587459"),
            Some(Utc.with_ymd_and_hms(2026, 12, 17, 8, 6, 52).unwrap())
        );
        assert_eq!(slack_ts_time("not-a-ts"), None);
        assert_eq!(slack_ts_time("99999999999999999999.1"), None);
    }

    #[test]
    fn the_reply_lookup_stops_at_inputs_older_than_the_message() {
        let posted = Utc.with_ymd_and_hms(2026, 12, 17, 8, 6, 52).unwrap();
        // Appended after the post, or within the skew before it: may match.
        assert!(!appended_before_posted(
            posted + chrono::Duration::seconds(2),
            posted
        ));
        assert!(!appended_before_posted(
            posted - chrono::Duration::minutes(4),
            posted
        ));
        // Appended well before Slack stamped the message: cannot carry it.
        assert!(appended_before_posted(
            posted - chrono::Duration::minutes(6),
            posted
        ));
        assert!(appended_before_posted(
            posted - chrono::Duration::days(3),
            posted
        ));
    }
}
