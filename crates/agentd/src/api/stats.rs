use super::*;

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Stats {
    pub shard: ShardId,
    pub node: NodeId,
    pub leader: Option<NodeId>,
    pub applied: u64,
    pub sessions: usize,
    pub active_turns: usize,
    pub running_here: usize,
    pub queued_inputs: usize,
    pub turns_completed: u64,
    /// Sessions whose events are all in the object store, none in memory.
    #[serde(default)]
    pub unloaded_sessions: usize,
    #[serde(default)]
    pub resident_events: usize,
    #[serde(default)]
    pub resident_mb: u64,
    #[serde(default)]
    pub rss_mb: u64,
    pub wal: crate::wal::WalStats,
    /// Raft log held in memory (not yet purged by a snapshot).
    #[serde(default)]
    pub wal_held_mb: u64,
    #[serde(default)]
    pub wal_resident_bytes: u64,
    /// Feed records waiting for the control plane, as the memory ledger
    /// counts them (`Feed::held_bytes`).
    #[serde(default)]
    pub feed_held_mb: u64,
    /// Feed records the control plane has not acknowledged yet.
    #[serde(default)]
    pub feed_pending: usize,
    /// The allocator's own figures, to tell live data from allocator
    /// overhead in what `resident_mb` and `wal_held_mb` do not cover.
    #[serde(default)]
    pub heap: crate::heap::Heap,
    /// Nominal collection backing/counts; not an additive heap attribution.
    #[serde(default)]
    pub state_memory: crate::state_memory::StateMemory,
    /// The container's memory less inactive file pages, and its limit
    /// (`memwatch.rs`); 0 outside a cgroup v2 container.
    #[serde(default)]
    pub container_mb: u64,
    #[serde(default)]
    pub container_limit_mb: u64,
    /// Restarts that followed a run at the memory limit, across restarts.
    #[serde(default)]
    pub oom_kills: u64,
    pub metrics: crate::metrics::MetricsReport,
}

pub(super) async fn stats(State(node): State<Arc<Node>>) -> Result<Json<Stats>, StatusCode> {
    // One guard for every read here: two temporary reads in one expression
    // deadlock the fair lock when a write queues between them (CI soak).
    let (
        sessions,
        active_turns,
        queued_inputs,
        turns_completed,
        unloaded_sessions,
        feed,
        state_memory,
    ) = {
        let state = node.shared.state.read();
        (
            state.sessions.len(),
            state.sessions.values().filter(|s| s.turn_running()).count(),
            state.sessions.values().map(|s| s.queued()).sum(),
            state.sessions.values().map(|s| s.turns_completed()).sum(),
            state
                .sessions
                .values()
                .filter(|s| s.events.is_empty() && s.offloaded > 0)
                .count(),
            (
                node.feed_undelivered(state.feed.records.len()),
                state.feed.held_bytes() >> 20,
            ),
            crate::state_memory::StateMemory::of(&state),
        )
    };
    let (resident_bytes, resident_events) = node.shared.resident();
    let sampled = node.wal.diagnostics().await;
    let wal = sampled.map_err(diagnostics_unavailable)?;
    Ok(Json(Stats {
        shard: node.cfg.shard,
        node: node.cfg.node_id,
        leader: node.leader(),
        applied: *node.shared.applied.borrow(),
        sessions,
        active_turns,
        running_here: node.running_count(),
        queued_inputs,
        turns_completed,
        unloaded_sessions,
        resident_events,
        resident_mb: resident_bytes / (1024 * 1024),
        rss_mb: rss_mb(),
        wal: wal.stats,
        wal_held_mb: wal.resident_bytes >> 20,
        wal_resident_bytes: wal.resident_bytes,
        feed_held_mb: feed.1,
        feed_pending: feed.0,
        heap: crate::heap::heap(),
        state_memory,
        container_mb: crate::memwatch::working().0 >> 20,
        container_limit_mb: crate::memwatch::working().1 >> 20,
        oom_kills: crate::memwatch::oom_kills(),
        metrics: node.metrics.report(),
    }))
}
