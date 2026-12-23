//! Bounded HTTP transport for one unchanged Health primary feed record.
use crate::dp::{
    FEED_HEALTH_PARTS, FeedAck, FeedBatch, FeedHealthPart, FeedHealthPartAck, FeedRecord,
    HEALTH_PART_ORGS, LinkCapabilities, Record,
};
use crate::node::Node;
use crate::node_control::ControlPlane;
use crate::store::feed_replay::HealthArchiveRef;
use bytes::Bytes;
use futures::{StreamExt, TryStreamExt};
use object_store::ObjectStoreExt;
use std::time::Duration;

fn header(record: &FeedRecord) -> anyhow::Result<(FeedRecord, usize)> {
    let Record::Health {
        sessions,
        running_turns,
        lag_ms,
        minute_unix_ms,
        queued,
        resumed_turns,
        forwarded,
        term,
        leader,
        nodes,
        nodes_answering,
        rss_peak_bytes,
        memory_limit_bytes,
        cpu_peak_cores,
        cpu_limit_cores,
        admit_p99_ms,
        ship_lag_p99_ms,
        orgs,
    } = &record.record
    else {
        anyhow::bail!("expected Health")
    };
    let header = FeedRecord {
        index: record.index,
        ordinal: record.ordinal,
        org_id: record.org_id.clone(),
        at_unix_ms: record.at_unix_ms,
        labels: record.labels.clone(),
        record: Record::Health {
            sessions: *sessions,
            running_turns: *running_turns,
            lag_ms: *lag_ms,
            minute_unix_ms: *minute_unix_ms,
            queued: *queued,
            resumed_turns: *resumed_turns,
            forwarded: *forwarded,
            term: *term,
            leader: leader.clone(),
            nodes: *nodes,
            nodes_answering: *nodes_answering,
            rss_peak_bytes: *rss_peak_bytes,
            memory_limit_bytes: *memory_limit_bytes,
            cpu_peak_cores: *cpu_peak_cores,
            cpu_limit_cores: *cpu_limit_cores,
            admit_p99_ms: *admit_p99_ms,
            ship_lag_p99_ms: *ship_lag_p99_ms,
            orgs: vec![],
        },
    };
    anyhow::ensure!(
        serde_json::to_vec(&header)?.len() <= 65536,
        "Health header exceeds transport limit; source retained"
    );
    Ok((header, orgs.len()))
}

/// One upload part plus one org JSON part is the maximum retained payload.
/// No whole-population temporary file can fill the node's local filesystem.
struct ArchiveWriter {
    upload: Option<Box<dyn object_store::MultipartUpload>>,
    pending: Vec<u8>,
    first: bool,
}
impl Drop for ArchiveWriter {
    fn drop(&mut self) {
        if let Some(mut upload) = self.upload.take() {
            tokio::spawn(async move {
                let _ = upload.abort().await;
            });
        }
    }
}
impl ArchiveWriter {
    async fn start(
        store: &crate::store::Store,
        name: &str,
        header: &FeedRecord,
    ) -> anyhow::Result<Self> {
        let mut value = serde_json::to_value(header)?;
        value
            .as_object_mut()
            .ok_or_else(|| anyhow::anyhow!("Health header is not object"))?
            .remove("orgs");
        let mut prefix = serde_json::to_vec(&value)?;
        anyhow::ensure!(prefix.pop() == Some(b'}'), "invalid Health header");
        let mut writer = Self {
            upload: Some(store.inner.put_multipart(&store.key(name)).await?),
            pending: Vec::with_capacity(64 << 20),
            first: true,
        };
        writer.write(b"[").await?;
        writer.write(&prefix).await?;
        writer.write(b",\"orgs\":[").await?;
        Ok(writer)
    }
    async fn write(&mut self, mut bytes: &[u8]) -> anyhow::Result<()> {
        // At most 65,536 HTTP leaves of 8 MiB fit below S3's 10,000
        // multipart limit with fixed 64 MiB non-final object parts.
        const PART: usize = 64 << 20;
        while !bytes.is_empty() {
            let n = (PART - self.pending.len()).min(bytes.len());
            self.pending.extend_from_slice(&bytes[..n]);
            bytes = &bytes[n..];
            if self.pending.len() == PART {
                let payload = std::mem::replace(&mut self.pending, Vec::with_capacity(PART));
                self.upload
                    .as_mut()
                    .ok_or_else(|| anyhow::anyhow!("Health archive upload is not active"))?
                    .put_part(payload.into())
                    .await?;
            }
        }
        Ok(())
    }
    async fn orgs(&mut self, orgs: Vec<crate::dp::OrgHealth>) -> anyhow::Result<()> {
        let bytes = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<u8>> {
            anyhow::ensure!(
                orgs.len() <= HEALTH_PART_ORGS,
                "Health part exceeds org limit"
            );
            anyhow::ensure!(
                orgs.iter().all(|org| org.org_id.len() <= 1024),
                "Health org identity exceeds limit; source retained"
            );
            Ok(serde_json::to_vec(&orgs)?)
        })
        .await??;
        if bytes.len() > 2 {
            if !self.first {
                self.write(b",").await?;
            }
            self.write(&bytes[1..bytes.len() - 1]).await?;
            self.first = false;
        }
        Ok(())
    }
    async fn finish(mut self) -> anyhow::Result<()> {
        self.write(b"]}]").await?;
        if !self.pending.is_empty() {
            self.upload
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("Health archive upload is not active"))?
                .put_part(std::mem::take(&mut self.pending).into())
                .await?;
        }
        self.upload
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Health archive upload is not active"))?
            .complete()
            .await?;
        self.upload = None;
        Ok(())
    }
}
fn archive_name(source: &str, inc: u64, pos: (u64, u32)) -> String {
    format!(
        "feed/{source}/{inc}/{:020}-{:010}-{:020}-{:010}.json",
        pos.0, pos.1, pos.0, pos.1
    )
}

impl Node {
    /// Called only when the first live record does not fit the normal request.
    /// The replicated original stays in state until immutable archive custody
    /// and logical CP acceptance have both succeeded.
    pub(crate) async fn deliver_live_health(&self, cp: &ControlPlane) -> anyhow::Result<bool> {
        let shared = self.shared.clone();
        let Some((inc, head, count)) = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            let state = shared.state.read();
            let Some(row) = state.feed.records.front() else {
                return Ok(None);
            };
            if !matches!(row.record, Record::Health { .. }) {
                return Ok(None);
            }
            let (head, count) = header(row)?;
            Ok(Some((state.incarnation.max(1), head, count)))
        })
        .await??
        else {
            return Ok(false);
        };
        anyhow::ensure!(
            count as u64 <= u64::from(crate::dp::FEED_HEALTH_MAX_PARTS) * HEALTH_PART_ORGS as u64,
            "Health exceeds negotiated population limit; source retained"
        );
        {
            let mut retry = self.control.health_retry.lock();
            let now = std::time::Instant::now();
            anyhow::ensure!(
                retry.1.is_none_or(|at| at <= now),
                "Health delivery is backing off; original source retained"
            );
            retry.0 = retry.0.saturating_add(1).min(5);
            retry.1 = Some(now + Duration::from_secs((1u64 << retry.0).min(30)));
        }
        let pos = (head.index, head.ordinal);
        let mut cached = self.control.health_archive.lock().clone();
        if let Some((_, _, reference)) = &cached {
            let meta = reference.archive_meta()?;
            match self.cfg.store.inner.head(&meta.location).await {
                Ok(current)
                    if current.size == meta.size
                        && current.e_tag == meta.e_tag
                        && current.version == meta.version => {}
                Ok(_) | Err(object_store::Error::NotFound { .. }) => cached = None,
                Err(error) => return Err(error.into()),
            }
        }
        let reference = if let Some((old_inc, old_pos, reference)) =
            cached.filter(|(old_inc, old_pos, _)| *old_inc == inc && *old_pos == pos)
        {
            let _ = (old_inc, old_pos);
            reference
        } else {
            let mut writer = ArchiveWriter::start(
                &self.cfg.store,
                &archive_name(&self.source(), inc, pos),
                &head,
            )
            .await?;
            for offset in (0..count).step_by(HEALTH_PART_ORGS) {
                let shared = self.shared.clone();
                let expected = head.clone();
                let orgs = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
                    let state = shared.state.read();
                    anyhow::ensure!(
                        state.incarnation.max(1) == inc,
                        "feed incarnation changed during Health archive"
                    );
                    let row =
                        state.feed.records.front().ok_or_else(|| {
                            anyhow::anyhow!("Health left live feed during archive")
                        })?;
                    let (current, total) = header(row)?;
                    anyhow::ensure!(
                        current == expected && total == count,
                        "Health identity changed during archive"
                    );
                    let Record::Health { orgs, .. } = &row.record else {
                        unreachable!()
                    };
                    Ok(orgs[offset..(offset + HEALTH_PART_ORGS).min(count)].to_vec())
                })
                .await??;
                writer.orgs(orgs).await?;
            }
            writer.finish().await?;
            let reference = self
                .cfg
                .store
                .health_archive_reference(&self.source(), inc, pos)
                .await?;
            *self.control.health_archive.lock() = Some((inc, pos, reference.clone()));
            reference
        };
        self.replay_health_population(cp, &self.source(), inc, reference)
            .await?;
        self.propose(crate::state::Command::FeedAcked { through: pos })
            .await?;
        *self.control.health_archive.lock() = None;
        *self.control.health_retry.lock() = (0, None);
        Ok(true)
    }

    pub(crate) async fn replay_health_population(
        &self,
        cp: &ControlPlane,
        source: &str,
        incarnation: u64,
        mut reference: HealthArchiveRef,
    ) -> anyhow::Result<()> {
        let mut discovery = self
            .http
            .get(format!("{}/dp/v1/capabilities", cp.url))
            .timeout(Duration::from_secs(5));
        if let Some(token) = &cp.token {
            discovery = discovery.bearer_auth(token);
        }
        let response = discovery.send().await?;
        let multipart = if response.status() == reqwest::StatusCode::NOT_FOUND {
            false
        } else {
            let response = response.error_for_status()?;
            let mut stream = response.bytes_stream();
            let mut bytes = Vec::new();
            while let Some(chunk) = stream.try_next().await? {
                anyhow::ensure!(
                    bytes.len().saturating_add(chunk.len()) <= 65536,
                    "CP discovery exceeds limit"
                );
                bytes.extend_from_slice(&chunk);
            }
            serde_json::from_slice::<LinkCapabilities>(&bytes)?.supports(FEED_HEALTH_PARTS)
        };
        if !multipart {
            // Legacy peer receives its original contract, streamed from an
            // immutable single-row archive. A 413 retains source/archive and
            // explicitly requires a CP upgrade; unknown fragments are not sent.
            if reference.archive_meta().is_err() {
                let pos = (reference.header.index, reference.header.ordinal);
                let mut writer = ArchiveWriter::start(
                    &self.cfg.store,
                    &archive_name(source, incarnation, pos),
                    &reference.header,
                )
                .await?;
                let mut parts = self.cfg.store.stream_health_parts(reference.clone()).await;
                while let Some(part) = parts.next().await {
                    writer.orgs(part?.orgs).await?;
                }
                let pos = (reference.header.index, reference.header.ordinal);
                writer.finish().await?;
                reference = self
                    .cfg
                    .store
                    .health_archive_reference(source, incarnation, pos)
                    .await?;
            }
            return self
                .send_legacy_health(cp, source, incarnation, reference)
                .await;
        }
        let mut part = FeedHealthPart {
            data_plane: cp.data_plane.clone(),
            source: source.to_owned(),
            incarnation,
            record: reference.header.clone(),
            org_count: reference.org_count,
            population_sha256: reference.orgs_sha256.clone(),
            part_index: None,
            part_sha256: None,
        };
        let position = (part.record.index, part.record.ordinal);
        let mut next = 0;
        let mut parts = self.cfg.store.stream_health_parts(reference).await;
        while let Some(population) = parts.next().await {
            let population = population?;
            if population.part_index < next {
                continue;
            }
            part.part_index = Some(population.part_index);
            part.part_sha256 = Some(population.orgs_sha256);
            if let Record::Health { orgs, .. } = &mut part.record.record {
                *orgs = population.orgs;
            }
            let response = cp
                .post(&self.http, "/dp/v1/feed/health")
                .json(&part)
                .timeout(Duration::from_secs(10))
                .send()
                .await?
                .error_for_status()?;
            let ack: FeedHealthPartAck = bounded_reply(response).await?;
            check_ack(source, incarnation, position, &ack.feed, ack.complete)?;
            anyhow::ensure!(
                ack.complete || ack.next_part > population.part_index,
                "Health custody made no progress"
            );
            next = ack.next_part;
        }
        // EOF is meaningful: the archive parser withheld the final part until
        // its header, complete immutable archive and population root validated.
        part.part_index = None;
        part.part_sha256 = None;
        if let Record::Health { orgs, .. } = &mut part.record.record {
            orgs.clear();
        }
        let response = cp
            .post(&self.http, "/dp/v1/feed/health")
            .json(&part)
            .timeout(Duration::from_secs(10))
            .send()
            .await?
            .error_for_status()?;
        let ack: FeedHealthPartAck = bounded_reply(response).await?;
        check_ack(source, incarnation, position, &ack.feed, ack.complete)?;
        anyhow::ensure!(
            ack.complete,
            "Health finalize did not acknowledge full custody"
        );
        Ok(())
    }

    async fn send_legacy_health(
        &self,
        cp: &ControlPlane,
        source: &str,
        inc: u64,
        reference: HealthArchiveRef,
    ) -> anyhow::Result<()> {
        let meta = reference.archive_meta()?.clone();
        let store = self.cfg.store.inner.clone();
        let mut prefix = serde_json::to_vec(&FeedBatch {
            data_plane: cp.data_plane.clone(),
            source: source.to_owned(),
            incarnation: inc,
            records: vec![],
        })?;
        anyhow::ensure!(prefix.ends_with(b"[]}"), "invalid feed envelope");
        prefix.truncate(prefix.len() - 3);
        let content_length = prefix.len() as u64 + meta.size + 1;
        let body = futures::stream::once(async { Ok::<Bytes, anyhow::Error>(prefix.into()) })
            .chain(futures::stream::try_unfold(
                (store, meta, 0u64),
                |(store, meta, offset)| async move {
                    if offset >= meta.size {
                        return Ok(None);
                    }
                    let end = (offset + (1 << 20)).min(meta.size);
                    let options = object_store::GetOptions {
                        range: Some(object_store::GetRange::Bounded(offset..end)),
                        if_match: meta.e_tag.clone(),
                        version: meta.version.clone(),
                        ..Default::default()
                    };
                    let bytes = store
                        .get_opts(&meta.location, options)
                        .await?
                        .bytes()
                        .await?;
                    anyhow::ensure!(
                        bytes.len() as u64 == end - offset,
                        "short immutable Health range"
                    );
                    Ok(Some((bytes, (store, meta, end))))
                },
            ))
            .chain(futures::stream::once(async {
                Ok(Bytes::from_static(b"}"))
            }));
        let response = cp
            .post_feed_archive(&self.http, content_length, reqwest::Body::wrap_stream(body))
            .send()
            .await?;
        anyhow::ensure!(
            response.status() != reqwest::StatusCode::PAYLOAD_TOO_LARGE,
            "legacy control plane rejects oversized Health; upgrade CP to feed.health_parts; original archive/source retained"
        );
        let ack: FeedAck = bounded_reply(response.error_for_status()?).await?;
        check_ack(
            source,
            inc,
            (reference.header.index, reference.header.ordinal),
            &ack,
            true,
        )
    }
}
fn check_ack(
    source: &str,
    inc: u64,
    position: (u64, u32),
    ack: &FeedAck,
    complete: bool,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        ack.source == source && ack.incarnation == inc,
        "Health acknowledgment identifies another source"
    );
    anyhow::ensure!(
        !complete || ack.stored_through >= position,
        "Health primary cursor not acknowledged"
    );
    Ok(())
}

async fn bounded_reply<T: serde::de::DeserializeOwned>(
    response: reqwest::Response,
) -> anyhow::Result<T> {
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.try_next().await? {
        anyhow::ensure!(
            bytes.len().saturating_add(chunk.len()) <= 65536,
            "Health acknowledgment exceeds byte limit"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(orgs: Vec<crate::dp::OrgHealth>) -> FeedRecord {
        serde_json::from_value(
            serde_json::json!({"index":7,"ordinal":9,"org_id":"","at_unix_ms":1,
            "type":"Health","sessions":1,"running_turns":0,"lag_ms":0,"orgs":orgs}),
        )
        .unwrap()
    }
    #[tokio::test]
    async fn upload_preserves_original_shape_across_part_boundaries() {
        let directory = tempfile::tempdir().unwrap();
        let store =
            crate::store::Store::open(&format!("file://{}", directory.path().display())).unwrap();
        let orgs = (0..HEALTH_PART_ORGS + 1)
            .map(|i| crate::dp::OrgHealth {
                org_id: format!("quoted-\\\"-{i}"),
                sessions: 1,
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let original = row(orgs.clone());
        let (head, count) = header(&original).unwrap();
        assert_eq!(count, orgs.len());
        let mut writer = ArchiveWriter::start(&store, "health.json", &head)
            .await
            .unwrap();
        for part in orgs.chunks(HEALTH_PART_ORGS) {
            writer.orgs(part.to_vec()).await.unwrap();
        }
        writer.finish().await.unwrap();
        let encoded = store
            .inner
            .get(&store.key("health.json"))
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
        let records: Vec<FeedRecord> = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(records, vec![original]);
    }
    #[tokio::test]
    async fn zero_population_uploads_and_wrong_source_ack_is_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let store =
            crate::store::Store::open(&format!("file://{}", directory.path().display())).unwrap();
        let original = row(vec![]);
        ArchiveWriter::start(&store, "empty.json", &original)
            .await
            .unwrap()
            .finish()
            .await
            .unwrap();
        let encoded = store
            .inner
            .get(&store.key("empty.json"))
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<Vec<FeedRecord>>(&encoded).unwrap(),
            vec![original]
        );
        let ack = FeedAck {
            source: "other".into(),
            incarnation: 1,
            stored_through: (100, 0),
            archive_now: false,
        };
        assert!(check_ack("shard-0", 1, (7, 9), &ack, true).is_err());
        let ack = FeedAck {
            source: "shard-0".into(),
            incarnation: 1,
            stored_through: (7, 8),
            archive_now: false,
        };
        assert!(check_ack("shard-0", 1, (7, 9), &ack, true).is_err());
    }
}
