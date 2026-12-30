//! Group commit at the proposal level.
//!
//! Proposals that reach the leader while a Raft write is in flight are
//! gathered into one `Command::Batch` entry, so one quorum fsync covers many
//! sessions' steps. Up to [`IN_FLIGHT`] batches are pipelined.

use std::sync::Arc;

use tokio::sync::{Semaphore, mpsc, oneshot};

use crate::state::{Command, Response};
use crate::types::Raft;

const MAX_BATCH: usize = 1024;

/// Pending proposals while Raft writes are stalled. Commands arrive here
/// after large payloads have been split into bounded parts.
const QUEUED: usize = 1024;

/// Bytes of commands one entry may carry.
///
/// Decision: openraft gives each AppendEntries one heartbeat interval
/// (100 ms) and resends the same entries after a timeout. An entry is never
/// split, so one that cannot ship and fsync in an interval on a loaded host
/// stalls replication for good: commits stop, claims expire, turns restart,
/// and the load that made the entry big grows. Seen at 75 000 sessions with
/// 1 024 appends in one entry. Entries stay small instead; the WAL still
/// group-commits several of them per fsync.
const MAX_BATCH_BYTES: usize = 64 * 1024;

/// Raft writes in flight at once.
///
/// Decision: 2, not 16. openraft's leader core appends one entry at a time
/// and waits for its flush, so with 16 batches in flight each batch held a
/// handful of commands and the leader fsynced once per entry. With 2, the
/// commands that arrive during a write wait for the next one and share its
/// entry. 40 sessions x 1 000 chat turns: leader fsyncs 410k -> 149k,
/// 101 -> 134 turns/s, turn p50 181 -> 84 ms. 1 was no better than 2.
const IN_FLIGHT: usize = 2;

/// How long the batcher gathers commands before cutting a batch, when the
/// last batch was cut less than this long ago.
///
/// Decision: on the Mac mini soak (10 turns a second per shard) the shard
/// still wrote about 23.5 Raft entries per turn, one fsync each on every
/// node: commands rarely met in a batch, because each write finished before
/// the next command arrived. At the 75k gate's 69 turns a second per shard
/// that is about 1,600 fsyncs a second per node (4,900 at its 3x peak) on a
/// gp3 volume with a 3,000 IOPS baseline. A window at the log instead does
/// not group: openraft appends one entry at a time and waits for its flush.
/// The wait is adaptive, so light load pays nothing: after a quiet spell the
/// first command is cut at once; only while batches come back to back is the
/// next one cut a window after the last, so commands from many sessions share an
/// entry (still capped by [`MAX_BATCH_BYTES`]). `AGENTD_BATCH_WINDOW_US`
/// overrides it (0 turns it off).
pub const BATCH_WINDOW: std::time::Duration = std::time::Duration::from_millis(1);

fn batch_window() -> std::time::Duration {
    std::env::var("AGENTD_BATCH_WINDOW_US")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map_or(BATCH_WINDOW, std::time::Duration::from_micros)
}

/// A command whose JSON is longer than this goes to Raft in pieces
/// (`Command::Part`). Escaped inside a piece it can grow to about twice
/// this, which still fits one entry of [`MAX_BATCH_BYTES`].
///
/// Decision: a single 32 MB message as one entry wedged its shard for good:
/// each AppendEntries timed out after 100 ms and was resent, forever.
const PART_BYTES: usize = 32 * 1024;

type Reply = oneshot::Sender<Result<(Response, u64), String>>;

/// Raft entries this node's batcher wrote, and the commands they carried:
/// their ratio is how well proposals group (`/metrics`).
static ENTRIES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static COMMANDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The batcher's counters for `/metrics`.
pub fn write_metrics(w: &mut crate::prom::Writer) {
    use std::sync::atomic::Ordering::Relaxed;
    w.counter(
        "agentd_shard_batch_entries_total",
        "Raft entries this node's proposal batcher wrote (as leader).",
        ENTRIES.load(Relaxed) as f64,
    );
    w.counter(
        "agentd_shard_batch_commands_total",
        "Commands those entries carried.",
        COMMANDS.load(Relaxed) as f64,
    );
}

#[derive(Clone)]
pub struct Batcher {
    tx: mpsc::Sender<(Command, usize, Reply)>,
    #[cfg(unix)]
    custody: Option<crate::storage::custody::Producer>,
}

impl Batcher {
    /// Constructed only with an explicitly guarded WAL. This does not expose
    /// an activation flag or change the ordinary legacy Batcher.
    #[cfg(unix)]
    pub(crate) fn spawn_guarded(
        raft: Raft,
        store: crate::store::Store,
        custody: &crate::storage::custody::AppendCustody,
        owner: tokio::runtime::Handle,
    ) -> Self {
        let producer = custody.producer(store, raft, owner);
        let writer = producer.clone();
        let mut batcher = Self::spawn_with(
            move |command| {
                let writer = writer.clone();
                async move {
                    writer
                        .write(command)
                        .await
                        .map_err(|error| error.to_string())
                }
            },
            batch_window(),
        );
        batcher.custody = Some(producer);
        batcher
    }
    pub fn spawn(raft: Raft) -> Self {
        Self::spawn_with(
            move |command| {
                let raft = raft.clone();
                async move {
                    raft.client_write(command)
                        .await
                        .map(|written| (written.data, written.log_id.index))
                        .map_err(|error| error.to_string())
                }
            },
            batch_window(),
        )
    }

    /// The batcher over any Raft write (tests use a fake one).
    fn spawn_with<W, F>(write: W, window: std::time::Duration) -> Self
    where
        W: Fn(Command) -> F + Send + Sync + 'static,
        F: std::future::Future<Output = Result<(Response, u64), String>> + Send + 'static,
    {
        Self::spawn_with_capacity(write, window, QUEUED)
    }

    fn spawn_with_capacity<W, F>(write: W, window: std::time::Duration, queued: usize) -> Self
    where
        W: Fn(Command) -> F + Send + Sync + 'static,
        F: std::future::Future<Output = Result<(Response, u64), String>> + Send + 'static,
    {
        let write = Arc::new(write);
        let (tx, mut rx) = mpsc::channel::<(Command, usize, Reply)>(queued);
        tokio::spawn(async move {
            let permits = Arc::new(Semaphore::new(IN_FLIGHT));
            // When the last batch was cut (see [`BATCH_WINDOW`]).
            let mut last_cut: Option<tokio::time::Instant> = None;
            while let Some(first) = rx.recv().await {
                let waited = std::time::Instant::now();
                // The semaphore is never closed, so acquiring cannot fail.
                let Ok(permit) = permits.clone().acquire_owned().await else {
                    break;
                };
                crate::prof::add("permit_wait", waited, 1);
                if let Some(since) = last_cut.map(|at| at.elapsed()).filter(|s| *s < window) {
                    tokio::time::sleep(window - since).await;
                }
                last_cut = Some(tokio::time::Instant::now());
                // Everything that arrived while we waited for a permit joins.
                let mut bytes = first.1;
                let mut batch = vec![(first.0, first.2)];
                while batch.len() < MAX_BATCH && bytes < MAX_BATCH_BYTES {
                    match rx.try_recv() {
                        Ok((command, size, reply)) => {
                            bytes += size;
                            batch.push((command, reply));
                        }
                        Err(_) => break,
                    }
                }
                let write = write.clone();
                ENTRIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                COMMANDS.fetch_add(batch.len() as u64, std::sync::atomic::Ordering::Relaxed);
                crate::prof::add(
                    "batch_commands",
                    std::time::Instant::now(),
                    batch.len() as u64,
                );
                tokio::spawn(async move {
                    let (commands, replies): (Vec<_>, Vec<_>) = batch.into_iter().unzip();
                    let single = commands.len() == 1;
                    let command = match <[Command; 1]>::try_from(commands) {
                        Ok([command]) => command,
                        Err(commands) => Command::Batch { commands },
                    };
                    let t = std::time::Instant::now();
                    let written = write(command).await;
                    crate::prof::add("raft_write", t, 1);
                    match written {
                        Ok((data, index)) => match (single, data) {
                            (false, Response::Batch { responses }) => {
                                for (reply, response) in replies.into_iter().zip(responses) {
                                    let _ = reply.send(Ok((response, index)));
                                }
                            }
                            (_, response) => {
                                for reply in replies {
                                    let _ = reply.send(Ok((response.clone(), index)));
                                }
                            }
                        },
                        Err(error) => {
                            for reply in replies {
                                let _ = reply.send(Err(error.clone()));
                            }
                        }
                    }
                    drop(permit);
                });
            }
        });
        Self {
            tx,
            #[cfg(unix)]
            custody: None,
        }
    }

    /// Write `command`, in pieces if it is large, and return its response
    /// and the log index that committed it.
    pub async fn submit(&self, command: Command) -> anyhow::Result<(Response, u64)> {
        #[cfg(unix)]
        if let Some(producer) = &self.custody {
            let mut last = None;
            for frame in producer.prepare(command).await? {
                let Command::Part {
                    seq,
                    total,
                    ref data,
                    ..
                } = frame
                else {
                    anyhow::bail!("native producer returned an unframed command");
                };
                let (seq, total, size) = (seq, total, data.len() + 128);
                let (response, index) = self.submit_one(frame, size).await?;
                if let Response::Rejected { reason } = &response
                    && seq + 1 < total
                {
                    anyhow::bail!("piece {seq} of a large command: {reason}");
                }
                last = Some((response, index));
            }
            return last.ok_or_else(|| anyhow::anyhow!("native command has no frames"));
        }
        let json = serde_json::to_string(&command)?;
        if json.len() <= PART_BYTES {
            return self.submit_one(command, json.len()).await;
        }
        let pieces = split(&json, PART_BYTES);
        let id = uuid::Uuid::new_v4();
        let total = pieces.len() as u32;
        let at_ms = crate::node::now_ms();
        let mut last = None;
        // One after another: two pieces in flight could land out of order.
        for (seq, data) in pieces.into_iter().enumerate() {
            let part = Command::Part {
                id,
                seq: seq as u32,
                total,
                at_ms,
                data: data.to_string(),
            };
            let size = data.len() + 128;
            let (response, index) = self.submit_one(part, size).await?;
            if let Response::Rejected { reason } = &response
                && seq + 1 < total as usize
            {
                anyhow::bail!("piece {seq} of a large command: {reason}");
            }
            last = Some((response, index));
        }
        last.ok_or_else(|| anyhow::anyhow!("a large command split into no pieces"))
    }

    async fn submit_one(&self, command: Command, size: usize) -> anyhow::Result<(Response, u64)> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send((command, size, reply))
            .await
            .map_err(|_| anyhow::anyhow!("batcher stopped"))?;
        rx.await
            .map_err(|_| anyhow::anyhow!("batcher dropped the proposal"))?
            .map_err(|error| anyhow::anyhow!(error))
    }
}

/// `text` cut into pieces of at most `max` bytes, on character boundaries.
fn split(text: &str, max: usize) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let mut end = rest.len().min(max);
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let (piece, tail) = rest.split_at(end);
        pieces.push(piece);
        rest = tail;
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_contracts::typed_id::SessionId;

    type Written = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<(Response, u64), String>> + Send>,
    >;

    /// A Raft write that takes 2 ms and records how many commands each entry
    /// carried.
    fn recording(
        sizes: Arc<parking_lot::Mutex<Vec<usize>>>,
    ) -> impl Fn(Command) -> Written + Send + Sync + 'static {
        move |command| {
            let sizes = sizes.clone();
            Box::pin(async move {
                let n = match &command {
                    Command::Batch { commands } => commands.len(),
                    _ => 1,
                };
                sizes.lock().push(n);
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
                let response = match command {
                    Command::Batch { commands } => Response::Batch {
                        responses: commands.iter().map(|_| Response::Ok).collect(),
                    },
                    _ => Response::Ok,
                };
                Ok((response, 1))
            })
        }
    }

    fn command() -> Command {
        Command::Tenant {
            session: SessionId::new(),
        }
    }

    /// Commands that keep arriving while writes run back to back share
    /// entries: with the window, a steady stream costs far fewer Raft
    /// entries (one fsync each on every node) than commands.
    // Drive the arrivals and batch window on the same virtual clock.
    #[tokio::test(start_paused = true)]
    async fn commands_arriving_back_to_back_share_an_entry() {
        let sizes = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let batcher = Batcher::spawn_with(
            recording(sizes.clone()),
            std::time::Duration::from_millis(20),
        );
        let mut waits = Vec::new();
        // One command every millisecond for 60 ms.
        for _ in 0..60 {
            let batcher = batcher.clone();
            waits.push(tokio::spawn(async move { batcher.submit(command()).await }));
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
        for wait in waits {
            wait.await.expect("joined").expect("written");
        }
        let entries = sizes.lock().len();
        assert!(entries <= 10, "60 commands took {entries} entries");
    }

    /// After a quiet spell the first command is written at once: light load
    /// pays no window.
    #[tokio::test]
    async fn a_lone_command_is_not_delayed_by_the_window() {
        let sizes = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let batcher = Batcher::spawn_with(recording(sizes), std::time::Duration::from_secs(5));
        let started = std::time::Instant::now();
        batcher.submit(command()).await.expect("written");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(1),
            "a lone command waited {:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn stalled_raft_writes_backpressure_new_proposals() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let gate = Arc::new(Semaphore::new(0));
        let started = Arc::new(AtomicUsize::new(0));
        let batcher = Batcher::spawn_with_capacity(
            {
                let gate = gate.clone();
                let started = started.clone();
                move |_| {
                    let gate = gate.clone();
                    let started = started.clone();
                    async move {
                        started.fetch_add(1, Ordering::SeqCst);
                        let _permit = gate.acquire().await.map_err(|error| error.to_string())?;
                        Ok((Response::Ok, 1))
                    }
                }
            },
            std::time::Duration::ZERO,
            2,
        );
        let submit = || {
            let batcher = batcher.clone();
            tokio::spawn(async move { batcher.submit(command()).await })
        };
        let first = submit();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while started.load(Ordering::SeqCst) < 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("first Raft write did not start");
        let second = submit();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while started.load(Ordering::SeqCst) < 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("second Raft write did not start");
        let third = submit();
        let fourth = submit();
        let fifth = submit();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while batcher.tx.capacity() > 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("proposal queue did not fill");
        let mut sixth = submit();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), &mut sixth)
                .await
                .is_err(),
            "proposal bypassed the full queue"
        );
        gate.add_permits(6);
        for proposal in [first, second, third, fourth, fifth, sixth] {
            tokio::time::timeout(std::time::Duration::from_secs(3), proposal)
                .await
                .expect("proposal remained blocked after Raft resumed")
                .expect("proposal task failed")
                .expect("proposal failed");
        }
    }

    #[test]
    fn split_keeps_characters_whole() {
        let text = "aé".repeat(1000);
        let pieces = split(&text, 7);
        assert!(pieces.iter().all(|p| p.len() <= 7 && !p.is_empty()));
        assert_eq!(pieces.concat(), text);
    }
}
