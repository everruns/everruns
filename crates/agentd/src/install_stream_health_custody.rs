//! The immutable shared archive is the install consumer's durable Health inbox.
//! Parts are bounded transport progress; only verified archive finalization can
//! advance the primary source position. No population or assembly cache is held.
use super::*;
use crate::dp::{
    FEED_HEALTH_MAX_BYTES, FEED_HEALTH_MAX_PARTS, FeedHealthPart, FeedHealthPartAck,
    HEALTH_PART_ORGS, HealthOrgDigest, Record,
};

// Reject excess operations before retaining any request body. The permit moves
// through the CPU closure, so cancelling HTTP cannot admit replacement payloads
// while uncancellable parsing/validation is still running.
#[derive(Clone)]
pub(super) struct Intake(Arc<tokio::sync::Semaphore>);
impl Intake {
    pub(super) fn new() -> Self {
        Self(Arc::new(tokio::sync::Semaphore::new(4)))
    }
}

pub(super) async fn accept(
    State(gateway): State<Arc<Gateway>>,
    axum::Extension(intake): axum::Extension<Intake>,
    request: axum::extract::Request,
) -> Result<Json<FeedHealthPartAck>, ApiError> {
    let store = gateway
        .install()
        .and_then(|install| install.store.clone())
        .ok_or_else(|| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "multipart Health requires the install's shared archive".into(),
            )
        })?;
    let request_permit = intake.0.try_acquire_owned().map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "multipart Health intake is busy; retry".into(),
        )
    })?;
    let bytes = axum::body::to_bytes(request.into_body(), FEED_HEALTH_MAX_BYTES)
        .await
        .map_err(|error| (StatusCode::PAYLOAD_TOO_LARGE, error.to_string()))?;
    let (part, _request_permit) = crate::read_cpu::spawn(move || {
        let part: FeedHealthPart = serde_json::from_slice(&bytes)?;
        validate(&part)?;
        anyhow::ensure!(
            !part.data_plane.is_empty() && part.data_plane.len() <= 128,
            "invalid data plane identity"
        );
        anyhow::ensure!(part.incarnation > 0, "invalid feed incarnation");
        let shard = part
            .source
            .strip_prefix("shard-")
            .and_then(|id| id.parse::<u32>().ok());
        anyhow::ensure!(
            shard.is_some_and(|id| format!("shard-{id}") == part.source),
            "invalid install feed source"
        );
        Ok((part, request_permit))
    })
    .await
    .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    let position = (part.record.index, part.record.ordinal);
    let complete = part.part_index.is_none();
    if complete {
        // The source finishes this exact immutable object before sending parts.
        // Verifying it, rather than trusting any request bodies or cached parts,
        // makes retries and finalization after a consumer restart equally safe.
        let reference = store
            .health_archive_reference(&part.source, part.incarnation, position)
            .await
            .map_err(|error| {
                (
                    StatusCode::CONFLICT,
                    format!("Health archive not durable: {error}"),
                )
            })?;
        if reference.header != part.record
            || reference.org_count != part.org_count
            || reference.orgs_sha256 != part.population_sha256
        {
            return Err((
                StatusCode::CONFLICT,
                "Health archive does not match finalization".into(),
            ));
        }
    }
    let before = part
        .record
        .ordinal
        .checked_sub(1)
        .map(|ordinal| (part.record.index, ordinal))
        .unwrap_or((part.record.index - 1, u32::MAX));
    Ok(Json(FeedHealthPartAck {
        feed: FeedAck {
            source: part.source,
            incarnation: part.incarnation,
            stored_through: if complete { position } else { before },
            archive_now: false,
        },
        // No individual part is persisted by this stateless consumer.
        // Only the verified complete archive establishes durable custody.
        stored_part: None,
        next_part: part.part_index.map_or_else(
            || part.org_count.div_ceil(HEALTH_PART_ORGS as u64) as u32,
            |index| index + 1,
        ),
        complete,
    }))
}

fn validate(part: &FeedHealthPart) -> anyhow::Result<()> {
    i64::try_from(part.incarnation)?;
    i64::try_from(part.record.index)?;
    anyhow::ensure!(part.record.index > 0, "Health position must be positive");
    anyhow::ensure!(
        part.org_count <= u64::from(FEED_HEALTH_MAX_PARTS) * HEALTH_PART_ORGS as u64,
        "Health population exceeds negotiated part limit; preserve source and upgrade the transport"
    );
    anyhow::ensure!(
        part.population_sha256.len() == 64
            && part
                .population_sha256
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
        "invalid Health population digest"
    );
    let Record::Health { orgs, .. } = &part.record.record else {
        anyhow::bail!("expected Health record")
    };
    anyhow::ensure!(
        serde_json::to_vec(part)?.len() <= FEED_HEALTH_MAX_BYTES,
        "Health part byte limit exceeded"
    );
    let mut header = part.record.clone();
    if let Record::Health { orgs, .. } = &mut header.record {
        orgs.clear();
    }
    anyhow::ensure!(
        serde_json::to_vec(&header)?.len() <= 65536,
        "Health header byte limit exceeded"
    );
    if let Some(index) = part.part_index {
        anyhow::ensure!(
            index < FEED_HEALTH_MAX_PARTS,
            "Health part index exceeds limit"
        );
        let offset = u64::from(index) * HEALTH_PART_ORGS as u64;
        anyhow::ensure!(offset < part.org_count, "unexpected Health population part");
        let expected = (part.org_count - offset).min(HEALTH_PART_ORGS as u64) as usize;
        anyhow::ensure!(
            orgs.len() == expected,
            "Health part must contain {expected} orgs"
        );
        let mut digest = HealthOrgDigest::new();
        let mut seen = std::collections::HashSet::new();
        for org in orgs {
            anyhow::ensure!(org.org_id.len() <= 1024, "Health org identity too long");
            anyhow::ensure!(seen.insert(&org.org_id), "duplicate Health org within part");
            digest.push(org);
        }
        anyhow::ensure!(
            part.part_sha256.as_deref() == Some(digest.finish().as_str()),
            "Health part digest mismatch"
        );
    } else {
        anyhow::ensure!(
            orgs.is_empty() && part.part_sha256.is_none(),
            "Health finalize must carry only the header"
        );
    }
    Ok(())
}
