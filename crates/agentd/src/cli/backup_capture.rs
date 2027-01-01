//! Metadata-only entry point. The host guard must acquire a shared lease before
//! calling this and retain/inherit it through every copier. Overlapping shared
//! leases avoid an unlocked handoff without an IPC capability-transfer protocol.
use super::Mode;

pub(super) async fn run(command: Mode) -> anyhow::Result<()> {
    let Mode::CaptureBackup {
        store,
        output,
        max_catalog_bytes,
    } = command
    else {
        anyhow::bail!("expected native backup capture command");
    };
    let primary = crate::NativePrimary::open(&store)?;
    let capture = primary.capture_backup(&output, max_catalog_bytes).await?;
    capture.check()?;
    println!(
        "{}",
        serde_json::json!({
            "kind": "native-catalogue-capture",
            "writer_version": primary.writer_version(),
            "catalogue_bytes": capture.receipt.catalog_bytes,
            "complete_backup": false,
        })
    );
    Ok(())
}

#[cfg(test)]
mod tests;
