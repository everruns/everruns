//! One explicit bounded read of the already-restored private legacy donor.
//! No production transport, new restore, Node, executor or activation. This
//! observes historical roots; an archive boundary is not the missing original
//! committed final-tail witness and must never be reported as one.
use crate::storage::replay_manifest::retained::{ReadBudget, ReplayBudget, observe_applied};
use crate::{restore::ShippedTip, store::Store};
use std::{
    fs::{File, OpenOptions},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::PathBuf,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_actual_current_generation_history_has_complete_applied_pack_roots() {
    let Some(root) = std::env::var_os("EVERRUNS_OFFLINE_HISTORY_ROOT") else {
        return;
    };
    let root = PathBuf::from(root)
        .canonicalize()
        .expect("private history root");
    let meta = std::fs::symlink_metadata(&root).expect("private history metadata");
    assert!(meta.is_dir() && !meta.file_type().is_symlink() && meta.mode() & 0o077 == 0);
    let verify_referents =
        std::env::var("EVERRUNS_OFFLINE_HISTORY_VERIFY_REFERENTS").is_ok_and(|v| v == "1");
    let receipt = root.join(if verify_referents {
        "actual-legacy-history-roots-and-referents-completed.json"
    } else {
        "actual-legacy-history-roots-completed.json"
    });
    if verify_referents {
        assert!(
            root.join("actual-legacy-history-roots-completed.json")
                .exists(),
            "reuse the original observed baseline"
        );
    }
    assert!(
        !receipt.exists(),
        "completed historical observation must not be repeated"
    );
    let view = root.join("legacy-current-exact-view");
    assert!(
        view.is_dir() && !view.join(".native-store-id").exists() && !view.join(".custody").exists()
    );
    let cohort: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("current-primary-exact-view-receipt.json"))
            .expect("owned donor receipt"),
    )
    .expect("owned donor receipt shape");
    assert_eq!(cohort["complete"], true, "donor restore is not complete");
    let store = Store::open(
        url::Url::from_directory_path(&view)
            .expect("offline donor URI")
            .as_str(),
    )
    .expect("offline donor store");
    let mut copies = store
        .snapshot_copies(0)
        .await
        .unwrap_or_else(|_| panic!("offline history metadata failed"));
    assert!(
        !copies.is_empty() && copies.len() <= 512,
        "offline history archive budget"
    );
    copies.sort_by_key(|copy| (copy.inc, copy.index));
    let incarnation = copies.last().unwrap().inc;
    assert!(
        copies.iter().all(|copy| copy.inc == incarnation),
        "older lineage requires a separate qualified witness"
    );
    let diagnostic = std::env::var("EVERRUNS_OFFLINE_HISTORY_DIAGNOSTIC_INDEX")
        .ok()
        .map(|v| v.parse::<u64>().expect("numeric diagnostic index"));
    assert!(
        !(verify_referents && diagnostic.is_some()),
        "referent qualification requires the whole window"
    );
    let first = if let Some(index) = diagnostic {
        copies
            .iter()
            .filter(|c| c.index < index)
            .max_by_key(|c| c.index)
            .expect("diagnostic requires a preceding existing archive")
            .clone()
    } else {
        copies.first().unwrap().clone()
    };
    let last = copies.last().unwrap().clone();
    let started = std::time::Instant::now();

    println!(
        "{}",
        serde_json::json!({"kind":"offline-history-phase","phase":"applied-root-observation-start","archives":copies.len(),"production_io":0})
    );
    let observed = observe_applied(
        &store,
        0,
        &first,
        ShippedTip {
            incarnation,
            last_index: last.index,
        },
        ReadBudget {
            replay: ReplayBudget {
                entries: 2_000_000,
                references: 2_000_000,
                commands: 8_000_000,
                encoded_bytes: 8 << 30,
                assembly_bytes: 128 << 20,
                pages: 131_072,
            },
            ranges: 65_536,
            rows: 2_000_000,
            wal_bytes: 4 << 30,
            snapshot_bytes: 1 << 30,
            // The whole-window pass used 7 lists / 55,120,388 B.
            // A metadata inventory found a valid 50,124,342 B list, so
            // retain the existing 64 MiB per-object loader ceiling.
            // Whole-window I/O is finite; this is not a memory allocation.
            workspace_bytes: 2 << 30,
            workspace_objects: 65_536,
            workspace_object_bytes: 64 << 20,
        },
    )
    .await
    .unwrap_or_else(|error| {
        if let Some(failure) = error.downcast_ref::<crate::storage::replay_manifest::retained::SourceFailure>() {
            panic!("bounded actual applied historical root observation failed ({}) at_index={}; no partial closure accepted", failure.class(), failure.index());
        }
        // Unclassified decoder/storage errors may contain private input.
        panic!("bounded actual applied historical root observation failed before a classified entry; no partial closure accepted")
    });
    assert!(observed.last_index >= last.index);
    if diagnostic.is_some() {
        println!(
            "{}",
            serde_json::json!({"kind":"offline-targeted-historical-diagnostic", "complete":true,"whole_window_qualified":false,"production_io":0,"elapsed_ms":started.elapsed().as_millis()})
        );
        return;
    }
    let verified_referents = if verify_referents {
        Some(super::super::catalog::legacy_history::verified_roots(&store,&observed).unwrap_or_else(|_|panic!("actual historical dependency durability verification failed; private names suppressed")).len())
    } else {
        None
    };
    let base = observed
        .base_roots
        .as_ref()
        .expect("whole applied base roots");
    let base_packs = base.packs.len();
    let base_segments = base.legacy_segments.len();
    let entry_pack_occurrences: usize = observed.roots.iter().map(|r| r.packs.len()).sum();
    let entry_segment_occurrences: usize =
        observed.roots.iter().map(|r| r.legacy_segments.len()).sum();
    let wal_bytes: u64 = observed.ranges.iter().map(|r| r.bytes).sum();
    let value = serde_json::json!({"version":1,"scope":"existing-private-legacy-donor-pack-and-segment-root-observation-only","complete":true,
        "production_io":0,"nodes_started":0,"verified_physical_referents":verified_referents,"executors_started":0,"archives":copies.len(),"incarnation":incarnation,
        "selected_ranges":observed.ranges.len(),"selected_wal_bytes":wal_bytes,"observed_entries":observed.roots.len(),
        "base_pack_references":base_packs,"base_legacy_segment_references":base_segments,
        "entry_pack_reference_occurrences":entry_pack_occurrences,"entry_legacy_segment_reference_occurrences":entry_segment_occurrences,
        "historical_prefix_through_latest_archived_boundary_verified":true,"original_final_committed_tip_witness":false,
        "migration_or_activation_qualified":false,"manifest_pages_consumed":observed.manifest_pages_consumed,"base_protocol":observed.base_protocol,"last_protocol":observed.last_protocol,"workspace_objects_read":observed.workspace_objects_read,"workspace_bytes_read":observed.workspace_bytes_read,"elapsed_ms":started.elapsed().as_millis()});
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(receipt)
        .expect("private root observation receipt");
    file.write_all(&serde_json::to_vec_pretty(&value).unwrap())
        .expect("private aggregate write");
    file.sync_all().expect("private aggregate sync");
    File::open(&root).unwrap().sync_all().unwrap();
    println!("{value}");
}
