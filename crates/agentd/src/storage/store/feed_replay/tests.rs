#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use futures::StreamExt;
use futures::stream::BoxStream;
use object_store::*;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug)]
struct Unordered {
    inner: Arc<dyn ObjectStore>,
    largest_range: AtomicU64,
    reads: AtomicU64,
    listings: AtomicU64,
    listed_rows: Arc<AtomicU64>,
    /// List in key order, as S3 does, counting only rows actually pulled.
    ordered: bool,
}
impl std::fmt::Display for Unordered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("unordered feed test store")
    }
}
#[async_trait::async_trait]
impl ObjectStore for Unordered {
    async fn put_opts(
        &self,
        path: &Path,
        bytes: PutPayload,
        options: PutOptions,
    ) -> object_store::Result<PutResult> {
        self.inner.put_opts(path, bytes, options).await
    }
    async fn put_multipart_opts(
        &self,
        path: &Path,
        options: PutMultipartOptions,
    ) -> object_store::Result<Box<dyn MultipartUpload>> {
        self.inner.put_multipart_opts(path, options).await
    }
    async fn get_opts(&self, path: &Path, options: GetOptions) -> object_store::Result<GetResult> {
        if options.head {
            return self.inner.get_opts(path, options).await;
        }
        let Some(GetRange::Bounded(range)) = &options.range else {
            panic!("archive replay fetched an entire object");
        };
        self.largest_range
            .fetch_max(range.end - range.start, Ordering::Relaxed);
        self.reads.fetch_add(1, Ordering::Relaxed);
        self.inner.get_opts(path, options).await
    }
    async fn get_ranges(
        &self,
        path: &Path,
        ranges: &[Range<u64>],
    ) -> object_store::Result<Vec<bytes::Bytes>> {
        self.inner.get_ranges(path, ranges).await
    }
    fn delete_stream(
        &self,
        locations: BoxStream<'static, object_store::Result<Path>>,
    ) -> BoxStream<'static, object_store::Result<Path>> {
        self.inner.delete_stream(locations)
    }
    fn list(&self, prefix: Option<&Path>) -> BoxStream<'static, object_store::Result<ObjectMeta>> {
        self.listings.fetch_add(1, Ordering::Relaxed);
        let stream = self.inner.list(prefix);
        let counted = self.listed_rows.clone();
        if self.ordered {
            return stream
                .inspect(move |_| {
                    counted.fetch_add(1, Ordering::Relaxed);
                })
                .boxed();
        }
        // Test-only reversal proves callers cannot truncate an unordered list.
        futures::stream::once(async move {
            let mut rows = stream.try_collect::<Vec<_>>().await?;
            counted.fetch_add(rows.len() as u64, Ordering::Relaxed);
            rows.reverse();
            Ok::<_, object_store::Error>(futures::stream::iter(rows.into_iter().map(Ok)))
        })
        .try_flatten()
        .boxed()
    }
    fn list_with_offset(
        &self,
        prefix: Option<&Path>,
        offset: &Path,
    ) -> BoxStream<'static, object_store::Result<ObjectMeta>> {
        // Like a real object store: only names after `offset` are listed.
        let stream = self.inner.list_with_offset(prefix, offset);
        let counted = self.listed_rows.clone();
        if self.ordered {
            return stream
                .inspect(move |_| {
                    counted.fetch_add(1, Ordering::Relaxed);
                })
                .boxed();
        }
        futures::stream::once(async move {
            let mut rows = stream.try_collect::<Vec<_>>().await?;
            counted.fetch_add(rows.len() as u64, Ordering::Relaxed);
            rows.reverse();
            Ok::<_, object_store::Error>(futures::stream::iter(rows.into_iter().map(Ok)))
        })
        .try_flatten()
        .boxed()
    }
    async fn list_with_delimiter(&self, prefix: Option<&Path>) -> object_store::Result<ListResult> {
        self.inner.list_with_delimiter(prefix).await
    }
    async fn copy_opts(
        &self,
        from: &Path,
        to: &Path,
        options: CopyOptions,
    ) -> object_store::Result<()> {
        self.inner.copy_opts(from, to, options).await
    }
}
fn store() -> (Store, Arc<Unordered>) {
    store_listing(false)
}
fn store_listing(ordered: bool) -> (Store, Arc<Unordered>) {
    let inner = Arc::new(Unordered {
        inner: Arc::new(object_store::memory::InMemory::new()),
        largest_range: AtomicU64::new(0),
        reads: AtomicU64::new(0),
        listings: AtomicU64::new(0),
        listed_rows: Arc::new(AtomicU64::new(0)),
        ordered,
    });
    (
        Store {
            inner: inner.clone(),
            prefix: Path::from(""),
            cache: None,
            sorted_listing: ordered,
            archive_encoding: Default::default(),
            native_custody: false,
            #[cfg(unix)]
            native_profile: None,
            local_archives: None,
        },
        inner,
    )
}
fn row(index: u64, ordinal: u32, bytes: usize) -> FeedRecord {
    FeedRecord {
        index,
        ordinal,
        org_id: "org".into(),
        at_unix_ms: index as i64,
        labels: Default::default(),
        record: crate::dp::Record::OrgEvent {
            kind: "proof".into(),
            detail: "x".repeat(bytes),
        },
    }
}
fn ordinary(items: Vec<FeedItem>) -> Vec<FeedRecord> {
    items
        .into_iter()
        .map(|item| match item {
            FeedItem::Record(record) => record,
            FeedItem::Health(_) => panic!("unexpected health reference"),
        })
        .collect()
}

#[tokio::test]
async fn unordered_sparse_overlaps_page_by_full_position_without_gaps_or_duplicates() {
    let (store, _) = store();
    let records = [
        row(1, 0, 0),
        row(5, 0, 0),
        row(5, 7, 0),
        row(90, 0, 0),
        row(10_000, 0, 0),
    ];
    store
        .put_feed("shard", 1, &[records[0].clone(), records[4].clone()])
        .await
        .unwrap();
    store.put_feed("shard", 1, &records[..4]).await.unwrap();
    store.put_feed("shard", 1, &records[1..]).await.unwrap();
    let next = store.feed_page("shard", 1, Some((1, 0)), 1).await.unwrap();
    assert_eq!(next[0].position(), (5, 0));
    let mut found = Vec::new();
    let mut after = None;
    loop {
        let page = store.feed_page("shard", 1, after, 2).await.unwrap();
        if page.is_empty() {
            break;
        }
        assert!(page.len() <= 2);
        after = page.last().map(FeedItem::position);
        found.extend(ordinary(page));
    }
    assert_eq!(found, records);
    // Replaying the same cursor after a lost consumer response is identical.
    assert_eq!(
        ordinary(store.feed_page("shard", 1, Some((5, 0)), 2).await.unwrap()),
        records[2..4]
    );
}
#[tokio::test]
async fn legacy_large_archive_reads_fixed_ranges_and_retains_only_a_byte_bounded_prefix() {
    let (store, spy) = store();
    let records: Vec<_> = (1..=10)
        .map(|index| row(index, 0, PAGE_BYTES * 6 / 10))
        .collect();
    store.put_feed("legacy", 1, &records).await.unwrap();
    let first = store
        .feed_page("legacy", 1, None, PAGE_RECORDS)
        .await
        .unwrap();
    assert_eq!(ordinary(first), records[..1]);
    let second = store
        .feed_page("legacy", 1, Some((1, 0)), PAGE_RECORDS)
        .await
        .unwrap();
    assert_eq!(ordinary(second), records[1..2]);
    assert!(spy.reads.load(Ordering::Relaxed) > 4);
    assert!(spy.largest_range.load(Ordering::Relaxed) <= RANGE_BYTES);
}
#[tokio::test]
async fn conflicting_overlap_bad_bounds_and_oversize_single_rows_are_explicit_errors() {
    let (store, _) = store();
    store
        .put_feed("conflict", 1, &[row(1, 0, 1), row(2, 0, 1)])
        .await
        .unwrap();
    store
        .put_feed("conflict", 1, &[row(1, 0, 2)])
        .await
        .unwrap();
    assert!(
        store
            .feed_page("conflict", 1, None, 2)
            .await
            .unwrap_err()
            .to_string()
            .contains("disagree")
    );
    let key = store
        .key("feed/bounds/1/00000000000000000001-0000000000-00000000000000000002-0000000000.json");
    store
        .inner
        .put(
            &key,
            PutPayload::from(serde_json::to_vec(&[row(2, 0, 1)]).unwrap()),
        )
        .await
        .unwrap();
    assert!(store.feed_page("bounds", 1, None, 2).await.is_err());
    store
        .put_feed("large", 1, &[row(1, 0, RECORD_BYTES + 1)])
        .await
        .unwrap();
    assert!(
        store
            .feed_page("large", 1, None, 1)
            .await
            .unwrap_err()
            .to_string()
            .contains("byte limit")
    );
}
#[tokio::test]
async fn a_caught_up_reader_lists_only_the_archive_tail() {
    // Production, 2026-12-18: a shard's archive held hundreds of thousands
    // of objects, and every stream poll listed all of them (and every older
    // incarnation's), so the control plane's reader never got a page.
    let (store, inner) = store();
    store.put_feed("shard", 1, &[row(1, 0, 0)]).await.unwrap();
    for batch in 0..2_000u64 {
        let first = 1_000 + batch * 10;
        store
            .put_feed("shard", 2, &[row(first, 0, 0), row(first + 5, 0, 0)])
            .await
            .unwrap();
    }
    let last = 1_000 + 1_999 * 10 + 5;
    inner.listed_rows.store(0, Ordering::Relaxed);
    let listings = inner.listings.load(Ordering::Relaxed);
    // Caught up: nothing after the last record, and no next incarnation.
    assert!(
        store
            .feed_page("shard", 2, Some((last, 0)), 1)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store.next_feed_incarnation("shard", Some(2)).await.unwrap(),
        None
    );
    let listed = inner.listed_rows.load(Ordering::Relaxed);
    assert!(listed < 50, "a caught-up poll listed {listed} archives");
    // Mid-archive, inside a batch: the rest of that batch, then the next.
    let page = store
        .feed_page("shard", 2, Some((15_000, 0)), 3)
        .await
        .unwrap();
    assert_eq!(page[0].position(), (15_005, 0));
    let page = store
        .feed_page("shard", 2, Some((15_005, 0)), 3)
        .await
        .unwrap();
    assert_eq!(page[0].position(), (15_010, 0));
    assert_eq!(
        inner.listings.load(Ordering::Relaxed),
        listings,
        "no full listing"
    );
    // A position far behind still reads from where it is.
    let page = store
        .feed_page("shard", 2, Some((1_000, 0)), 1)
        .await
        .unwrap();
    assert_eq!(page[0].position(), (1_005, 0));
}
#[tokio::test]
async fn a_reader_far_behind_lists_one_page_ahead_on_a_sorted_store() {
    // Production, 2026-12-18 (second half): the control plane's reader fell
    // seven hours behind, and every poll listed every archive after its
    // cursor, then read a page's archives one by one: 112 s per page.
    let (sorted, sorted_inner) = store_listing(true);
    let (unordered, _) = store();
    for batch in 0..3_000u64 {
        // One small archive per delivery, some overlapping their neighbour.
        let first = 1_000 + batch * 3;
        let rows = [row(first, 0, 0), row(first + 1, 0, 0), row(first + 3, 0, 0)];
        for store in [&sorted, &unordered] {
            store.put_feed("shard", 2, &rows).await.unwrap();
        }
    }
    for after in [None, Some((1_000, 0)), Some((4_000, 0)), Some((9_995, 0))] {
        sorted_inner.listed_rows.store(0, Ordering::Relaxed);
        let page = sorted
            .feed_page("shard", 2, after, PAGE_RECORDS)
            .await
            .unwrap();
        let listed = sorted_inner.listed_rows.load(Ordering::Relaxed);
        assert!(
            listed <= FEED_WINDOW + PAGE_RECORDS as u64 + 2,
            "a poll from {after:?} listed {listed} archives"
        );
        // The early stop never changes a page: same rows as a full listing.
        let full = unordered
            .feed_page("shard", 2, after, PAGE_RECORDS)
            .await
            .unwrap();
        let positions = |rows: &[FeedItem]| rows.iter().map(FeedItem::position).collect::<Vec<_>>();
        assert_eq!(positions(&page), positions(&full), "from {after:?}");
        assert!(!page.is_empty());
    }
}
#[tokio::test]
async fn incarnations_are_found_without_relying_on_listing_order() {
    let (store, _) = store();
    for inc in [10, 1, 3] {
        store.put_feed("shard", inc, &[row(1, 0, 0)]).await.unwrap();
    }
    assert_eq!(
        store.next_feed_incarnation("shard", None).await.unwrap(),
        Some(1)
    );
    assert_eq!(
        store.next_feed_incarnation("shard", Some(1)).await.unwrap(),
        Some(3)
    );
    assert_eq!(
        store.next_feed_incarnation("shard", Some(3)).await.unwrap(),
        Some(10)
    );
    assert_eq!(
        store
            .next_feed_incarnation("shard", Some(10))
            .await
            .unwrap(),
        None
    );
}

pub(crate) fn health_row(org_count: usize) -> FeedRecord {
    let orgs: Vec<_> = (0..org_count)
        .map(|index| crate::dp::OrgHealth {
            org_id: format!("org-{index:06}-{}", "x".repeat(100)),
            sessions: index as u32,
            running_turns: 1,
            queued: 2,
            agents_working: 3,
        })
        .collect();
    serde_json::from_value(serde_json::json!({ "index": 100, "ordinal": 9, "org_id": "", "at_unix_ms": 1000, "type": "Health", "sessions": org_count, "running_turns": 0, "lag_ms": 0, "orgs": orgs })).unwrap()
}

#[tokio::test]
async fn large_health_population_retains_one_position_and_streams_verified_bounded_parts() {
    use crate::dp::{HealthOrgDigest, HealthPartsDigest};
    let (store, spy) = store();
    let original = health_row(25_000);
    assert!(crate::payload::encoded_len(&original) > RECORD_BYTES);
    store
        .put_feed("shard-0", 1, std::slice::from_ref(&original))
        .await
        .unwrap();
    let mut page = store
        .feed_page("shard-0", 1, None, PAGE_RECORDS)
        .await
        .unwrap();
    assert_eq!(page.len(), 1);
    let FeedItem::Health(reference) = page.remove(0) else {
        panic!("expected large Health reference");
    };
    assert_eq!(reference.org_count, 25_000);
    assert_eq!((reference.header.index, reference.header.ordinal), (100, 9));
    let root = reference.orgs_sha256.clone();
    let mut stream = store.stream_health_parts(reference).await;
    let mut count = 0;
    let mut index = 0;
    let mut parts = HealthPartsDigest::new();
    let mut final_seen = false;
    while let Some(part) = stream.next().await {
        let part = part.unwrap();
        assert!(!final_seen);
        assert_eq!(part.part_index, index);
        assert!(!part.orgs.is_empty() && part.orgs.len() <= crate::dp::HEALTH_PART_ORGS);
        let mut digest = HealthOrgDigest::new();
        for org in &part.orgs {
            assert_eq!(org.sessions, count);
            count += 1;
            digest.push(org);
        }
        let digest = digest.finish_bytes();
        assert_eq!(hex::encode(digest), part.orgs_sha256);
        parts.push(index, part.orgs.len() as u64, digest);
        index += 1;
        final_seen = part.final_part;
    }
    assert!(final_seen);
    assert_eq!(count, 25_000);
    assert_eq!(root, parts.finish());
    assert!(spy.largest_range.load(Ordering::Relaxed) <= RANGE_BYTES);
    assert!(
        store
            .feed_page("shard-0", 1, Some((100, 9)), 1)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn small_health_is_unchanged_and_large_reordered_json_remains_streamable() {
    let (store, _) = store();
    let small = health_row(10);
    store
        .put_feed("small", 1, std::slice::from_ref(&small))
        .await
        .unwrap();
    assert_eq!(
        ordinary(store.feed_page("small", 1, None, 1).await.unwrap()),
        vec![small]
    );
    let large = health_row(25_000);
    // Put orgs before type AND index explicitly: no producer field-order assumption.
    let mut value = serde_json::to_value(large).unwrap();
    let orgs = value.as_object_mut().unwrap().remove("orgs").unwrap();
    let rest = serde_json::to_vec(&value).unwrap();
    let mut json = br#"[{"orgs":"#.to_vec();
    json.extend(serde_json::to_vec(&orgs).unwrap());
    json.push(b',');
    json.extend_from_slice(&rest[1..]);
    json.push(b']');
    let key = store.key(
        "feed/reordered/1/00000000000000000100-0000000009-00000000000000000100-0000000009.json",
    );
    store.inner.put(&key, PutPayload::from(json)).await.unwrap();
    let mut page = store.feed_page("reordered", 1, None, 1).await.unwrap();
    let FeedItem::Health(reference) = page.remove(0) else {
        panic!("expected Health reference");
    };
    let mut stream = store.stream_health_parts(reference).await;
    let mut count = 0;
    while let Some(part) = stream.next().await {
        count += part.unwrap().orgs.len();
    }
    assert_eq!(count, 25_000);
}

#[tokio::test]
async fn unknown_record_orgs_before_type_keeps_additive_reader_behavior() {
    let (store, _) = store();
    let raw = format!(
        r#"[{{"orgs":["{}"],"index":1,"ordinal":0,"org_id":"","at_unix_ms":1,"type":"FutureRecord"}}]"#,
        "x".repeat(10_000)
    );
    let key = store
        .key("feed/future/1/00000000000000000001-0000000000-00000000000000000001-0000000000.json");
    store.inner.put(&key, PutPayload::from(raw)).await.unwrap();
    let rows = ordinary(store.feed_page("future", 1, None, 1).await.unwrap());
    assert!(matches!(rows[0].record, crate::dp::Record::Unknown));
}

#[tokio::test]
async fn exact_health_lookup_uses_head_without_listing_and_verifies_population() {
    let (store, spy) = store();
    for count in [10, 25_000] {
        let original = health_row(count);
        store
            .put_feed("shard-0", 1, std::slice::from_ref(&original))
            .await
            .unwrap();
        let reference = store
            .health_archive_reference("shard-0", 1, (100, 9))
            .await
            .unwrap();
        assert_eq!(reference.org_count, count as u64);
        assert_eq!(reference.archive_meta().unwrap().location,
            store.key("feed/shard-0/1/00000000000000000100-0000000009-00000000000000000100-0000000009.json"));
        let mut population = Vec::new();
        let mut parts = store.stream_health_parts(reference).await;
        while let Some(part) = parts.next().await {
            population.extend(part.unwrap().orgs);
        }
        let crate::dp::Record::Health { orgs, .. } = original.record else {
            panic!()
        };
        assert_eq!(population, orgs);
    }
    assert_eq!(spy.listings.load(Ordering::Relaxed), 0);
    assert!(spy.largest_range.load(Ordering::Relaxed) <= RANGE_BYTES);
    assert!(
        store
            .health_archive_reference("../other", 1, (100, 9))
            .await
            .is_err()
    );
    assert!(
        store
            .health_archive_reference("shard-0", 1, (101, 9))
            .await
            .is_err()
    );
    store
        .put_feed("shard-0", 2, &[row(100, 9, 0)])
        .await
        .unwrap();
    assert!(
        store
            .health_archive_reference("shard-0", 2, (100, 9))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn unchanged_array_transport_refuses_multi_record_health_archive() {
    let (store, _) = store();
    let health = health_row(25_000);
    store
        .put_feed("shard-0", 1, &[row(1, 0, 0), health])
        .await
        .unwrap();
    let page = store
        .feed_page("shard-0", 1, None, PAGE_RECORDS)
        .await
        .unwrap();
    let reference = page
        .into_iter()
        .find_map(|item| match item {
            FeedItem::Health(reference) => Some(reference),
            FeedItem::Record(_) => None,
        })
        .unwrap();
    assert!(reference.archive_meta().is_err());
}
