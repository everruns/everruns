/// A bounded cache of immutable objects, least recently used out first.
///
/// Decision (design.md, "Executors"): affinity alone doesn't keep a session
/// warm, because Engine rebuilds its stored view per epoch; an executor
/// keeps the history segments and workspace blobs it read across
/// activations. Every cached key names immutable content (a segment's
/// range, a blob's hash), so nothing is ever invalidated.
pub struct ByteCache {
    capacity: usize,
    inner: parking_lot::Mutex<CacheInner>,
    pub hits: std::sync::atomic::AtomicU64,
    pub misses: std::sync::atomic::AtomicU64,
}

#[derive(Default)]
struct CacheInner {
    map: std::collections::HashMap<String, (bytes::Bytes, u64)>,
    order: std::collections::BTreeMap<u64, String>,
    tick: u64,
    size: usize,
}

impl ByteCache {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            inner: Default::default(),
            hits: Default::default(),
            misses: Default::default(),
        }
    }

    pub(super) fn get(&self, key: &str) -> Option<bytes::Bytes> {
        use std::sync::atomic::Ordering::Relaxed;
        let mut inner = self.inner.lock();
        inner.tick += 1;
        let tick = inner.tick;
        let found = inner.map.get_mut(key).map(|(bytes, at)| {
            let old = std::mem::replace(at, tick);
            (bytes.clone(), old)
        });
        match found {
            Some((bytes, old)) => {
                inner.order.remove(&old);
                inner.order.insert(tick, key.to_string());
                self.hits.fetch_add(1, Relaxed);
                Some(bytes)
            }
            None => {
                self.misses.fetch_add(1, Relaxed);
                None
            }
        }
    }

    pub(super) fn put(&self, key: &str, bytes: bytes::Bytes) {
        if bytes.len() > self.capacity / 4 {
            return;
        }
        let mut inner = self.inner.lock();
        inner.tick += 1;
        let tick = inner.tick;
        if let Some((old, at)) = inner.map.insert(key.to_string(), (bytes.clone(), tick)) {
            inner.size -= old.len();
            inner.order.remove(&at);
        }
        inner.size += bytes.len();
        inner.order.insert(tick, key.to_string());
        while inner.size > self.capacity {
            let Some((_, oldest)) = inner.order.pop_first() else {
                break;
            };
            if let Some((gone, _)) = inner.map.remove(&oldest) {
                inner.size -= gone.len();
            }
        }
    }
}
