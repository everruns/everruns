use super::*;

/// Opaque continuation cursor for segmented ATIF export.
///
/// Encodes the session id it was minted for plus the absolute step offset
/// (0-based index into the full folded step list) where the next segment
/// begins. It is base64url(JSON) — not encrypted, but tamper-evident by
/// construction: the session binding is re-checked against the path session on
/// decode (a cursor forged for another session is rejected), and the offset is
/// bounds-checked against the resolved session's own step count. It therefore
/// cannot widen scope (the session is always resolved org-scoped from the path)
/// or drive unbounded work (the offset only indexes into that session's steps).
#[derive(Debug, Clone, PartialEq, Eq)]
struct SegmentCursor {
    session_id: String,
    /// Absolute 0-based step offset where the next segment starts.
    offset: usize,
}

/// Cursor schema tag, bumped if the wire shape changes.
const CURSOR_VERSION: u8 = 1;
/// Hard cap on an accepted cursor's base64 length, so a bogus giant `cursor=`
/// query value is rejected before any allocation/parsing work (TM-DOS/TM-API).
const MAX_CURSOR_BYTES: usize = 4096;

impl SegmentCursor {
    fn encode(&self) -> String {
        use base64::Engine;
        let payload = json!({
            "v": CURSOR_VERSION,
            "sid": self.session_id,
            "off": self.offset,
        });
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(serde_json::to_vec(&payload).unwrap_or_default())
    }

    /// Decode and validate a cursor for `expected_session`. Returns the absolute
    /// step offset. Any malformed input, version mismatch, or session mismatch
    /// is a caller error (surfaced as HTTP 400), never a panic.
    fn decode(raw: &str, expected_session: &str) -> Result<usize, CursorError> {
        use base64::Engine;
        if raw.len() > MAX_CURSOR_BYTES {
            return Err(CursorError("cursor is too long"));
        }
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(raw.as_bytes())
            .map_err(|_| CursorError("cursor is not valid base64url"))?;
        let value: Value =
            serde_json::from_slice(&bytes).map_err(|_| CursorError("cursor is not valid JSON"))?;
        let obj = value
            .as_object()
            .ok_or(CursorError("cursor is malformed"))?;
        if obj.get("v").and_then(Value::as_u64) != Some(CURSOR_VERSION as u64) {
            return Err(CursorError("unsupported cursor version"));
        }
        let sid = obj
            .get("sid")
            .and_then(Value::as_str)
            .ok_or(CursorError("cursor is missing a session"))?;
        // THREAT[TM-TENANT]: the cursor's session must match the path session.
        // Scope is always the path session (resolved org-scoped by the caller);
        // this check just rejects a cursor minted for a different session so a
        // stale/confused cursor cannot silently read another trajectory.
        if sid != expected_session {
            return Err(CursorError("cursor does not belong to this session"));
        }
        let offset = obj
            .get("off")
            .and_then(Value::as_u64)
            .ok_or(CursorError("cursor is missing an offset"))?;
        usize::try_from(offset).map_err(|_| CursorError("cursor offset is out of range"))
    }
}

/// Validate and decode the cheap, session-bound parts of a segmented ATIF cursor.
///
/// This must run before loading or folding session events in request handlers so
/// malformed, oversized, or foreign-session cursors fail without expensive work.
pub fn decode_segment_cursor(cursor: &str, expected_session: &str) -> Result<usize, CursorError> {
    SegmentCursor::decode(cursor, expected_session)
}

/// A rejected cursor. Rendered as an HTTP 400 by the export route; never a panic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorError(
    /// The reason the cursor was rejected.
    pub &'static str,
);

impl std::fmt::Display for CursorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for CursorError {}

/// One byte-bounded segment of a segmented ATIF export.
#[derive(Debug)]
pub struct SegmentedTrajectory {
    /// A standalone, valid ATIF-v1.7 document holding this segment's steps.
    pub document: Value,
    /// Images flattened to markers within THIS segment's steps (per-segment
    /// `X-Atif-Images-Omitted` semantics; mirrored in root `extra.images_omitted`).
    pub images_omitted: usize,
    /// Opaque cursor selecting the next segment, or `None` on the final/only
    /// segment. When present it is also embedded in the document's
    /// `continued_trajectory_ref` URL.
    pub next_cursor: Option<String>,
    /// 0-based index of this segment in the chain.
    pub segment_index: usize,
}

/// Build one segment of a segmented ATIF export.
///
/// `cursor` is `None` for the first segment, or the opaque cursor returned by
/// the previous segment. `max_bytes` bounds the serialized segment: steps are
/// added greedily until the next step would push the segment over the cap, and
/// every segment holds at least one step. A single step whose own serialization
/// exceeds `max_bytes` is returned alone as its segment (and may exceed the cap
/// — the only way to make progress without dropping data). `link_base` is the
/// absolute request path used to build `continued_trajectory_ref`
/// (e.g. `/v1/platform/sessions/{id}/export`); the query is appended by this function.
///
/// Errors only on a bad `cursor` (→ HTTP 400).
pub fn build_segment(
    session_id: &str,
    events: &[Event],
    options: AtifOptions,
    cursor: Option<&str>,
    max_bytes: usize,
    link_base: &str,
) -> Result<SegmentedTrajectory, CursorError> {
    // Validate attacker-controlled cursor syntax/session binding before the
    // expensive event fold. Only the offset bounds check needs folded step count.
    let start = match cursor {
        None => 0,
        Some(raw) => decode_segment_cursor(raw, session_id)?,
    };

    let folded = fold_events(events, options.redact_content);
    let all_steps = folded.steps;
    let total = all_steps.len();

    // An offset at/after the end is only valid when it is exactly the end (an
    // empty session, or a client re-fetching past the tail).
    if start > total {
        return Err(CursorError("cursor offset is past the end of the session"));
    }

    // Segment index is derivable from the offset only when segments are uniform,
    // which they are not (byte-bounded). Recompute it by replaying the greedy
    // packing from 0 up to `start` so the index is exact and cheap.
    let segment_index = segment_index_for_offset(&all_steps, start, max_bytes);

    // Pack steps [start..end] greedily under the byte budget. `start == total`
    // (empty session, or a cursor at the tail) yields an empty final segment
    // with no continuation, mirroring the whole-doc export of an empty session.
    let end = if start < total {
        pack_end(&all_steps, start, max_bytes)
    } else {
        start
    };
    let has_more = end < total;

    let segment_steps: Vec<Value> = all_steps[start..end].to_vec();
    let images_omitted = count_omitted_images(&segment_steps);

    let mut root_extra = Map::new();
    root_extra.insert("segment_index".to_string(), json!(segment_index));
    if images_omitted > 0 {
        root_extra.insert("images_omitted".to_string(), json!(images_omitted));
    }
    // The session-level turn roll-up is global; carry it once, on the final
    // segment, so it is not duplicated across the chain.
    if !has_more && !folded.turns.is_empty() {
        root_extra.insert("turns".to_string(), Value::Array(folded.turns));
    }

    let next_cursor = has_more.then(|| {
        SegmentCursor {
            session_id: session_id.to_string(),
            offset: end,
        }
        .encode()
    });

    let final_metrics = segment_final_metrics(&segment_steps);
    let trajectory_id = format!("{session_id}#segment-{segment_index}");
    let mut document = assemble_document(
        Some(session_id),
        Some(&trajectory_id),
        folded.model_name,
        final_metrics,
        segment_steps,
        root_extra,
    );
    // Same always-on secret scrubbing as the whole-doc path, per segment. Run
    // it BEFORE inserting the continuation link so the scrubber cannot corrupt
    // the opaque base64url cursor (which is machine-generated, not user content
    // — it carries nothing to scrub).
    sanitize_value(&mut document, false);
    if let Some(cursor) = &next_cursor {
        let reference = json!(continuation_ref(link_base, cursor));
        if let Value::Object(map) = &mut document {
            // Per Harbor RFC 0001, `continued_trajectory_ref` is a root string
            // field; also mirror it into `extra` as segment bookkeeping.
            map.insert("continued_trajectory_ref".to_string(), reference.clone());
            if let Some(Value::Object(extra)) = map.get_mut("extra") {
                extra.insert("continued_trajectory_ref".to_string(), reference);
            }
        }
    }

    Ok(SegmentedTrajectory {
        document,
        images_omitted,
        next_cursor,
        segment_index,
    })
}

/// The `continued_trajectory_ref` value: the export path with the segmented
/// query and the opaque cursor. A relative reference so it works regardless of
/// host/scheme; consumers resolve it against the request origin.
fn continuation_ref(link_base: &str, cursor: &str) -> String {
    format!("{link_base}?format=atif&segmented=true&cursor={cursor}")
}

/// Greedily choose the exclusive end index for a segment starting at `start`.
/// Always returns at least `start + 1` (one step per segment). A step that
/// alone exceeds `max_bytes` is still returned alone.
fn pack_end(steps: &[Value], start: usize, max_bytes: usize) -> usize {
    debug_assert!(start < steps.len(), "callers guarantee at least one step");
    // Document scaffold overhead (schema_version, agent, final_metrics keys,
    // trajectory_id, extra, continued_trajectory_ref). A generous fixed reserve
    // keeps packing O(n) without serializing the whole doc per candidate; the
    // reserve is far below the 50 MiB production cap and the final segment is
    // never re-checked because at least one step is always emitted.
    const SCAFFOLD_RESERVE: usize = 4096;
    let budget = max_bytes.saturating_sub(SCAFFOLD_RESERVE);

    let mut end = start + 1;
    let mut used = step_bytes(&steps[start]);
    while end < steps.len() {
        let next = step_bytes(&steps[end]) + 1; // +1 for the array comma
        if used + next > budget {
            break;
        }
        used += next;
        end += 1;
    }
    end
}

/// Serialized byte length of one step (used for byte-budget packing).
fn step_bytes(step: &Value) -> usize {
    serde_json::to_vec(step).map(|v| v.len()).unwrap_or(0)
}

/// Replay greedy packing from offset 0 to derive the 0-based segment index that
/// begins at `start`. Cheap: one pass over the prefix's step sizes.
fn segment_index_for_offset(steps: &[Value], start: usize, max_bytes: usize) -> usize {
    let mut index = 0;
    let mut cursor = 0;
    while cursor < start {
        cursor = pack_end(steps, cursor, max_bytes);
        index += 1;
    }
    index
}

/// Count image markers (`extra.omitted_images[]` entries) across a segment's
/// steps, for per-segment `images_omitted` bookkeeping.
pub(super) fn count_omitted_images(steps: &[Value]) -> usize {
    steps
        .iter()
        .filter_map(|s| s.get("extra"))
        .filter_map(|e| e.get("omitted_images"))
        .filter_map(Value::as_array)
        .map(Vec::len)
        .sum()
}

/// Per-segment `final_metrics`, summed over the segment's own agent steps. A
/// segment is a standalone trajectory, so its `final_metrics` describe only its
/// steps (not the whole session).
fn segment_final_metrics(steps: &[Value]) -> Value {
    let mut totals = Totals::default();
    for step in steps {
        let Some(metrics) = step.get("metrics").and_then(Value::as_object) else {
            continue;
        };
        totals.any = true;
        totals.prompt += metrics
            .get("prompt_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        totals.completion += metrics
            .get("completion_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        totals.cached += metrics
            .get("cached_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if let Some(cost) = metrics.get("cost_usd").and_then(Value::as_f64) {
            *totals.cost_usd.get_or_insert(0.0) += cost;
        }
    }
    totals.to_final_metrics(steps.len())
}
