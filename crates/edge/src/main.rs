//! `everruns-edge`: the platform edge router on its own.
//!
//! Decision (2026-12-31): the data plane image carries this small binary
//! beside `agentd`, not the whole Everruns server. Until now `agentd edge`
//! handed over to `everruns-server agentd edge`, which put the API server,
//! its UI assets' dependencies and the database layer into every shard image
//! for one routing role. The edge links nothing agentd does not already
//! (same crates, same features), so a release builds it in the agentd job
//! for one more link step, not another compile of agentd. All-in-one still
//! runs the edge in process through the same library (`cli::run_from`).

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    everruns_edge::cli::run_from(std::env::args_os()).await
}
