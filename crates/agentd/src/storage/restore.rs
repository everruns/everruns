//! Rebuilding a shard from its restore points (data plane v2 design,
//! "Disaster recovery"): after a shard lost quorum, or to take it back to a
//! moment before a bad release.
//!
//! ```text
//! app restore --topology cluster.json --shard 0 --store s3://... \
//!             --node 1=/var/shard/c0n1 [--at 2026-11-12T09:00:00Z] [--dry-run]
//! app restore --topology cluster.json --shard 0 --store s3://... \
//!             --node 2=/var/shard/c0n2 --incarnation 2
//! app restore --topology cluster.json --shard 0 --store s3://... \
//!             --node 1=/var/shard/new-c0n1 --survivor /var/shard/c0n3
//! ```
//!
//! [`state_at`] reads the shard's state as of a time (or its newest) from
//! the object store alone; [`with_survivor`] adds what a stopped surviving
//! replica still holds on disk; [`rebuild`] writes it as the starting point
//! of new nodes, which then start as usual. Nodes on other machines are
//! seeded from the rebuilt incarnation's archived snapshot with [`seed`].
//!
//! Decisions:
//! - Segments the restored state refers to are taken out of retirement
//!   (`Store::unretire`): a state from before a compaction refers to pieces
//!   the compaction retired, which the collector would otherwise delete.
//!   The packs it names are pinned for a window (`Store::pin_packs`), until
//!   snapshots of the restored state name them.
//! - A rebuilt shard is a new incarnation, claimed in the store so two
//!   rebuilds never share one. Its segments, shipped log and feed carry the
//!   number, so nothing the lost incarnation wrote is read as its own.
//! - Every session's epoch numbers jump by [`FENCE_GAP`] and its claim is
//!   dropped. An executor still running a turn of the lost incarnation
//!   holds an epoch the rebuilt shard never hands out again, so all it
//!   writes is refused; the turn resumes from the log under a new epoch.
//!   Feed records and moves need no such step: the feed carries the
//!   incarnation, and every move step shipped before it was answered.
//! - A point-in-time restore stops at the first command proposed after the
//!   point. Command times come from the proposers (`Command::time`), the
//!   same values every replica applied.
//! - The rebuilt state is archived as the new incarnation's first snapshot
//!   before any node starts, so the new incarnation's shipped log always
//!   has a base.
//! - The new nodes start from that snapshot with an empty log and a vote at
//!   the restored log's term, so their first election is above every log
//!   entry they hold. A data directory that already holds a node is
//!   refused: a rebuild never overwrites a node that might still be alive.
//! - A surviving replica (one zone of three left) adds its own snapshot and
//!   log on top of the object store's. The writes answered only once every
//!   voter held them (`ship::ships_first`) are on it, and so is most of
//!   what the shipping interval had not reached yet. Its log past the
//!   shard's last commit is taken too: that is what Raft would commit had
//!   the survivor been elected, and none of it was answered. It is joined
//!   only where it provably continues the shipped log (the same entry at
//!   the join, or its own snapshot of the same incarnation past it); a
//!   newest-state rebuild only, never with a point in time.

use std::collections::BTreeMap;
use std::path::PathBuf;

use openraft::storage::RaftLogStorage;
use openraft::{BasicNode, EntryPayload, Membership, SnapshotMeta, StoredMembership};

use crate::restore_points::SnapshotCopy;
use everruns_contracts::typed_id::SessionId;

use crate::state::{Command, Response, SessionState, ShardId, ShardState};
use crate::store::Store;
use crate::types::{Entry, NodeId, Vote};

/// How far a rebuild moves every session's epoch numbers.
pub const FENCE_GAP: u64 = 1 << 32;

/// What [`state_at`] found.
#[derive(Debug)]
pub struct Restored {
    pub state: ShardState,
    /// The archived snapshot it started from, if any.
    pub from: Option<SnapshotCopy>,
    /// Index of the last entry applied.
    pub last: u64,
    /// Shipped entries applied after the snapshot.
    pub replayed: usize,
    /// Entries a surviving replica's log added ([`with_survivor`]).
    pub from_survivor: usize,
}

/// `shard`'s state as of `at_ms` (its newest without one), from the object
/// store alone: the newest archived snapshot at or before the point, then
/// its incarnation's shipped log after it, up to the point.
pub async fn state_at(
    store: &Store,
    shard: ShardId,
    at_ms: Option<i64>,
) -> anyhow::Result<Restored> {
    state_at_with_bootstrap(store, shard, at_ms, None).await
}

/// An independently witnessed successful shipment, NOT derived from object
/// listing, prepared roots, elapsed wall time or the state being restored.
#[derive(Clone, Copy, Debug)]
pub struct ShippedTip {
    pub incarnation: u64,
    pub last_index: u64,
}

/// Newest-state recovery with an independent tail witness. Without such a
/// witness `state_at` cannot distinguish a lost final range from a quiet shard.
pub async fn state_at_known_tip(
    store: &Store,
    shard: ShardId,
    expected: ShippedTip,
) -> anyhow::Result<Restored> {
    let restored = state_at(store, shard, None).await?;
    anyhow::ensure!(
        restored.state.incarnation == expected.incarnation,
        "shipped witness incarnation differs"
    );
    anyhow::ensure!(
        restored.last >= expected.last_index,
        "known shipped tail missing: recovered {} before witnessed {}",
        restored.last,
        expected.last_index
    );
    Ok(restored)
}

async fn state_at_with_bootstrap(
    store: &Store,
    shard: ShardId,
    at_ms: Option<i64>,
    bootstrap: Option<Entry>,
) -> anyhow::Result<Restored> {
    let base = store
        .snapshot_copies(shard)
        .await?
        .into_iter()
        .filter(|c| at_ms.is_none_or(|at| c.clock_ms <= at))
        .max_by_key(|c| (c.inc, c.index));
    replay_from_selected_base(store, shard, at_ms, bootstrap, base).await
}

async fn replay_from_selected_base(
    store: &Store,
    shard: ShardId,
    at_ms: Option<i64>,
    bootstrap: Option<Entry>,
    base: Option<SnapshotCopy>,
) -> anyhow::Result<Restored> {
    let (mut state, inc) = match &base {
        Some(copy) => (store.read_snapshot_state(copy).await?, copy.inc),
        // No snapshot: the log of the shard's first life, from the start.
        None => (ShardState::default(), 0),
    };
    let ranges = store.shipped(shard, inc).await?;
    let mut from_survivor = 0;
    if state.last_applied.is_none()
        && ranges.first().is_some_and(|(first, _)| *first > 0)
        && let Some(entry) = bootstrap
    {
        // This exact stopped replica's bootstrap is provisional until extend
        // proves its overlap with the archived tip. Never publish it to Store.
        anyhow::ensure!(
            entry.log_id.index == 0 && matches!(&entry.payload, EntryPayload::Membership(_)),
            "survivor bootstrap is not an index0 membership"
        );
        replay_loaded(store, &mut state, entry, &mut Vec::new()).await?;
        from_survivor = 1;
    }
    let snapshot = state.last_applied.map(|id| id.index);
    // `read`: the last entry read; entries without a time wait in
    // `pending` until the next one that has a time says whether they
    // happened before the point.
    let (mut read, mut replayed) = (snapshot, 0);
    let mut pending: Vec<Entry> = Vec::new();
    let mut changes = Vec::new();
    'ranges: for (first, end) in ranges {
        if read.is_some_and(|read| end <= read) {
            continue;
        }
        if first > read.map_or(1, |read| read + 1) {
            anyhow::bail!(
                "shipped log of shard {shard} (incarnation {inc}) has a hole: {} to {}",
                read.map_or(1, |read| read + 1),
                first - 1
            );
        }
        let entries: Vec<Entry> =
            serde_json::from_slice(&store.get_log(shard, inc, first, end).await?)?;
        for entry in entries {
            if read.is_some_and(|read| entry.log_id.index <= read) {
                continue;
            }
            read = Some(entry.log_id.index);
            let time = match &entry.payload {
                EntryPayload::Normal(command) => command.time(),
                _ => None,
            };
            let Some(at) = at_ms else {
                replay_loaded(store, &mut state, entry, &mut changes).await?;
                replayed += 1;
                continue;
            };
            match time {
                Some(time) if time > at => break 'ranges,
                Some(_) => {
                    for entry in pending.drain(..).chain(std::iter::once(entry)) {
                        replay_loaded(store, &mut state, entry, &mut changes).await?;
                        replayed += 1;
                    }
                }
                None => pending.push(entry),
            }
        }
    }
    // Entries left in `pending` have no later time to place them before
    // the point, so they stay out.
    Ok(Restored {
        last: state.last_applied.map_or(0, |id| id.index),
        state,
        from: base,
        replayed,
        from_survivor,
    })
}

/// `shard`'s newest state from the object store ([`state_at`]), extended
/// with what the stopped replica whose data directory is `dir` holds: its
/// snapshot when that is newer, then its log after. Refused when the
/// replica's log does not continue the object store's (another
/// incarnation, or a gap).
pub async fn with_survivor(
    store: &Store,
    shard: ShardId,
    dir: &std::path::Path,
) -> anyhow::Result<Restored> {
    use openraft::RaftLogReader;
    let bootstrap = if dir.join("wal").exists() {
        let mut wal = crate::wal::Wal::open(dir.join("wal"))?;
        wal.try_get_log_entries(0..=0)
            .await
            .map_err(|error| anyhow::anyhow!("read survivor bootstrap: {error}"))?
            .into_iter()
            .find(|entry| matches!(&entry.payload, EntryPayload::Membership(_)))
    } else {
        None
    };
    let mut restored = if bootstrap.is_none() {
        match survivor_base::local_snapshot_base(store, shard, dir).await? {
            Some(restored) => restored,
            None => state_at_with_bootstrap(store, shard, None, None).await?,
        }
    } else {
        state_at_with_bootstrap(store, shard, None, bootstrap).await?
    };
    extend(store, &mut restored, dir).await?;
    Ok(restored)
}

/// Add a surviving replica's snapshot and log to `restored`.
async fn extend(
    store: &Store,
    restored: &mut Restored,
    dir: &std::path::Path,
) -> anyhow::Result<()> {
    use openraft::RaftLogReader;
    if !dir.join("wal").exists() && !dir.join("snapshots").join("current.snap").exists() {
        anyhow::bail!("{} holds no node", dir.display());
    }
    let mut wal = crate::wal::Wal::open(dir.join("wal"))?;
    let log = wal
        .get_log_state()
        .await
        .map_err(|error| anyhow::anyhow!("read the survivor's log: {error}"))?;
    let mut last = restored.last;
    let shipped_id = restored.state.last_applied;
    let mut joined = shipped_id.is_none();
    let snapshot = crate::sm::read_snapshot_file(&dir.join("snapshots"))?;
    let bootstrap_snapshot = if shipped_id.is_some_and(|id| id.index == 0) {
        survivor_base::prove_bootstrap_membership(
            &mut wal,
            &restored.state.membership,
            snapshot.as_ref(),
        )
        .await?
    } else {
        None
    };
    if let Some((meta, data)) = snapshot
        && meta
            .last_log_id
            .is_some_and(|id| shipped_id.is_none_or(|last| id.index > last.index))
    {
        // A newer local snapshot must descend from the object store's last
        // shipped entry. Once that entry has been purged locally, there is no
        // overlap to prove the join; do not replace the store's state.
        if let Some(expected) = shipped_id {
            survivor_base::prove_snapshot_join(&mut wal, log.last_purged_log_id, expected).await?;
        }
        let mut state = match bootstrap_snapshot {
            Some(state) => state,
            None => serde_json::from_slice::<ShardState>(&data)?,
        };
        state.resolve_definitions();
        if meta
            .last_membership
            .log_id()
            .is_some_and(|id| id.index == 0)
            || state.membership.log_id().is_some_and(|id| id.index == 0)
        {
            anyhow::ensure!(
                state.membership == meta.last_membership,
                "the survivor's bootstrap membership metadata and snapshot state disagree"
            );
        }
        if state.last_applied != meta.last_log_id {
            anyhow::bail!("the survivor's snapshot metadata and state disagree on the last log ID");
        }
        if state.incarnation != restored.state.incarnation {
            anyhow::bail!(
                "the survivor is incarnation {}, the object store's newest {}",
                state.incarnation,
                restored.state.incarnation
            );
        }
        restored.state = state;
        last = restored.state.last_applied.map_or(0, |id| id.index);
        joined = true;
    }
    if !joined {
        match survivor_base::entry_id(&mut wal, log.last_purged_log_id, last).await? {
            Some(id) if Some(id) == restored.state.last_applied => {}
            Some(id) => anyhow::bail!(
                "the survivor's entry {last} is {id}, the shipped log's {:?}: it is not this shard's log",
                restored.state.last_applied
            ),
            None if log.last_log_id.is_none_or(|id| id.index < last) => {
                // Behind the object store: it adds nothing.
                return Ok(());
            }
            None => anyhow::bail!(
                "the survivor no longer holds entry {last}, where the shipped log ends"
            ),
        }
    }
    let next = restored.state.last_applied.map_or(0, |id| id.index + 1);
    let Some(end) = log
        .last_log_id
        .map(|id| id.index)
        .filter(|end| *end >= next)
    else {
        restored.last = last;
        return Ok(());
    };
    let entries = wal
        .try_get_log_entries(next..=end)
        .await
        .map_err(|error| anyhow::anyhow!("read the survivor's log: {error}"))?;
    if entries
        .first()
        .is_some_and(|e| e.log_id.index != next && !(next == 0 && e.log_id.index == 1))
    {
        anyhow::bail!("the survivor's log has a hole after entry {last}");
    }
    let mut changes = Vec::new();
    for entry in entries {
        replay_loaded(store, &mut restored.state, entry, &mut changes).await?;
        restored.from_survivor += 1;
    }
    restored.last = restored.state.last_applied.map_or(0, |id| id.index);
    Ok(())
}

/// Recovery must load the same durable workspace list that a replica loads
/// before applying a commit. This includes a command completed by a Part,
/// nested Batch/Chain commands, and survivor WAL. Never apply to an empty map
/// or skip a missing/corrupt list.
async fn replay_loaded(
    store: &Store,
    state: &mut ShardState,
    entry: Entry,
    changes: &mut Vec<crate::state::Change>,
) -> anyhow::Result<()> {
    for session in state.workspace_targets(std::slice::from_ref(&entry)) {
        let list = state
            .sessions
            .get(&session)
            .filter(|s| s.files.unloaded())
            .and_then(|s| s.files.stored.clone());
        if let Some(list) = list {
            // THREAT[TM-DURABLE-021]: never replay a mutation against an empty
            // unloaded list, or expose a malformed backup's raw JSON in errors.
            let stored = store.get_file_list(&list).await.map_err(|_| {
                anyhow::anyhow!("restore workspace list integrity/reference verification failed")
            })?;
            anyhow::ensure!(
                state
                    .sessions
                    .get_mut(&session)
                    .is_some_and(|s| s.files.load(&list, stored)),
                "restore workspace list differs from its durable reference"
            );
        }
    }
    replay(state, entry, changes)
}

/// Apply one shipped entry to `state`, as a replica would.
///
/// Decision: a command without a time of its own (a move step, a segment
/// record, a grant) is placed by the next command that has one: it
/// committed before that one, so it was proposed before that one was
/// answered.
/// A point-in-time restore then never takes in a step from after the point
/// (an import carrying a session's later history, say), at the cost of
/// leaving out, at the very end, steps it cannot place.
fn replay(
    state: &mut ShardState,
    entry: Entry,
    changes: &mut Vec<crate::state::Change>,
) -> anyhow::Result<()> {
    // THREAT[TM-DURABLE-021]: modern replay needs actual bootstrap authority;
    // never fabricate voters from the ratchet command being replayed.
    if let EntryPayload::Normal(command) = &entry.payload {
        anyhow::ensure!(
            state.membership.nodes().next().is_some() || command.minimum_write_protocol() == 1,
            "cannot replay a protocol ratchet or modern command without bootstrap membership; recover an archived snapshot or surviving replica"
        );
    }
    // Match StateMachine::apply: feed positions and session revisions belong
    // to the current entry, including the bootstrap membership at index0.
    state.last_applied = Some(entry.log_id);
    match entry.payload {
        EntryPayload::Blank => {}
        EntryPayload::Normal(command) => {
            state.apply(command, changes);
        }
        EntryPayload::Membership(membership) => {
            state.membership = StoredMembership::new(Some(entry.log_id), membership);
        }
    }
    changes.clear();
    Ok(())
}

/// What [`rebuild`] wrote.
#[derive(Debug, serde::Serialize)]
pub struct Rebuilt {
    pub shard: ShardId,
    pub incarnation: u64,
    /// The snapshot it started from: (incarnation, index).
    pub from: Option<(u64, u64)>,
    pub last_index: u64,
    pub clock_ms: i64,
    pub sessions: usize,
    pub replayed: usize,
    /// Entries a surviving replica's log added.
    pub from_survivor: usize,
}

/// Rebuild `shard` as of `at_ms` (its newest without one) as a new
/// incarnation whose voters are `members` (id to address), writing the
/// starting point of the nodes in `local` (id to an empty data directory).
/// With `survivor`, the data directory of a stopped replica, its snapshot
/// and log are added ([`with_survivor`]). Seed the others with [`seed`] on
/// their machines, then start every node as usual.
pub async fn rebuild(
    store: &Store,
    shard: ShardId,
    members: &BTreeMap<NodeId, String>,
    local: &BTreeMap<NodeId, PathBuf>,
    at_ms: Option<i64>,
    survivor: Option<&std::path::Path>,
) -> anyhow::Result<Rebuilt> {
    if survivor.is_some() && at_ms.is_some() {
        anyhow::bail!("a survivor's log only extends the newest state, not a point in time");
    }
    if members.is_empty() {
        anyhow::bail!("a rebuilt shard needs at least one member");
    }
    for (node, dir) in local {
        if !members.contains_key(node) {
            anyhow::bail!("node {node} is not a member of shard {shard}");
        }
        refuse_used(*node, dir)?;
    }
    let restored = match survivor {
        Some(dir) => with_survivor(store, shard, dir).await?,
        None => state_at(store, shard, at_ms).await?,
    };
    let Some(last_log_id) = restored.state.last_applied else {
        anyhow::bail!("nothing to restore for shard {shard}: no snapshot and no shipped log");
    };
    let mut state = restored.state;
    // A shard never rebuilt is incarnation 0 here and 1 on its feed, so the
    // first rebuild is 2.
    let incarnation = store
        .claim_incarnation(shard, (state.incarnation + 1).max(2))
        .await?;
    renew(&mut state, incarnation);
    let refs = referenced(state.sessions.iter());
    store.unretire(&refs).await?;
    store.pin_packs(refs.iter().map(|(_, seg)| seg)).await?;
    let voters: std::collections::BTreeSet<NodeId> = members.keys().copied().collect();
    let nodes: BTreeMap<NodeId, BasicNode> = members
        .iter()
        .map(|(id, addr)| (*id, BasicNode { addr: addr.clone() }))
        .collect();
    state.membership =
        StoredMembership::new(Some(last_log_id), Membership::new(vec![voters], nodes));
    let meta = SnapshotMeta {
        last_log_id: Some(last_log_id),
        last_membership: state.membership.clone(),
        snapshot_id: format!("restore-i{incarnation}-{}", last_log_id.index),
    };
    let (clock_ms, sessions) = (state.clock_ms, state.sessions.len());
    state.share_definitions();
    let data = bytes::Bytes::from(serde_json::to_vec(&state)?);
    store
        .put_snapshot(
            shard,
            &meta.snapshot_id,
            incarnation,
            last_log_id.index,
            clock_ms,
            crate::sm::archived_parts(&meta, data.clone())?,
        )
        .await?;
    for (node, dir) in local {
        seed_dir(dir, *node, &meta, &data).await?;
    }
    Ok(Rebuilt {
        shard,
        incarnation,
        from: restored.from.map(|c| (c.inc, c.index)),
        last_index: last_log_id.index,
        clock_ms,
        sessions,
        replayed: restored.replayed,
        from_survivor: restored.from_survivor,
    })
}

/// What [`restore_org`] did with each session of the org.
#[derive(Debug, Default, serde::Serialize)]
pub struct OrgRestored {
    pub org: String,
    pub at_ms: i64,
    /// Sessions taken back to the point.
    pub restored: Vec<SessionId>,
    /// Sessions of the org at the point that no shard holds any more.
    pub missing: Vec<SessionId>,
    /// Sessions a shard refused for now (moving); run the restore again.
    pub refused: Vec<(SessionId, String)>,
}

/// `org`'s sessions as of `at_ms`, from the object store alone: each
/// shard's state at the point, the newest copy of each session. A session
/// that was moving at the point has two copies; the higher generation is
/// the one the move was installing.
pub async fn org_at(
    store: &Store,
    shards: impl IntoIterator<Item = ShardId>,
    org: &str,
    at_ms: i64,
) -> anyhow::Result<std::collections::HashMap<SessionId, SessionState>> {
    let mut sessions = std::collections::HashMap::<SessionId, SessionState>::new();
    for shard in shards {
        let state = state_at(store, shard, Some(at_ms)).await?.state;
        for (id, session) in state.sessions {
            if session.tenant.as_deref() != Some(org) {
                continue;
            }
            if sessions
                .get(&id)
                .is_none_or(|s| s.generation < session.generation)
            {
                sessions.insert(id, session);
            }
        }
    }
    Ok(sessions)
}

/// Take `org`'s sessions back to `at_ms` where they live now, through each
/// one's shard (`Command::Revert`). No other org's sessions change.
///
/// Decisions:
/// - A session goes back in place, on a new history branch: no move, so
///   its directory entry and generation stay, and a running turn's
///   executor is fenced out by the jump of its epoch counter.
/// - Sessions created after the point stay as they are, and a session
///   deleted since is reported, not brought back: a restore never removes
///   or resurrects anything by itself.
/// - Spend and grants are not restored; they come from the control plane.
pub async fn restore_org(
    store: &Store,
    gateway: &crate::gateway::Gateway,
    org: &str,
    at_ms: i64,
) -> anyhow::Result<OrgRestored> {
    let shards: Vec<ShardId> = gateway
        .topology()
        .map_err(|(_, error)| anyhow::anyhow!(error))?
        .shards
        .keys()
        .copied()
        .collect();
    let images = org_at(store, shards, org, at_ms).await?;
    let mut report = OrgRestored {
        org: org.to_owned(),
        at_ms,
        ..Default::default()
    };
    let refs = referenced(images.iter());
    store.unretire(&refs).await?;
    store.pin_packs(refs.iter().map(|(_, seg)| seg)).await?;
    let branch = crate::state::new_branch(crate::node::now_ms());
    for (session, mut image) in images {
        gateway.project_runtime_image(&mut image)?;
        let mut command = Command::Revert {
            session,
            image: Box::new(image),
            branch,
            now_ms: crate::node::now_ms(),
        };
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
        let outcome = loop {
            if tokio::time::Instant::now() >= deadline {
                break Err(
                    "restore is fenced and waiting for feed custody; retry this restore".into(),
                );
            }
            let Some(placed) = gateway
                .placement(session)
                .await
                .map_err(|(_, error)| anyhow::anyhow!(error))?
            else {
                break Ok(false);
            };
            crate::event_custody::restore::prepare(gateway, placed.shard, session, branch).await?;
            command = match command {
                Command::Revert {
                    session,
                    image,
                    branch,
                    now_ms,
                }
                | Command::ScheduleRestore {
                    session,
                    image,
                    branch,
                    now_ms,
                    ..
                } => crate::execution::schedule_quota_client::restore_command(
                    gateway, session, image, branch, now_ms,
                )
                .await
                .map_err(|(_, reason)| anyhow::anyhow!(reason))?,
                other => other,
            };
            match gateway
                .propose(placed.shard, &command)
                .await
                .map_err(|(_, error)| anyhow::anyhow!(error))?
            {
                Response::Ok | Response::Duplicate => {
                    break Ok(true);
                }
                Response::NotFound => {
                    break Ok(false);
                }
                Response::Moved { .. } => continue,
                Response::Frozen => {
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    continue;
                }
                Response::Rejected { reason } => {
                    break Err(reason);
                }
                other => {
                    break Err(format!("{other:?}"));
                }
            }
        };
        match outcome {
            Ok(true) => report.restored.push(session),
            Ok(false) => report.missing.push(session),
            Err(reason) => report.refused.push((session, reason)),
        }
    }
    Ok(report)
}

/// The segments `sessions` refer to.
fn referenced<'a>(
    sessions: impl Iterator<Item = (&'a SessionId, &'a SessionState)>,
) -> std::collections::HashSet<(SessionId, crate::store::SegRef)> {
    sessions
        .flat_map(|(id, s)| s.segments.iter().map(move |seg| (*id, *seg)))
        .collect()
}

/// Refuse a data directory that already holds a node.
fn refuse_used(node: NodeId, dir: &std::path::Path) -> anyhow::Result<()> {
    if dir.join("wal").exists() || dir.join("snapshots").join("current.snap").exists() {
        anyhow::bail!(
            "node {node}'s data directory {} already holds a node; a restore needs an empty one",
            dir.display()
        );
    }
    Ok(())
}

/// Write a node's starting point: the snapshot, an empty log, and a vote at
/// the snapshot's term.
async fn seed_dir(
    dir: &std::path::Path,
    node: NodeId,
    meta: &crate::sm::Meta,
    data: &[u8],
) -> anyhow::Result<()> {
    crate::sm::write_snapshot_file(&dir.join("snapshots"), meta, data)?;
    seed_vote(dir, node, meta).await
}

async fn seed_vote(
    dir: &std::path::Path,
    node: NodeId,
    meta: &crate::sm::Meta,
) -> anyhow::Result<()> {
    let term = meta.last_log_id.map_or(0, |id| id.leader_id.term);
    let mut wal = crate::wal::Wal::open(dir.join("wal"))?;
    wal.save_vote(&Vote::new(term, node))
        .await
        .map_err(|error| anyhow::anyhow!("write vote: {error}"))?;
    Ok(())
}

/// Seed `node`'s empty data directory `dir` for incarnation `incarnation`
/// of `shard`, already rebuilt elsewhere: from that incarnation's newest
/// archived snapshot. The node then starts as usual and catches up from
/// its shard's leader.
///
/// Decision: a node of a rebuilt shard never starts empty. An empty node
/// begins at term 0 with no membership of its own, so two of them could
/// elect each other over an empty log; a seeded one holds the restored
/// membership and a vote at its term.
pub async fn seed(
    store: &Store,
    shard: ShardId,
    incarnation: u64,
    node: NodeId,
    dir: &std::path::Path,
) -> anyhow::Result<u64> {
    refuse_used(node, dir)?;
    let Some(copy) = store
        .snapshot_copies(shard)
        .await?
        .into_iter()
        .filter(|c| c.inc == incarnation)
        .max_by_key(|c| c.index)
    else {
        anyhow::bail!(
            "shard {shard} has no snapshot of incarnation {incarnation}; rebuild it first"
        );
    };
    let (meta, mut body) = store.stage_snapshot(&copy).await?;
    if !meta
        .last_membership
        .membership()
        .voter_ids()
        .any(|id| id == node)
    {
        anyhow::bail!("node {node} is not a member of shard {shard}'s incarnation {incarnation}");
    }
    // Preserve the existing synchronous checkpoint-write/vote sequence.
    crate::sm::write_snapshot_stream(&dir.join("snapshots"), &meta, &mut body)?;
    seed_vote(dir, node, &meta).await?;
    Ok(copy.index)
}

/// Make `state` incarnation `incarnation`: every session's epochs jump past
/// anything the lost incarnation handed out, no claim survives, and every
/// session writes its history on a new branch.
fn renew(state: &mut ShardState, incarnation: u64) {
    renew_with_branch(
        state,
        incarnation,
        crate::state::new_branch(crate::node::now_ms()),
    );
}

/// Native recovery fixes this branch in its durable rebuild intent, so retry
/// renews the same logical image rather than inventing another history branch.
pub(crate) fn renew_with_branch(state: &mut ShardState, incarnation: u64, branch: u64) {
    state.incarnation = incarnation;
    // A restored feed becomes a new source incarnation. Already accepted
    // old-incarnation manifests remain immutable and readable separately.
    state.feed.custody = None;
    for record in &mut state.feed.records {
        if let crate::dp::Record::Events {
            session_id,
            history_branch: Some(old),
            custody,
            ..
        } = &mut record.record
            && session_id
                .parse::<SessionId>()
                .ok()
                .and_then(|id| state.sessions.get(&id))
                .is_some_and(|session| session.branch == *old)
        {
            *old = branch;
            *custody = None;
        }
    }
    let legacy = state.active_protocol_version() < 4;
    for session in state.sessions.values_mut() {
        if session.revert_pending.take().is_some() {
            session.placement = crate::state::Placement::Live;
        }
        session.branch = branch;
        crate::state::mutable_recovery::suspend(session, legacy);
        crate::schedule_quota::suspend_restored(session);
        let a = &mut session.authority;
        a.fence += FENCE_GAP;
        a.holder = None;
    }
    state.schedule_inventory.rebuild(&state.sessions);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_hole_in_the_shipped_log_fails_the_restore() {
        let store = Store::open("memory:///").unwrap();
        store.put_log(7, 0, 5, 6, b"[]".to_vec()).await.unwrap();
        let error = state_at(&store, 7, None).await.unwrap_err();
        assert!(error.to_string().contains("hole: 1 to 4"), "{error}");
    }

    /// A grant has no time of its own; the next timed command places it.
    #[tokio::test]
    async fn a_step_without_a_time_goes_where_the_next_timed_one_does() {
        let store = Store::open("memory:///").unwrap();
        let entry = |index, command| Entry {
            log_id: openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), index),
            payload: EntryPayload::Normal(command),
        };
        let timed = |now_ms| Command::Reserve {
            session: SessionId::new(),
            now_ms,
        };
        let grant = |id: &str| Command::Grant {
            tenant: "org".into(),
            grant_id: id.into(),
            grant: crate::allowance::Grant {
                granted_micros: 1,
                per_call_micros: 1,
                spend_until_ms: 1,
                used_micros: 0,
                overrun_micros: 0,
            },
        };
        let log = vec![
            entry(1, timed(100)),
            entry(2, grant("before-300")),
            entry(3, timed(300)),
            entry(4, grant("unplaced")),
        ];
        store
            .put_log(7, 0, 1, 4, serde_json::to_vec(&log).unwrap())
            .await
            .unwrap();
        let grants = |r: &Restored| -> Vec<String> {
            r.state
                .allowances
                .tenants
                .get("org")
                .map(|a| a.grants.keys().cloned().collect())
                .unwrap_or_default()
        };
        let at = |ms| state_at(&store, 7, Some(ms));
        let r = at(200).await.unwrap();
        assert_eq!((r.last, r.state.clock_ms), (1, 100));
        assert!(grants(&r).is_empty(), "it came after 200 at the latest");
        let r = at(300).await.unwrap();
        assert_eq!(r.last, 3);
        assert_eq!(
            grants(&r),
            ["before-300"],
            "the tail has no time to place it"
        );
        let r = state_at(&store, 7, None).await.unwrap();
        assert_eq!(r.last, 4);
    }

    #[tokio::test]
    async fn an_empty_store_restores_an_empty_shard_and_rebuilds_nothing() {
        let store = Store::open("memory:///").unwrap();
        let restored = state_at(&store, 7, None).await.unwrap();
        assert_eq!(restored.last, 0);
        assert!(restored.state.sessions.is_empty());
        let dir = tempfile::tempdir().unwrap();
        let members = BTreeMap::from([(1, "127.0.0.1:1".to_owned())]);
        let local = BTreeMap::from([(1, dir.path().join("n1"))]);
        let error = rebuild(&store, 7, &members, &local, None, None)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("nothing to restore"), "{error}");
    }

    /// A survivor data directory whose log holds entries 1..=`last`.
    async fn survivor(term: u64, last: u64) -> tempfile::TempDir {
        use crate::wal::tests::{append_durable, entry};
        let dir = tempfile::tempdir().unwrap();
        let wal = crate::wal::Wal::open(dir.path().join("wal")).unwrap();
        append_durable(&wal, (1..=last).map(|i| entry(term, i)).collect()).await;
        dir
    }

    fn survivor_snapshot(dir: &std::path::Path, term: u64, index: u64) {
        let id = crate::wal::tests::entry(term, index).log_id;
        let state = ShardState {
            last_applied: Some(id),
            ..Default::default()
        };
        let meta = SnapshotMeta {
            last_log_id: Some(id),
            last_membership: state.membership.clone(),
            snapshot_id: format!("survivor-{index}"),
        };
        crate::sm::write_snapshot_file(
            &dir.join("snapshots"),
            &meta,
            &serde_json::to_vec(&state).unwrap(),
        )
        .unwrap();
    }

    async fn shipped(store: &Store, term: u64, last: u64) {
        let log: Vec<Entry> = (1..=last)
            .map(|i| crate::wal::tests::entry(term, i))
            .collect();
        store
            .put_log(7, 0, 1, last, serde_json::to_vec(&log).unwrap())
            .await
            .unwrap();
    }

    /// Two zones lost while the shipped log lagged: the third replica's log
    /// brings back what the object store had not received yet.
    #[tokio::test]
    async fn a_survivors_log_extends_the_shipped_log() {
        let store = Store::open("memory:///").unwrap();
        shipped(&store, 1, 4).await;
        let dir = survivor(1, 9).await;
        let r = with_survivor(&store, 7, dir.path()).await.unwrap();
        assert_eq!((r.last, r.replayed, r.from_survivor), (9, 4, 5));
        // Nothing shipped at all: the survivor alone restores the shard.
        let empty = Store::open("memory:///").unwrap();
        let r = with_survivor(&empty, 7, dir.path()).await.unwrap();
        assert_eq!((r.last, r.from_survivor), (9, 9));
    }

    #[tokio::test]
    async fn a_survivor_behind_the_shipped_log_adds_nothing() {
        let store = Store::open("memory:///").unwrap();
        shipped(&store, 1, 6).await;
        let dir = survivor(1, 3).await;
        let r = with_survivor(&store, 7, dir.path()).await.unwrap();
        assert_eq!((r.last, r.from_survivor), (6, 0));
    }

    /// Another shard's (or a lost incarnation's) log never joins this one.
    #[tokio::test]
    async fn a_survivor_whose_log_differs_at_the_join_is_refused() {
        let store = Store::open("memory:///").unwrap();
        shipped(&store, 2, 4).await;
        let dir = survivor(1, 9).await;
        let error = with_survivor(&store, 7, dir.path()).await.unwrap_err();
        assert!(
            error.to_string().contains("not this shard's log"),
            "{error}"
        );
        let error = with_survivor(&store, 7, tempfile::tempdir().unwrap().path())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("holds no node"), "{error}");
    }

    #[tokio::test]
    async fn a_newer_survivor_snapshot_must_join_the_shipped_log() {
        use openraft::storage::RaftLogStorage;

        let store = Store::open("memory:///").unwrap();
        shipped(&store, 2, 4).await;
        let dir = survivor(1, 9).await;
        survivor_snapshot(dir.path(), 1, 7);
        let error = with_survivor(&store, 7, dir.path()).await.unwrap_err();
        assert!(
            error.to_string().contains("not this shard's log"),
            "{error}"
        );

        let store = Store::open("memory:///").unwrap();
        shipped(&store, 1, 4).await;
        let restored = with_survivor(&store, 7, dir.path()).await.unwrap();
        assert_eq!((restored.last, restored.from_survivor), (9, 2));

        // After local compaction removes the overlap, the snapshot alone
        // cannot establish ancestry with the object store's shipped tip.
        let mut wal = crate::wal::Wal::open(dir.path().join("wal")).unwrap();
        wal.purge(crate::wal::tests::entry(1, 7).log_id)
            .await
            .unwrap();
        let error = with_survivor(&store, 7, dir.path()).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("snapshot ancestry cannot be verified"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_survivor_never_joins_a_point_in_time_restore() {
        let store = Store::open("memory:///").unwrap();
        shipped(&store, 1, 4).await;
        let dir = survivor(1, 9).await;
        let target = tempfile::tempdir().unwrap();
        let members = BTreeMap::from([(1, "127.0.0.1:1".to_owned())]);
        let local = BTreeMap::from([(1, target.path().join("n1"))]);
        let error = rebuild(&store, 7, &members, &local, Some(1), Some(dir.path()))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("point in time"), "{error}");
    }

    #[test]
    fn a_rebuild_fences_every_epoch_the_lost_incarnation_handed_out() {
        let mut state = ShardState::default();
        let mut session = crate::state::SessionState::default();
        session.authority.fence = 7;
        session.authority.holder = Some(crate::authority::Holder {
            name: "exec-1".into(),
            node: 1,
            fence: 7,
            expires_ms: i64::MAX,
        });
        let id = everruns::SessionId::new();
        state.sessions.insert(id, session);
        renew(&mut state, 3);
        let a = &state.sessions[&id].authority;
        assert_eq!(state.incarnation, 3);
        assert_eq!(a.fence, 7 + FENCE_GAP);
        assert!(a.holder.is_none());
    }
}

#[cfg(test)]
mod event_custody_renew_tests {
    use super::*;
    #[test]
    fn rebuild_rebinds_only_pending_tagged_pointers_and_drops_old_seal() {
        let id = SessionId::new();
        let mut state = ShardState::default();
        state.sessions.insert(
            id,
            SessionState {
                branch: 8,
                placement: crate::state::Placement::Frozen,
                revert_pending: Some(9),
                ..Default::default()
            },
        );
        for history_branch in [Some(8), None] {
            state.feed.push(
                20,
                "org",
                1,
                crate::dp::Record::Events {
                    session_id: id.to_string(),
                    from: 1,
                    to: 1,
                    types: vec!["input.message".into()],
                    history_branch,
                    custody: None,
                },
            );
        }
        state.feed.custody = Some(crate::event_custody::Seal {
            start: (20, 0),
            through: (20, 1),
            manifest_sha256: "a".repeat(64),
        });
        renew(&mut state, 3);
        let branch = state.sessions[&id].branch;
        assert_ne!(branch, 8);
        assert!(state.feed.custody.is_none());
        assert!(state.sessions[&id].revert_pending.is_none());
        assert_eq!(state.sessions[&id].placement, crate::state::Placement::Live);
        assert!(
            matches!(&state.feed.records[0].record,crate::dp::Record::Events{history_branch:Some(b),..} if *b==branch)
        );
        assert!(matches!(
            &state.feed.records[1].record,
            crate::dp::Record::Events {
                history_branch: None,
                ..
            }
        ));
    }
}

#[cfg(test)]
mod bootstrap_tests;

mod survivor_base;

#[cfg(test)]
mod tail_tests;

#[cfg(test)]
mod workspace_tests;
