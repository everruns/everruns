//! Immutable event-pointer authority is the original authenticated feed tuple.
//! Organization placement may change after Ack; it never redirects old custody.
use super::{ControlPlane, DataPlane, HttpDataPlane};
use everruns_contracts::dataplane::{FeedBatch, FeedRecord, Record};
use everruns_contracts::typed_id::SessionId;
use serde_json::Value;

/// The original plane, including an explicit rename alias but never today's
/// organization assignment. Outbound credentials remain plane-specific.
pub(super) async fn original_plane(
    cp: &ControlPlane,
    id: &str,
) -> anyhow::Result<Box<dyn DataPlane>> {
    let canonical = cp
        .db
        .dp_link_credentials(id)
        .await?
        .map(|credentials| credentials.data_plane_id)
        .unwrap_or_else(|| id.to_owned());
    let row =
        cp.db.dp_data_plane(&canonical).await?.ok_or_else(|| {
            anyhow::anyhow!("original feed data plane {id} is no longer registered")
        })?;
    let link = super::credentials::link_for(cp, id).await?;
    Ok(Box::new(HttpDataPlane::new(row, &link, cp.http.clone())))
}

/// Only old mutable pointers delay prefix Ack. A malformed partial reference
/// is rejected rather than silently downgraded into legacy behavior.
#[cfg(test)]
pub(super) fn legacy_pointer(record: &Record) -> bool {
    matches!(record, Record::Events { custody: None, .. })
}

pub(super) struct Pointer<'a> {
    pub session: SessionId,
    pub org: i64,
    pub from: i32,
    pub to: i32,
    pub types: &'a [String],
    pub query: String,
}

pub(super) fn pointer<'a>(
    batch: &FeedBatch,
    record: &'a FeedRecord,
    from: i32,
) -> anyhow::Result<Pointer<'a>> {
    let Record::Events {
        session_id,
        from: original_from,
        to,
        types,
        history_branch,
        custody,
    } = &record.record
    else {
        anyhow::bail!("feed record is not an event pointer");
    };
    let session = session_id.parse::<SessionId>()?;
    let org = super::org_internal(&record.org_id)
        .ok_or_else(|| anyhow::anyhow!("event pointer has no organization"))?;
    anyhow::ensure!(
        from >= *original_from && from <= *to,
        "event pointer page lies outside its recorded range"
    );
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query
        .append_pair("from", &from.to_string())
        .append_pair("to", &to.to_string())
        .append_pair("paged", "1");
    if !types.is_empty() {
        query.append_pair("types", &types.join(","));
    }
    if let Some(custody) = custody {
        let branch = history_branch.ok_or_else(|| {
            anyhow::anyhow!("event custody reference is missing its history branch")
        })?;
        anyhow::ensure!(
            custody.manifest_sha256.len() == 64
                && custody
                    .manifest_sha256
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
            "invalid event custody manifest digest"
        );
        anyhow::ensure!(
            !batch.source.is_empty(),
            "event custody reference is missing its original source"
        );
        query
            .append_pair("feed_source", &batch.source)
            .append_pair("feed_incarnation", &batch.incarnation.to_string())
            .append_pair("feed_index", &record.index.to_string())
            .append_pair("feed_ordinal", &record.ordinal.to_string())
            .append_pair("history_branch", &branch.to_string())
            .append_pair("custody_sha256", &custody.manifest_sha256);
    }
    Ok(Pointer {
        session,
        org,
        from,
        to: *to,
        types,
        query: query.finish(),
    })
}

pub(super) fn validates_rows(
    pointer: &Pointer<'_>,
    rows: &[everruns_contracts::dataplane::SessionEventRow],
) -> anyhow::Result<()> {
    let mut previous = None;
    for row in rows {
        anyhow::ensure!(
            row.sequence >= pointer.from && row.sequence <= pointer.to,
            "event custody page escaped its sequence range"
        );
        anyhow::ensure!(
            previous.is_none_or(|previous| row.sequence > previous),
            "event custody page is not ordered"
        );
        anyhow::ensure!(
            pointer.types.is_empty()
                || pointer
                    .types
                    .iter()
                    .any(|kind| kind == "*" || kind == &row.event_type),
            "event custody page escaped its event types"
        );
        previous = Some(row.sequence);
    }
    Ok(())
}

/// New references always select the immutable reader, even when discovery is
/// stale. A server that cannot read one must fail, never query mutable EVENTS.
pub(super) fn is_reference_query(query: &str) -> bool {
    url::form_urlencoded::parse(query.as_bytes()).any(|(key, _)| key == "custody_sha256")
}

pub(super) fn page(
    value: Value,
) -> anyhow::Result<everruns_contracts::dataplane::SessionEventPage> {
    if value.is_array() {
        let events: Vec<everruns_contracts::dataplane::SessionEventRow> =
            serde_json::from_value(value)?;
        // Old bare arrays have no `more` flag, including byte-limited pages
        // smaller than the row bound. One extra empty request is safe; assuming
        // completion from a short array can silently lose later large events.
        let more = !events.is_empty();
        Ok(everruns_contracts::dataplane::SessionEventPage { events, more })
    } else {
        Ok(serde_json::from_value(value)?)
    }
}
