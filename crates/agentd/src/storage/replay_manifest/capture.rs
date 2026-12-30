//! Scoped synchronous capture. Outside `encode` these hooks do no I/O and
//! preserve the existing wire bytes; no recursive scan of arbitrary JSON.
use std::cell::RefCell;
use std::io::{self, Write};

use super::*;

thread_local! { static CAPTURE: RefCell<Option<Builder>> = const { RefCell::new(None) }; }

struct Builder {
    // THREAT[TM-DOS-066]: one page resident; explicit finite spool-page budget.
    spool: File,
    pending: Vec<PackId>,
    tail: Option<PageRef>,
    pages: u32,
    references: u64,
    limit: u32,
    failed: bool,
    legacy: Option<(u64, u64)>,
    opaque: Option<std::collections::BTreeMap<[u8; 32], u64>>,
}

impl Builder {
    fn flush(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(!self.failed, "manifest capture previously failed");
        if self.pending.is_empty() {
            return Ok(());
        }
        anyhow::ensure!(self.pages < self.limit, "manifest page budget exhausted");
        self.pending.sort_unstable();
        self.pending.dedup();
        let page = Page {
            version: VERSION,
            previous: self.tail.clone(),
            packs: std::mem::take(&mut self.pending),
        };
        let bytes = serde_json::to_vec(&page)?;
        let reference = page_ref(&bytes)?;
        self.spool.write_all(&(bytes.len() as u32).to_le_bytes())?;
        self.spool.write_all(&bytes)?;
        self.pages += 1;
        self.references += page.packs.len() as u64;
        self.tail = Some(reference);
        self.pending = Vec::with_capacity(PAGE_REFS);
        Ok(())
    }
}

struct Reset;
impl Drop for Reset {
    fn drop(&mut self) {
        let _ = CAPTURE.try_with(|capture| {
            capture.borrow_mut().take();
        });
    }
}

pub(crate) fn record(pack: PackId) -> Result<(), &'static str> {
    // A different TLS destructor can still serialize after capture's key has
    // been destroyed. No capture can be active then; preserve normal encoding.
    CAPTURE
        .try_with(|capture| {
            let mut capture = capture.borrow_mut();
            let Some(builder) = capture.as_mut() else {
                return Ok(());
            };
            if builder.failed {
                return Err("manifest capture previously failed");
            }
            builder.pending.push(pack);
            if builder.pending.len() == PAGE_REFS {
                // Never expose IDs, input JSON or private spool paths in errors.
                if builder.flush().is_err() {
                    builder.failed = true;
                    return Err("manifest page capture failed");
                }
            }
            Ok(())
        })
        .unwrap_or(Ok(()))
}

/// The guarded contextual consumer must account for every typed legacy
/// segment, even if a future command adds one outside today's explicit walk.
/// The older pack-only manifest API keeps its documented scope unchanged.
pub(crate) fn record_legacy() -> Result<(), &'static str> {
    CAPTURE
        .try_with(|capture| {
            let mut capture = capture.borrow_mut();
            let Some(builder) = capture.as_mut() else {
                return Ok(());
            };
            if let Some((expected, actual)) = builder.legacy.as_mut() {
                if *actual >= *expected {
                    builder.failed = true;
                    return Err("legacy segment context missing");
                }
                *actual += 1;
            }
            Ok(())
        })
        .unwrap_or(Ok(()))
}

/// Raw multipart strings do not establish their typed dependency closure.
/// Both new capture and any future consumer must fail closed at this boundary.
pub(crate) fn opaque<S: serde::Serializer>(text: &str, serializer: S) -> Result<S::Ok, S::Error> {
    if CAPTURE
        .try_with(|capture| {
            if let Some(builder) = capture.borrow_mut().as_mut() {
                if let Some(expected) = builder.opaque.as_mut() {
                    let hash = Sha256::digest(text.as_bytes());
                    if let Some(count) = expected.get_mut(hash.as_slice()) {
                        if *count > 0 {
                            *count -= 1;
                            return false;
                        }
                    }
                }
                builder.failed = true;
                true
            } else {
                false
            }
        })
        .unwrap_or(false)
    {
        return Err(serde::ser::Error::custom(
            "multipart dependency witness required",
        ));
    }
    serializer.serialize_str(text)
}

struct Hashed<W> {
    output: W,
    hash: Sha256,
    bytes: u64,
}
impl<W: Write> Write for Hashed<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = self.output.write(bytes)?;
        self.hash.update(&bytes[..count]);
        self.bytes = self
            .bytes
            .checked_add(count as u64)
            .ok_or_else(|| io::Error::other("manifest source too large"))?;
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

/// Serialize once to the caller's writer, spooling at most one page of typed
/// pack refs at a time. No output is published or made into a collector root.
/// On error the caller must discard its partial source output too. There is
/// no automatic default activation; invoke on a blocking serialization worker.
pub(super) fn encode<T: Serialize + ?Sized, W: Write>(
    source: &T,
    output: W,
    limits: Limits,
) -> anyhow::Result<Prepared> {
    encode_scoped(source, output, limits, None, None)
}

pub(crate) fn encode_with_legacy<T: Serialize + ?Sized, W: Write>(
    source: &T,
    output: W,
    limits: Limits,
    expected: u64,
) -> anyhow::Result<Prepared> {
    encode_scoped(source, output, limits, Some((expected, 0)), None)
}

/// Snapshot-only contextual traversal. Each opaque string must have an exact
/// independently verified custody witness; an unknown or extra occurrence is
/// still refused. Ordinary callers keep the previous fail-closed behavior.
pub(crate) fn encode_witnessed<T: Serialize + ?Sized, W: Write>(
    source: &T,
    output: W,
    limits: Limits,
    legacy: u64,
    opaque: &[[u8; 32]],
) -> anyhow::Result<Prepared> {
    anyhow::ensure!(opaque.len() <= 65_536, "opaque witness budget exceeded");
    let mut expected = std::collections::BTreeMap::new();
    for hash in opaque {
        *expected.entry(*hash).or_insert(0) += 1;
    }
    encode_scoped(source, output, limits, Some((legacy, 0)), Some(expected))
}

fn encode_scoped<T: Serialize + ?Sized, W: Write>(
    source: &T,
    output: W,
    limits: Limits,
    legacy: Option<(u64, u64)>,
    opaque: Option<std::collections::BTreeMap<[u8; 32], u64>>,
) -> anyhow::Result<Prepared> {
    anyhow::ensure!(
        limits.pages <= MAX_PAGES,
        "manifest budget exceeds hard limit"
    );
    anyhow::ensure!(
        CAPTURE
            .try_with(|capture| capture.borrow().is_none())
            .unwrap_or(false),
        "nested or unavailable manifest capture"
    );
    let builder = Builder {
        spool: tempfile::tempfile()?,
        pending: Vec::with_capacity(PAGE_REFS),
        tail: None,
        pages: 0,
        references: 0,
        limit: limits.pages,
        failed: false,
        legacy,
        opaque,
    };
    CAPTURE.with(|capture| *capture.borrow_mut() = Some(builder));
    let _reset = Reset;
    let mut output = Hashed {
        output,
        hash: Sha256::new(),
        bytes: 0,
    };
    serde_json::to_writer(&mut output, source)?;
    output.flush()?;
    let mut builder = CAPTURE
        .with(|capture| capture.borrow_mut().take())
        .ok_or_else(|| anyhow::anyhow!("manifest capture absent"))?;
    builder.flush()?;
    anyhow::ensure!(
        builder
            .opaque
            .as_ref()
            .is_none_or(|expected| expected.values().all(|count| *count == 0)),
        "opaque witness context differs"
    );
    anyhow::ensure!(
        builder
            .legacy
            .is_none_or(|(expected, actual)| expected == actual),
        "legacy segment context differs"
    );
    Ok(Prepared {
        spool: std::sync::Mutex::new(builder.spool),
        manifest: Manifest {
            version: VERSION,
            source_sha256: output.hash.finalize().into(),
            source_bytes: output.bytes,
            tail: builder.tail,
            pages: builder.pages,
            references: builder.references,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    struct OnExit(Arc<[AtomicBool; 4]>);
    thread_local! { static ON_EXIT: RefCell<Option<OnExit>> = const { RefCell::new(None) }; }

    impl Drop for OnExit {
        fn drop(&mut self) {
            self.0[0].store(CAPTURE.try_with(|_| ()).is_err(), Ordering::SeqCst);
            let pack = PackId {
                shard: 1,
                inc: 2,
                writer: 3,
                stamp: 4,
            };
            // Catch inside the destructor so a regression fails this test,
            // rather than aborting the process while unwinding TLS teardown.
            self.0[1].store(
                std::panic::catch_unwind(|| serde_json::to_vec(&pack))
                    .is_ok_and(|result| result.is_ok()),
                Ordering::SeqCst,
            );
            let command = crate::state::Command::Part {
                id: uuid::Uuid::nil(),
                seq: 0,
                total: 2,
                at_ms: 1,
                data: "opaque".into(),
            };
            self.0[2].store(
                std::panic::catch_unwind(|| serde_json::to_vec(&command))
                    .is_ok_and(|result| result.is_ok()),
                Ordering::SeqCst,
            );
            self.0[3].store(
                std::panic::catch_unwind(|| {
                    encode(
                        &crate::state::Command::FeedAcked { through: (0, 0) },
                        io::sink(),
                        Limits::default(),
                    )
                })
                .is_ok_and(|result| result.is_err()),
                Ordering::SeqCst,
            );
        }
    }

    #[test]
    fn ordinary_encoding_survives_capture_tls_teardown() {
        let observed = Arc::new(std::array::from_fn(|_| AtomicBool::new(false)));
        let output = observed.clone();
        std::thread::spawn(move || {
            // Initialize the exit probe first; independently check that capture
            // really is unavailable before evaluating teardown behavior.
            ON_EXIT.with(|slot| *slot.borrow_mut() = Some(OnExit(output)));
            record(PackId {
                shard: 1,
                inc: 2,
                writer: 3,
                stamp: 4,
            })
            .unwrap();
        })
        .join()
        .unwrap();
        assert!(
            observed[0].load(Ordering::SeqCst),
            "fixture missed destroyed capture"
        );
        assert!(
            observed[1].load(Ordering::SeqCst),
            "ordinary pack encoding panicked"
        );
        assert!(
            observed[2].load(Ordering::SeqCst),
            "ordinary part encoding panicked"
        );
        assert!(
            observed[3].load(Ordering::SeqCst),
            "unavailable capture must refuse without panic"
        );
    }
}

#[cfg(test)]
mod legacy_context_tests {
    use super::*;
    #[test]
    fn missing_or_extra_context_refuses_a_partial_closure_and_releases_capture() {
        let source = [
            crate::store::SegRef::legacy(1, 2, 0),
            crate::store::SegRef::legacy(3, 4, 1),
        ];
        for expected in [0, 1, 3] {
            assert!(
                encode_with_legacy(&source, std::io::sink(), Limits::default(), expected).is_err()
            );
        }
        let prepared = encode_with_legacy(&source, std::io::sink(), Limits::default(), 2).unwrap();
        assert_eq!(prepared.manifest.references(), 0);
        // The previously shipped, explicitly pack-only API does not claim to
        // cover legacy objects and keeps its existing behavior.
        assert!(encode(&source, std::io::sink(), Limits::default()).is_ok());
    }
}
