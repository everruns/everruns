#![allow(clippy::unwrap_used)]
use super::*;
use crate::dp::{FeedRecord, Record};
use crate::prompt_packs::Locator;

const WRITE: Options = Options {
    dry_run: false,
    delete_originals: false,
};
const DELETE: Options = Options {
    dry_run: false,
    delete_originals: true,
};
const DRY: Options = Options {
    dry_run: true,
    delete_originals: false,
};

async fn count(store: &Store, part: &str) -> usize {
    let names = store.names().await;
    names.iter().filter(|name| name.contains(part)).count()
}

/// Store `texts` as prompt parts of their own, as before packs.
async fn single_parts(store: &Store, session: SessionId, texts: &[String]) -> Vec<Digest> {
    let mut out = Vec::new();
    for text in texts {
        let bytes = serde_json::to_vec(text).unwrap();
        let digest = digest_of(&bytes);
        store
            .put(store.prompt_part_key(session, &digest), bytes)
            .await
            .unwrap();
        out.push(digest);
    }
    out
}

async fn readable(store: &Store, session: SessionId, digests: &[Digest]) -> usize {
    let wanted: Vec<_> = digests
        .iter()
        .map(|digest| Locator {
            digest: *digest,
            place: None,
        })
        .collect();
    store.prompt_parts(session, &wanted).await.len()
}

#[tokio::test]
async fn old_prompt_parts_join_and_stay_readable_with_and_without_their_originals() {
    let store = Store::open("memory://").unwrap();
    let (a, b) = (SessionId::new(), SessionId::new());
    // Three packs by size for `a`, one for `b`.
    let big: Vec<String> = (0..20)
        .map(|n| format!("{n}{}", "x".repeat(1 << 20)))
        .collect();
    let of_a = single_parts(&store, a, &big).await;
    let of_b = single_parts(&store, b, &["one".into(), "two".into()]).await;

    let dry = prompts(&store, DRY).await.unwrap();
    assert_eq!((dry.objects, dry.written), (22, 4));
    assert_eq!(
        count(&store, "/prompt-sorted/").await,
        0,
        "a dry run writes nothing"
    );

    let done = prompts(&store, WRITE).await.unwrap();
    assert_eq!((done.objects, done.written, done.deleted), (22, 4, 0));
    assert_eq!(count(&store, "/prompt/").await, 22, "originals stay");

    // Again: nothing left to write. New single parts join later.
    assert_eq!(prompts(&store, WRITE).await.unwrap().written, 0);
    let late = single_parts(&store, b, &["three".into()]).await;
    assert_eq!(prompts(&store, WRITE).await.unwrap().written, 1);

    let deleted = prompts(&store, DELETE).await.unwrap();
    assert_eq!((deleted.written, deleted.deleted), (0, 23));
    assert_eq!(count(&store, "/prompt/").await, 0);
    assert_eq!(readable(&store, a, &of_a).await, 20);
    assert_eq!(readable(&store, b, &of_b).await, 2);
    assert_eq!(readable(&store, b, &late).await, 1);
    assert_eq!(
        readable(&store, a, &of_b).await,
        0,
        "only its own session's"
    );
}

#[tokio::test]
async fn a_damaged_part_or_pack_never_costs_an_original() {
    let store = Store::open("memory://").unwrap();
    let session = SessionId::new();
    single_parts(&store, session, &["good".into()]).await;
    let bad = store.prompt_part_key(session, &[7; 32]);
    store.put(bad.clone(), b"not it".to_vec()).await.unwrap();
    let done = prompts(&store, DELETE).await.unwrap();
    assert_eq!((done.kept, done.deleted), (1, 1));
    assert!(store.get(bad.clone()).await.is_ok());

    // A pack that lost its bytes stops the run before anything is deleted.
    let store = Store::open("memory://").unwrap();
    single_parts(&store, session, &["good".into()]).await;
    prompts(&store, WRITE).await.unwrap();
    let pack = store.sorted_prompts(session).await.unwrap().remove(0);
    let mut bytes = store.get(pack.key.clone()).await.unwrap().to_vec();
    bytes[1] ^= 1;
    store.put(pack.key.clone(), bytes).await.unwrap();
    assert!(prompts(&store, DELETE).await.is_err());
    assert_eq!(count(&store, "/prompt/").await, 1);
}

fn record(index: u64, detail: usize) -> FeedRecord {
    FeedRecord {
        index,
        ordinal: 0,
        org_id: "org".into(),
        at_unix_ms: index as i64,
        labels: Default::default(),
        record: Record::OrgEvent {
            kind: "test".into(),
            detail: "d".repeat(detail),
        },
    }
}

async fn all_records(store: &Store) -> Vec<u64> {
    let mut out = Vec::new();
    let mut after = None;
    loop {
        let page = store.feed_page("shard-0", 1, after, 256).await.unwrap();
        let Some(last) = page.last() else {
            return out;
        };
        after = Some(last.position());
        out.extend(page.iter().map(|item| item.position().0));
    }
}

#[tokio::test]
async fn old_feed_archives_join_and_replay_the_same_records() {
    let store = Store::open("memory://").unwrap();
    let mut expected = Vec::new();
    let mut put = |range: std::ops::Range<u64>, detail: usize| {
        let records: Vec<_> = range.map(|index| record(index, detail)).collect();
        expected.extend(records.iter().map(|r| r.index));
        let store = store.clone();
        async move { store.put_feed("shard-0", 1, &records).await.unwrap() }
    };
    for n in 0..300 {
        put(n * 2..n * 2 + 2, 10).await;
    }
    // A large archive stays as it is and parts the small ones around it.
    put(600..601, 300 << 10).await;
    put(601..603, 10).await;
    put(603..605, 10).await;
    // A batch sent again with more behind it covers its first try.
    put(605..606, 10).await;
    put(605..607, 10).await;
    expected.sort_unstable();
    expected.dedup();

    assert_eq!(all_records(&store).await, expected);
    let dry = feed(&store, DRY).await.unwrap();
    assert_eq!((dry.objects, dry.written), (304, 2));
    assert_eq!(count(&store, "feed/").await, 305);

    let done = feed(&store, WRITE).await.unwrap();
    assert_eq!((done.objects, done.written, done.deleted), (304, 2, 0));
    // Originals and joined ones are read together without repeating a row.
    assert_eq!(all_records(&store).await, expected);
    assert_eq!(feed(&store, WRITE).await.unwrap().written, 0, "done once");

    let deleted = feed(&store, DELETE).await.unwrap();
    assert_eq!(
        (deleted.written, deleted.deleted, deleted.kept),
        (0, 304, 0)
    );
    assert_eq!(count(&store, "feed/").await, 3);
    assert_eq!(all_records(&store).await, expected);

    // The shard goes on writing; a later run joins the new tail.
    store
        .put_feed("shard-0", 1, &[record(607, 10)])
        .await
        .unwrap();
    let tail = feed(&store, DELETE).await.unwrap();
    assert_eq!((tail.written, tail.deleted), (1, 2));
    expected.push(607);
    assert_eq!(all_records(&store).await, expected);
}

#[tokio::test]
async fn a_joined_archive_never_holds_more_records_than_its_reader_takes() {
    let store = Store::open("memory://").unwrap();
    for n in 0..50 {
        let records: Vec<_> = (n * 100..n * 100 + 100).map(|i| record(i, 0)).collect();
        store.put_feed("shard-0", 1, &records).await.unwrap();
    }
    feed(&store, DELETE).await.unwrap();
    assert!(count(&store, "feed/").await <= 3);
    assert_eq!(all_records(&store).await, (0..5000).collect::<Vec<_>>());
}

#[tokio::test]
async fn an_archive_that_disagrees_with_the_one_around_it_is_kept() {
    let store = Store::open("memory://").unwrap();
    store
        .put_feed("shard-0", 1, &[record(1, 5), record(2, 5)])
        .await
        .unwrap();
    store.put_feed("shard-0", 1, &[record(1, 6)]).await.unwrap();
    let done = feed(&store, DELETE).await.unwrap();
    assert_eq!((done.kept, done.deleted), (1, 0));
    assert_eq!(count(&store, "feed/").await, 2);
}
