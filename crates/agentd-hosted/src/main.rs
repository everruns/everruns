//! Everruns deployment entry point; generic installations use `agentd`.
#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    everruns_agentd::cli::run(everruns_agentd_hosted::configured_host().await?).await
}
