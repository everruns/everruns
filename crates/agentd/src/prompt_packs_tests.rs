#![allow(clippy::unwrap_used)]
use super::*;

fn part(text: &str) -> RequestPartBytes {
    let bytes = serde_json::to_vec(text).unwrap();
    RequestPartBytes {
        digest: hex::encode(digest_of(&bytes)),
        bytes,
    }
}

fn wanted(parts: &[RequestPartBytes]) -> Vec<Locator> {
    parts
        .iter()
        .map(|p| Locator::parse(&p.digest).unwrap())
        .collect()
}

#[test]
fn a_pack_carries_its_own_index() {
    let mut pack = Builder::default();
    pack.add([1; 32], b"one").unwrap();
    pack.add([2; 32], b"three").unwrap();
    let (bytes, entries) = pack.finish().unwrap();
    assert_eq!(index(&bytes).unwrap(), entries);
    // The tail alone is enough.
    let tail = &bytes[8..];
    assert_eq!(index(tail).unwrap(), entries);
    let second = entries[1];
    assert_eq!(
        &bytes[second.offset as usize..][..second.len as usize],
        b"three"
    );

    assert!(index(&tail[1..]).is_err(), "cut short");
    assert!(index(b"{}").is_err());
    let mut lies = bytes.clone();
    let count = lies.len() - TAIL;
    lies[count..count + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(index(&lies).is_err(), "a count larger than the file");
}

#[test]
fn a_locator_names_a_place_or_falls_back_to_the_digest() {
    let digest = "ab".repeat(32);
    let bare = Locator::parse(&digest).unwrap();
    assert_eq!(bare.place, None);
    let placed = Locator::parse(&format!("{digest}@00000000000000ff.12.34")).unwrap();
    let place = placed.place.unwrap();
    assert_eq!((place.pack, place.offset, place.len), (255, 12, 34));
    assert_eq!(place.at(), "00000000000000ff.12");
    for bad in [
        "ff.12.34",
        "00000000000000ff.12",
        "00000000000000ff.12.34.5",
        "00000000000000ff.4294967295.1",
        "../../../../secret.1.1",
    ] {
        let read = Locator::parse(&format!("{digest}@{bad}")).unwrap();
        assert_eq!(read.place, None, "{bad}");
    }
    assert!(Locator::parse("../other").is_none());
}

#[test]
fn near_parts_are_read_together_and_far_ones_apart() {
    let entry = |offset, len| Entry {
        digest: [0; 32],
        offset,
        len,
    };
    let far = 10 + JOIN_GAP + 1;
    let got = runs(vec![entry(far, 5), entry(4, 6), entry(0, 4)]);
    let ranges: Vec<_> = got
        .iter()
        .map(|(a, b, held)| (*a, *b, held.len()))
        .collect();
    assert_eq!(ranges, vec![(0, 10, 2), (far, far + 5, 1)]);
}

/// A part is found wherever it was stored, and a wrong place never returns
/// another part's bytes.
#[tokio::test]
async fn parts_are_found_in_every_layout() {
    let store = Store::open("memory://").unwrap();
    let session = SessionId::new();
    let packed = [part("packed one"), part("packed two")];
    let mut sorted = [part("sorted one"), part("sorted two"), part("sorted three")];
    sorted.sort_by(|a, b| a.digest.cmp(&b.digest));
    let single = part("single");

    let places = store.put_prompt_pack(session, &packed).await.unwrap();
    let mut pack = Builder::default();
    for part in &sorted {
        pack.add(parse_digest(&part.digest).unwrap(), &part.bytes)
            .unwrap();
    }
    store.put_sorted_prompts(session, pack).await.unwrap();
    let digest = parse_digest(&single.digest).unwrap();
    store
        .put(
            store.prompt_part_key(session, &digest),
            single.bytes.clone(),
        )
        .await
        .unwrap();

    let mut ask = wanted(&sorted);
    ask.extend(wanted(std::slice::from_ref(&single)));
    ask.extend(packed.iter().map(|p| {
        let digest = parse_digest(&p.digest).unwrap();
        Locator {
            digest,
            place: Some(places[&digest]),
        }
    }));
    ask.push(Locator::parse(&part("never stored").digest).unwrap());
    let found = store.prompt_parts(session, &ask).await;
    assert_eq!(found.len(), 6);
    for part in packed.iter().chain(&sorted).chain([&single]) {
        assert_eq!(found[&parse_digest(&part.digest).unwrap()], part.bytes);
    }

    // The first part's digest at the second's place: checked, not served.
    let wrong = Locator {
        digest: parse_digest(&packed[0].digest).unwrap(),
        place: Some(places[&parse_digest(&packed[1].digest).unwrap()]),
    };
    assert!(store.prompt_parts(session, &[wrong]).await.is_empty());
}

#[tokio::test]
async fn a_sorted_pack_must_be_in_order() {
    let store = Store::open("memory://").unwrap();
    let mut pack = Builder::default();
    pack.add([2; 32], b"b").unwrap();
    pack.add([1; 32], b"a").unwrap();
    assert!(
        store
            .put_sorted_prompts(SessionId::new(), pack)
            .await
            .is_err()
    );
}
