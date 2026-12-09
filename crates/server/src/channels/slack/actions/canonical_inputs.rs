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
            plane.messages(&[id.to_string()]),
        )
        .await
        .map_err(failed)?
        .map_err(failed)?;
        rows.into_iter()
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
            plane.events_page(from, i32::MAX, &["input.message"], Some(1)),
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
            let mut from = 1;
            let mut recent = std::collections::VecDeque::new();
            loop {
                let page = plane
                    .events_page(from, i32::MAX, &["input.message"], None)
                    .await
                    .map_err(failed)?;
                let next = page.events.last().map(|r| r.sequence.saturating_add(1));
                for row in page.events {
                    if row.data["message"]["metadata"]["_channel_id"] == endpoint {
                        if recent.len() == 20 {
                            recent.pop_front();
                        }
                        recent.push_back(projected(self, row)?);
                    }
                }
                if !page.more {
                    break;
                }
                let next = next
                    .filter(|n| *n > from)
                    .ok_or_else(|| failed("cursor did not advance"))?;
                from = next;
            }
            Ok(recent.into_iter().rev().collect())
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
            let mut from = 1;
            loop {
                let page = plane
                    .events_page(from, i32::MAX, &["input.message"], None)
                    .await
                    .map_err(failed)?;
                let next = page.events.last().map(|r| r.sequence.saturating_add(1));
                for row in page.events {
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
                if !page.more {
                    return Ok(None);
                }
                let next = next
                    .filter(|n| *n > from)
                    .ok_or_else(|| failed("cursor did not advance"))?;
                from = next;
            }
        })
        .await
        .map_err(failed)?
    }
}
