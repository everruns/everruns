//! Offline stock transfer: no host/provider composition and no executor.
use super::Mode;

use clap::Args;
use std::path::PathBuf;

#[derive(Args)]
pub(super) struct Recover {
    #[arg(long)]
    data_root: PathBuf,
    #[arg(long)]
    donor: PathBuf,
    #[arg(long)]
    capture: PathBuf,
    #[arg(long)]
    expected_incarnation: u64,
    #[arg(long)]
    max_body_bytes: u64,
    #[arg(long)]
    at_ms: Option<i64>,
}

#[derive(Args)]
pub(super) struct Preserve {
    #[arg(long, default_value = "/data")]
    data_root: PathBuf,
    #[arg(long)]
    operation: uuid::Uuid,
}

#[derive(Args)]
pub(super) struct Migrate {
    #[arg(long, default_value = "/data")]
    data_root: PathBuf,
    #[arg(long)]
    operation: uuid::Uuid,
    #[arg(long)]
    archive_every_secs: u64,
    #[arg(long)]
    max_body_bytes: u64,
    #[arg(long)]
    max_cache_bytes: u64,
    /// Resume only the exact journalled, still-unstarted handoff.
    #[arg(long)]
    resume: bool,
}

pub(super) async fn run(command: Mode) -> anyhow::Result<()> {
    if let Mode::PreserveStockPreparation(Preserve {
        data_root,
        operation,
    }) = command
    {
        crate::NativePrimary::preserve_stock_preparation(&data_root, operation)
            .map_err(|_| anyhow::anyhow!("stock preservation refused; retain every original and inspect the owned preparation"))?;
        println!(
            "{}",
            serde_json::json!({"operation":operation,"preserved":true,"writer_started":false,"data_deleted":false})
        );
        return Ok(());
    }
    if let Mode::RecoverStock(Recover {
        data_root,
        donor,
        capture,
        expected_incarnation,
        max_body_bytes,
        at_ms,
    }) = command
    {
        let receipt=crate::NativePrimary::recover_stock(&data_root,&donor,&capture,
            expected_incarnation,max_body_bytes,at_ms).await.map_err(|_|anyhow::anyhow!(
                "stock cold recovery refused; preserve donor and preparation for the recovery runbook"))?;
        println!("{}", serde_json::to_string(&receipt)?);
        return Ok(());
    }
    let Mode::MigrateStock(Migrate {
        data_root,
        operation,
        archive_every_secs,
        max_body_bytes,
        max_cache_bytes,
        resume,
    }) = command
    else {
        anyhow::bail!("expected stock migration command")
    };
    // Storage/parser errors can contain object names or values. Do not print
    // their chains in a shared operational log. All state is preserved on error.
    let receipt = crate::NativePrimary::migrate_stock(
        &data_root,
        operation,
        archive_every_secs,
        max_body_bytes,
        max_cache_bytes,
        resume,
    )
    .await
    .map_err(|_| {
        anyhow::anyhow!(
            "stock migration refused; preserve the owned preparation and use the recovery runbook"
        )
    })?;
    println!("{}", serde_json::to_string(&receipt)?);
    Ok(())
}

#[cfg(test)]
mod tests;
