//! Copy one bounded feed batch to checked immutable packs before admission.
use super::{BATCH_RECORDS, Entry, Manifest, row};
use crate::dp::{FeedEventCustody, FeedRecord, Record};
use crate::node::Node;
use crate::packs::{PACK_CAP, PackBuilder, PackId};
use crate::state::{Command, Response};
use std::sync::{Arc, LazyLock};

// A page may contain one valid jumbo event. Bound materialization/encoding
// across local shards, and keep the permit owned by uncancellable CPU work.
static PAGE_SLOTS: LazyLock<Arc<tokio::sync::Semaphore>> =
    LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(4)));

impl Node {
    /// The quorum seal wins a leader race. Lost HTTP replies and partial Acks
    /// reuse it, including when the retry's feed prefix has already shortened.
    pub(crate) async fn custody_prefix(
        &self,
        mut records: Vec<FeedRecord>,
        incarnation: u64,
    ) -> anyhow::Result<Vec<FeedRecord>> {
        let (acked, seal, enabled) = {
            let state = self.shared.state.read();
            anyhow::ensure!(
                state.incarnation.max(1) == incarnation,
                "feed incarnation changed before custody"
            );
            (
                state.feed.acked,
                state.feed.custody.clone(),
                state.active_protocol_version() >= 4,
            )
        };
        anyhow::ensure!(
            records.len() <= BATCH_RECORDS,
            "feed custody prefix exceeds record bound"
        );
        if records.is_empty()
            || !enabled
            || (seal.is_none()
                && !records.iter().any(|record| {
                    matches!(
                        &record.record,
                        Record::Events {
                            history_branch: Some(_),
                            ..
                        }
                    )
                }))
        {
            return Ok(records);
        }
        let seal = match seal {
            Some(seal) => seal,
            None => {
                let (Some(first), Some(last)) = (records.first(), records.last()) else {
                    anyhow::bail!("feed custody prefix is empty");
                };
                let start = (first.index, first.ordinal);
                let through = (last.index, last.ordinal);
                let digest = self.build_event_custody(&records, incarnation).await?;
                let (response, _) = self
                    .propose(Command::FeedCustodyReady {
                        incarnation,
                        expected_acked: acked,
                        start,
                        through,
                        manifest_sha256: digest,
                    })
                    .await?;
                anyhow::ensure!(
                    matches!(
                        response,
                        Response::Ok | Response::Duplicate | Response::Frozen
                    ),
                    "feed custody changed: {response:?}"
                );
                self.shared
                    .state
                    .read()
                    .feed
                    .custody
                    .clone()
                    .ok_or_else(|| anyhow::anyhow!("feed custody seal disappeared; retry"))?
            }
        };
        let manifest = self.cfg.store.event_manifest(&seal.manifest_sha256).await?;
        anyhow::ensure!(
            manifest.source == self.source() && manifest.incarnation == incarnation,
            "feed custody incarnation changed"
        );
        // The sealed winner can be shorter than this leader's candidate.
        // Reuse only the already bounded owned rows; never clone a later
        // giant Health population while reconstructing a partial-Ack retry.
        let acked = {
            let state = self.shared.state.read();
            anyhow::ensure!(
                state.incarnation.max(1) == incarnation,
                "feed incarnation changed after custody"
            );
            state.feed.acked
        };
        records.retain(|record| {
            (record.index, record.ordinal) > acked && (record.index, record.ordinal) <= seal.through
        });
        for record in &mut records {
            if let Record::Events {
                session_id,
                from,
                to,
                types,
                history_branch: Some(branch),
                custody,
            } = &mut record.record
            {
                anyhow::ensure!(
                    manifest
                        .entries
                        .iter()
                        .any(|entry| entry.index == record.index
                            && entry.ordinal == record.ordinal
                            && entry.org == record.org_id
                            && entry.session.to_string() == *session_id
                            && entry.branch == *branch
                            && entry.from == *from
                            && entry.to == *to
                            && entry.types == *types),
                    "feed seal does not bind this pointer"
                );
                *custody = Some(FeedEventCustody {
                    manifest_sha256: seal.manifest_sha256.clone(),
                });
            }
        }
        Ok(records)
    }

    async fn build_event_custody(
        &self,
        records: &[FeedRecord],
        incarnation: u64,
    ) -> anyhow::Result<String> {
        let mut manifest = Manifest {
            version: 1,
            source: self.source(),
            incarnation,
            entries: Vec::new(),
        };
        let mut pack = PackBuilder::new(PackId::new(self.cfg.shard, incarnation, self.cfg.node_id));
        for record in records {
            let Record::Events {
                session_id,
                from,
                to,
                types,
                history_branch: Some(branch),
                ..
            } = &record.record
            else {
                continue;
            }; // Legacy peers retain synchronous, pre-Ack semantics.
            let session = session_id.parse()?;
            anyhow::ensure!(*from >= 1 && to >= from, "invalid event feed range");
            let mut entry = Entry {
                index: record.index,
                ordinal: record.ordinal,
                org: record.org_id.clone(),
                session,
                branch: *branch,
                from: *from,
                to: *to,
                types: types.clone(),
                segments: Vec::new(),
                segment_index: None,
                max_public_row_bytes: 0,
            };
            let mut cursor = *from - 1;
            while cursor < *to {
                {
                    let state = self.shared.state.read();
                    let source = state
                        .sessions
                        .get(&session)
                        .ok_or_else(|| anyhow::anyhow!("feed source disappeared"))?;
                    anyhow::ensure!(
                        source.branch == *branch
                            && source.tenant.as_deref() == Some(record.org_id.as_str())
                            && state.incarnation.max(1) == incarnation,
                        "feed history identity changed"
                    );
                }
                let permit = PAGE_SLOTS.clone().acquire_owned().await?;
                let mut page = self
                    .shared
                    .read_events_page(session, cursor, *to, crate::dp::SESSION_EVENTS_MAX_BYTES)
                    .await
                    .ok_or_else(|| anyhow::anyhow!("feed history missing"))??;
                self.shared.resolved(session, &mut page.events).await?;
                let page_branch = *branch;
                let page_to = *to;
                let (next_pack, seg, next_cursor, max_row) =
                    tokio::task::spawn_blocking(move || {
                        let _permit = permit;
                        anyhow::ensure!(!page.events.is_empty(), "feed history gap");
                        let mut cursor = cursor;
                        let mut max_row = 0;
                        for event in &page.events {
                            anyhow::ensure!(
                                event.session_id == session && event.sequence == Some(cursor + 1),
                                "feed history gap"
                            );
                            cursor += 1;
                            let (public, _) = row(event.clone())?;
                            max_row = max_row.max(serde_json::to_vec(&public)?.len() as u64);
                        }
                        anyhow::ensure!(cursor <= page_to, "feed history exceeded pointer");
                        let mut pack = pack;
                        let seg = pack.add(&page.events, page_branch)?;
                        Ok::<_, anyhow::Error>((pack, seg, cursor, max_row))
                    })
                    .await??;
                pack = next_pack;
                cursor = next_cursor;
                entry.max_public_row_bytes = entry.max_public_row_bytes.max(max_row);
                entry.segments.push(seg);
                if entry.segments.len() == super::index::SEGMENTS_PER_INDEX {
                    if self.cfg.store.native_custody {
                        self.cfg.store.put_pack(pack).await?;
                        pack = PackBuilder::new(PackId::new(
                            self.cfg.shard,
                            incarnation,
                            self.cfg.node_id,
                        ));
                    }
                    entry.segment_index = Some(
                        self.cfg
                            .store
                            .put_event_index(
                                entry.segment_index.take(),
                                std::mem::take(&mut entry.segments),
                            )
                            .await?,
                    );
                }
                if pack.len() >= PACK_CAP {
                    self.cfg.store.put_pack(pack).await?;
                    pack = PackBuilder::new(PackId::new(
                        self.cfg.shard,
                        incarnation,
                        self.cfg.node_id,
                    ));
                }
            }
            if !self.cfg.store.native_custody && !entry.segments.is_empty() {
                entry.segment_index = Some(
                    self.cfg
                        .store
                        .put_event_index(
                            entry.segment_index.take(),
                            std::mem::take(&mut entry.segments),
                        )
                        .await?,
                );
            }
            manifest.entries.push(entry);
            // Owned bounded root is encoded/checked once, offworker, at publication.
            // The selected wire prefix and fixed metadata fields bound construction.
        }
        self.cfg.store.put_pack(pack).await?;
        if self.cfg.store.native_custody {
            // Keep coalescing small records into the same pack. Only their
            // bounded final index descriptors wait until that pack is durable;
            // complete 128-reference pages publish incrementally above.
            for entry in &mut manifest.entries {
                if !entry.segments.is_empty() {
                    entry.segment_index = Some(
                        self.cfg
                            .store
                            .put_event_index(
                                entry.segment_index.take(),
                                std::mem::take(&mut entry.segments),
                            )
                            .await?,
                    );
                }
            }
        }
        self.cfg.store.put_event_manifest(manifest).await
    }
}
