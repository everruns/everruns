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
    pub(super) async fn canonical_latest(
        &self,
        from: i32,
    ) -> Result<Option<EventRow>, SlackActionError> {
        let Some(plane) = self.plane().await? else {
            return self
                .db
                .latest_input_message_event_since(self.session_id, from)
                .await
                .map_err(failed);
        };
        let page = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            plane.canonical_inputs_page(from, i32::MAX, &[], Some(1)),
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
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let mut to = i32::MAX;
            loop {
                let Some((page, next)) = newest_inputs(&plane, to).await? else {
                    return Ok(None);
                };
                for row in page.into_iter().rev() {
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
