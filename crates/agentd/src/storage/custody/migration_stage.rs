//! Initial-base qualification only. Selection/encoding is not permission to
//! adopt a legacy namespace, activate a registry or forget ambiguous work.
use super::{catalog::Catalog, publication, snapshot};
use crate::{restore_points::SnapshotCopy, state::ShardState, store::Store};

pub(super) async fn stage_initial_base(
    catalog: &Catalog,
    store: &Store,
    state: &ShardState,
    owner: uuid::Uuid,
    max_body: u64,
) -> anyhow::Result<SnapshotCopy> {
    anyhow::ensure!(
        state.last_applied.is_some() && state.parts.is_empty(),
        "initial migration base needs an exact boundary and no partial assemblies"
    );
    let gate = catalog.acquire().await?;
    let context = snapshot::prepare(&gate, 0, state, 65_536, 4096, 64 << 20)?;
    let meta = crate::sm::Meta {
        last_log_id: state.last_applied,
        last_membership: state.membership.clone(),
        snapshot_id: owner.to_string(),
    };
    // No renewal: a quiesced storage migration must preserve epochs, branch,
    // schedule ownership and the active protocol. Source exclusion, registry
    // handoff, history routing, cache seeding and backup rebind are separate.
    let captured = context.write_scratch(gate, &meta, max_body)?;
    publication::snapshot(catalog, store, captured).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::{
        os::unix::fs::{MetadataExt, PermissionsExt},
        path::PathBuf,
    };
    struct Count(u64);
    impl std::io::Write for Count {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_add(b.len() as u64)
                .filter(|n| *n <= 64 << 20)
                .ok_or_else(|| std::io::Error::other("bounded comparison object exceeds 64MiB"))?;
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    fn value<T: serde::Serialize>(v: &T) -> serde_json::Value {
        serde_json::to_writer(&mut Count(0), v).expect("comparison bound");
        serde_json::to_value(v).expect("comparison value")
    }
    fn same_state(a: &ShardState, b: &ShardState) {
        // Exhaustive on purpose: a new state field must extend this proof.
        let ShardState {
            last_applied: _,
            membership: _,
            active_protocol_version: _,
            incarnation: _,
            clock_ms: _,
            sessions: _,
            schedule_inventory: _,
            registry_revision: _,
            forwarded: _,
            directory: _,
            shards: _,
            draining: _,
            retired: _,
            slots: _,
            sealed: _,
            definitions: _,
            allowances: _,
            orgs: _,
            feed: _,
            parts: _,
            deleted: _,
            directory_deleted: _,
            deleted_history: _,
            deleted_discard: _,
            importing: _,
            turns_finished: _,
        } = a;
        assert!(
            a.sessions.len() == b.sessions.len(),
            "session count differs"
        );
        for (id, left) in &a.sessions {
            same_session(
                left,
                b.sessions.get(id).expect("session missing after readback"),
            );
        }
        same_non_session_fields(a, b);
    }
    fn same_session(left: &crate::state::SessionState, right: &crate::state::SessionState) {
        let mut left = value(left);
        let mut right = value(right);
        // Only finalizing is an unordered set. Event, workspace operation,
        // receipt and schedule history remain strictly ordered.
        for v in [&mut left, &mut right] {
            if let Some(serde_json::Value::Array(set)) =
                v.get_mut("authority").and_then(|a| a.get_mut("finalizing"))
            {
                set.sort_by_key(|v| v.to_string());
            }
        }
        assert!(
            left == right,
            "session payload differs after sealed native readback"
        );
    }
    fn same_non_session_fields(a: &ShardState, b: &ShardState) {
        macro_rules! fields {($($field:ident),*)=>{$(assert!(value(&a.$field)==value(&b.$field),concat!(stringify!($field)," differs after readback"));)*};}
        fields!(
            last_applied,
            membership,
            active_protocol_version,
            incarnation,
            clock_ms,
            schedule_inventory,
            registry_revision,
            forwarded,
            directory,
            shards,
            draining,
            retired,
            slots,
            sealed,
            definitions,
            allowances,
            orgs,
            feed,
            parts,
            deleted_history
        );
        assert!(
            a.deleted == b.deleted
                && a.directory_deleted == b.directory_deleted
                && a.importing == b.importing,
            "replicated tombstone/import sets differ"
        );
    }
    /// Only the already verified, encrypted off-host copy. Never starts a Node
    /// or exposes the staged catalogue as a serving profile.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn offline_actual_legacy_state_can_stage_and_read_back_a_sealed_native_base() {
        let Some(root) = std::env::var_os("EVERRUNS_OFFLINE_MIGRATION_STAGE_ROOT") else {
            return;
        };
        let root = PathBuf::from(root).canonicalize().unwrap();
        assert!(root.metadata().unwrap().mode() & 0o077 == 0);
        let current =
            std::env::var("EVERRUNS_OFFLINE_MIGRATION_STAGE_COHORT").as_deref() == Ok("current");
        let source_dir = if current {
            let receipt: serde_json::Value = serde_json::from_slice(
                &std::fs::read(root.join("current-primary-exact-view-receipt.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(receipt["complete"], true);
            root.join("legacy-current-exact-view")
        } else {
            let receipt: serde_json::Value = serde_json::from_slice(
                &std::fs::read(root.join("full-restore-receipt.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(receipt["returncode"], 0);
            root.join("legacy-full")
        };
        let source =
            Store::open(url::Url::from_directory_path(source_dir).unwrap().as_str()).unwrap();
        let mut expected = crate::restore::state_at(&source, 0, None)
            .await
            .unwrap()
            .state;
        assert!(
            expected.parts.is_empty(),
            "no partial command may be silently excluded"
        );
        let clone_receipt: serde_json::Value = serde_json::from_slice(
            &std::fs::read(root.join(if current {
                "native-current-stage-cow-receipt.json"
            } else {
                "native-stage-cow-receipt.json"
            }))
            .expect("completed copy receipt required"),
        )
        .unwrap();
        assert_eq!(
            clone_receipt["complete"], true,
            "never stage from a partial data clone"
        );
        assert_eq!(clone_receipt["source_preserved"], true);
        assert_eq!(clone_receipt["production_io"], 0);
        let target = root.join(if current {
            "native-current-stage-data"
        } else {
            "native-stage-data"
        });
        assert!(target.is_dir());
        assert!(
            !target.join("shards").exists(),
            "target must contain only the independently COW-cloned data, not old history"
        );
        let catalog = Catalog::create(&target.join(".custody"))
            .unwrap()
            .scoped(0, expected.incarnation);
        catalog.initialize_profile(2).unwrap();
        std::fs::write(
            target.join(".native-preparation-pending"),
            b"isolated-unregistered-qualification-only",
        )
        .unwrap();
        let store = Store::open(url::Url::from_directory_path(&target).unwrap().as_str())
            .unwrap()
            .with_archive_encoding(crate::store::ArchiveEncoding::Zstd)
            .unwrap();
        if current {
            let imported = super::super::migration_metadata::import(&catalog, &store)
                .await
                .expect("current backup metadata import failed; details remain private");
            println!(
                "{}",
                serde_json::json!({"kind":"offline-current-metadata-import","pins":imported.pins,"indexes":imported.indexes,"manifests":imported.manifests,"metadata_bytes":imported.metadata_bytes,"activation":false})
            );
        }
        expected.share_definitions();
        let started = std::time::Instant::now();
        let copy = stage_initial_base(&catalog, &store, &expected, uuid::Uuid::new_v4(), 1 << 30)
            .await
            .expect("native initial base stage failed; inspect private evidence");
        let decoded = store
            .read_snapshot_state(&copy)
            .await
            .expect("native staged readback");
        expected.resolve_definitions();
        same_state(&expected, &decoded);
        use object_store::ObjectStoreExt;
        let bytes = store.inner.head(&copy.key).await.unwrap().size;
        println!(
            "{}",
            serde_json::json!({"kind":"offline-sealed-native-initial-base","cohort_current":current,"sessions":decoded.sessions.len(),"last_index":decoded.last_applied.unwrap().index,"incarnation":decoded.incarnation,"protocol":decoded.active_protocol_version(),"compressed_bytes":bytes,"elapsed_ms":started.elapsed().as_millis(),"all_serialized_fields_compared":true,"activation":false,"executors_started":false})
        );
    }
    fn clone_offline_history_data(
        source: &std::path::Path,
        target: &std::path::Path,
    ) -> super::super::migration_clone::TreeCopy {
        let started = std::time::Instant::now();
        let result = super::super::migration_clone::cow_tree_into(
            source,
            target,
            &["shards"],
            200_000,
            200 << 30,
        );
        if let Err(error) = &result {
            let reason = match error.to_string().as_str() {
                "migration tree bounds or target invalid" => "bounds_or_target",
                "migration tree target must be private and owned" => "private_target",
                "nested migration target must be explicitly excluded at source root" => {
                    "nested_target"
                }
                "custody requires a qualified native local filesystem; remote/NFS is not enabled" => {
                    "filesystem"
                }
                "migration tree must stay on the qualified volume" => "volume",
                "migration directory bound exceeded" => "directory_bound",
                "migration directory is not a real directory" => "directory_type",
                "migration tree contains a symlink" => "symlink",
                "migration tree contains a nonregular object" => "object_type",
                "migration file bound exceeded" => "file_bound",
                "migration logical-byte bound exceeded" => "byte_bound",
                "migration source changed during open" => "source_open_changed",
                "migration object name is not UTF-8" => "name_encoding",
                "migration directory changed; no stable source selection" => "directory_changed",
                "migration target directory must be owned and private" => "file_target_owner",
                "migration COW requires a regular source on the target volume" => {
                    "file_volume_or_type"
                }
                "COW unexpectedly aliases the source inode" => "clone_identity",
                "migration source changed while cloning" => "source_clone_changed",
                "owned COW clone changed before writable open" => "clone_open_changed",
                _ => "other",
            };
            println!(
                "{}",
                serde_json::json!({"kind":"offline-historical-clone-refused","reason":reason,
                "io_errno":error.downcast_ref::<std::io::Error>().and_then(std::io::Error::raw_os_error)})
            );
        }
        let copied = result
            .unwrap_or_else(|_| panic!("offline historical data clone; input details suppressed"));
        println!(
            "{}",
            serde_json::json!({"kind":"offline-historical-cow-complete","files":copied.files,"directories":copied.directories,"logical_bytes":copied.logical_bytes,"elapsed_ms":started.elapsed().as_millis(),"payload_bytes_read":0,"production_io":0})
        );
        copied
    }

    #[test]
    fn offline_actual_legacy_cow_copy_is_bounded() {
        let Some(root) = std::env::var_os("EVERRUNS_OFFLINE_HISTORICAL_NATIVE_ROOT") else {
            return;
        };
        let root = PathBuf::from(root).canonicalize().unwrap();
        let receipt: serde_json::Value = serde_json::from_slice(
            &std::fs::read(root.join("current-primary-exact-view-receipt.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(receipt["complete"], true);
        assert_eq!(receipt["production_io"], 0);
        let target = tempfile::Builder::new()
            .prefix("historical-native-cow-")
            .tempdir_in(&root)
            .unwrap();
        std::fs::set_permissions(target.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let copy =
            clone_offline_history_data(&root.join("legacy-current-exact-view"), target.path());
        println!(
            "{}",
            serde_json::json!({"kind":"offline-historical-clone","files":copy.files,"directories":copy.directories,"logical_bytes":copy.logical_bytes,"production_io":0,"payload_bytes_read":0})
        );
    }

    /// One point from the already restored immutable cohort. This qualifies
    /// content conversion, not a live historical selector or writer authority.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn offline_actual_legacy_historical_point_stages_a_sealed_native_base() {
        fn safe<T, E>(result: Result<T, E>, label: &str) -> T {
            result.unwrap_or_else(|_| panic!("{label}; input details suppressed"))
        }
        let Some(root) = std::env::var_os("EVERRUNS_OFFLINE_HISTORICAL_NATIVE_ROOT") else {
            return;
        };
        let root = safe(PathBuf::from(root).canonicalize(), "offline root");
        assert!(safe(root.metadata(), "offline metadata").mode() & 0o077 == 0);
        let receipt: serde_json::Value = safe(
            serde_json::from_slice(&safe(
                std::fs::read(root.join("current-primary-exact-view-receipt.json")),
                "offline cohort receipt",
            )),
            "offline cohort receipt encoding",
        );
        assert_eq!(receipt["complete"], true);
        assert_eq!(receipt["production_io"], 0);
        let source_dir = root.join("legacy-current-exact-view");
        let uri = safe(url::Url::from_directory_path(&source_dir), "offline URI");
        let source = safe(Store::open(uri.as_str()), "offline source");
        let newest = safe(
            crate::restore::state_at(&source, 0, None).await,
            "offline newest prefix",
        );
        let protocol = newest.state.active_protocol_version();
        let cutoff = newest.state.clock_ms.checked_sub(3 * 3_600_000).unwrap();
        drop(newest);
        let mut selected = safe(
            crate::restore::state_at(&source, 0, Some(cutoff)).await,
            "offline historical prefix",
        );
        assert!(
            selected.from.is_some(),
            "a real retained historical base is required"
        );
        assert!(selected.state.clock_ms <= cutoff);
        assert_eq!(
            selected.state.active_protocol_version(),
            protocol,
            "cross-protocol migration needs a separate forward-conversion proof"
        );
        assert!(
            selected.state.parts.is_empty(),
            "partial history needs the owned recovery path"
        );
        let reuse = std::env::var("EVERRUNS_OFFLINE_REUSE_HISTORICAL_COW").as_deref() == Ok("1");
        let cleanup = if reuse {
            None
        } else {
            Some(safe(
                tempfile::Builder::new()
                    .prefix("historical-native-working-")
                    .tempdir_in(&root),
                "offline working directory",
            ))
        };
        let (target, copy) = if reuse {
            // Local qualification only: bind the completed COW scratch left by
            // this owned, timed-out experiment. This is NOT a production resume
            // or activation receipt and never bypasses metadata/referent checks.
            let saved: serde_json::Value = safe(
                serde_json::from_slice(&safe(
                    std::fs::read(root.join("historical-native-working-qualified.json")),
                    "owned COW receipt",
                )),
                "owned COW receipt encoding",
            );
            assert_eq!(saved["scope"], "owned-offline-fixture-only");
            assert_eq!(saved["source_snapshot"], receipt["source_snapshot"]);
            assert_eq!(saved["source_preserved"], true);
            assert_eq!(saved["production_io"], 0);
            let leaf = saved["target_leaf"].as_str().unwrap();
            assert!(leaf.starts_with("historical-native-working-") && !leaf.contains('/'));
            let target = root.join(leaf);
            let meta = safe(std::fs::symlink_metadata(&target), "owned COW target");
            assert!(meta.is_dir() && !meta.file_type().is_symlink() && meta.mode() & 0o077 == 0);
            assert_eq!(meta.dev(), saved["target_device"].as_u64().unwrap());
            assert_eq!(meta.ino(), saved["target_inode"].as_u64().unwrap());
            assert_eq!(
                safe(
                    std::fs::read(target.join(".native-preparation-pending")),
                    "owned COW pending"
                ),
                b"isolated-historical-conversion-only"
            );
            assert!(
                !target.join("shards").exists(),
                "never reuse a selected historical base"
            );
            let bytes = safe(
                std::fs::read(root.join("local-checks/native-real-history-tree-fsync.log")),
                "owned COW guard log",
            );
            assert_eq!(
                hex::encode(Sha256::digest(bytes)),
                saved["guard_log_sha256"].as_str().unwrap()
            );
            let copy = super::super::migration_clone::TreeCopy {
                files: saved["cow_complete"]["files"].as_u64().unwrap(),
                directories: saved["cow_complete"]["directories"].as_u64().unwrap(),
                logical_bytes: saved["cow_complete"]["logical_bytes"].as_u64().unwrap(),
            };
            println!(
                "{}",
                serde_json::json!({"kind":"owned-offline-completed-cow-reused","files":copy.files,"logical_bytes":copy.logical_bytes,"production_resume_claim":false,"production_io":0})
            );
            (target, copy)
        } else {
            let target = cleanup.as_ref().unwrap().path().to_path_buf();
            safe(
                std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o700)),
                "offline private working directory",
            );
            let copy = clone_offline_history_data(&source_dir, &target);
            (target, copy)
        };
        let catalog = if reuse {
            let catalog = safe(
                Catalog::open(&target.join(".custody")),
                "owned COW catalogue reopen",
            );
            safe(catalog.require_profile(2), "owned COW profile");
            safe(
                catalog.require_import_target(),
                "owned COW remains unregistered",
            );
            catalog
        } else {
            let catalog = safe(
                Catalog::create(&target.join(".custody")),
                "offline catalogue",
            );
            safe(catalog.initialize_profile(2), "offline profile");
            safe(
                std::fs::write(
                    target.join(".native-preparation-pending"),
                    b"isolated-historical-conversion-only",
                ),
                "offline pending marker",
            );
            catalog
        }
        .scoped(0, selected.state.incarnation);
        let uri = safe(url::Url::from_directory_path(&target), "offline target URI");
        let store = safe(
            safe(Store::open(uri.as_str()), "offline target")
                .with_archive_encoding(crate::store::ArchiveEncoding::Zstd),
            "offline target codec",
        );
        safe(
            super::super::migration_metadata::import(&catalog, &store).await,
            "offline metadata import",
        );
        selected.state.share_definitions();
        let started = std::time::Instant::now();
        let archived = safe(
            stage_initial_base(
                &catalog,
                &store,
                &selected.state,
                uuid::Uuid::new_v4(),
                1 << 30,
            )
            .await,
            "offline historical archive",
        );
        let decoded = safe(
            store.read_snapshot_state(&archived).await,
            "offline historical readback",
        );
        selected.state.resolve_definitions();
        same_state(&selected.state, &decoded);
        use object_store::ObjectStoreExt;
        let compressed = safe(
            store.inner.head(&archived.key).await,
            "offline archive metadata",
        )
        .size;
        println!(
            "{}",
            serde_json::json!({"kind":"offline-real-historical-native-conversion",
            "requested_age_ms":3 * 3_600_000,"point_ms":cutoff,"state_clock_ms":decoded.clock_ms,
            "incarnation":decoded.incarnation,"protocol":decoded.active_protocol_version(),
            "sessions":decoded.sessions.len(),"replayed":selected.replayed,"last_index":selected.last,
            "data_files_cow":copy.files,"data_logical_bytes_cow":copy.logical_bytes,
            "compressed_bytes":compressed,"archive_readback_elapsed_ms":started.elapsed().as_millis(),
            "all_serialized_fields_compared":true,"independent_final_tip_witness":false,
            "production_io":0,"executors_started":false,"activation":false})
        );
    }

    fn session_diff_categories(
        a: &ShardState,
        b: &ShardState,
        project_snapshot: bool,
    ) -> std::collections::BTreeMap<&'static str, u64> {
        let mut counts = std::collections::BTreeMap::new();
        for (id, left) in &a.sessions {
            let Some(right) = b.sessions.get(id) else {
                *counts.entry("missing_session").or_default() += 1;
                continue;
            };
            let mut left = if project_snapshot {
                value(&crate::sm::move_image(left))
            } else {
                value(left)
            };
            let mut right = if project_snapshot {
                value(&crate::sm::move_image(right))
            } else {
                value(right)
            };
            for v in [&mut left, &mut right] {
                if let Some(serde_json::Value::Array(set)) =
                    v.get_mut("authority").and_then(|v| v.get_mut("finalizing"))
                {
                    set.sort_by_key(|v| v.to_string());
                }
            }
            // Fixed schema labels only. Never print map keys, identifiers,
            // payloads, values, lengths of a particular session or errors.
            for field in [
                "record",
                "agent",
                "definition",
                "definition_ref",
                "next_definition",
                "created_ms",
                "offloaded",
                "segments",
                "events",
                "authority",
                "placement",
                "tenant",
                "generation",
                "moving_to",
                "revert_pending",
                "turn_start",
                "checkpoints",
                "files",
                "platform",
                "sqldb",
                "importing",
                "branch",
                "labels",
                "blobs",
                "mutation_revision",
                "mutable_projection",
                "mutable_baseline_revision",
                "mutable_catalog_size",
                "state_revision",
            ] {
                if left.get(field) != right.get(field) {
                    *counts.entry(field).or_default() += 1;
                }
            }
        }
        counts
    }

    /// Compare durable semantics, not a replica's optional resident caches.
    /// The event projection is the production snapshot projection. Workspaces
    /// are materialized from their hash-checked exact reference, never dropped
    /// or equated just because one replica chose to unload its list.
    async fn comparison_session(
        store: &Store,
        session: &crate::state::SessionState,
        materialize: bool,
    ) -> crate::state::SessionState {
        let mut projected = crate::sm::move_image(session);
        if materialize && projected.files.unloaded() {
            let list = projected
                .files
                .stored
                .clone()
                .expect("unloaded list reference");
            let stored = store
                .get_file_list(&list)
                .await
                .expect("comparison workspace must resolve exact durable list");
            assert!(
                projected.files.load(&list, stored),
                "comparison list changed"
            );
        }
        projected
    }
    async fn same_replayed_state(store: &Store, a: &ShardState, b: &ShardState) {
        assert!(
            a.sessions.len() == b.sessions.len(),
            "session count differs"
        );
        same_non_session_fields(a, b);
        for (id, left) in &a.sessions {
            let right = b.sessions.get(id).expect("session missing after replay");
            // Equal unloaded headers name the same immutable hash-checked list;
            // loading every equal idle workspace at once is unnecessary. Only
            // differing cache residency needs materialization, one pair at a time.
            let materialize = left.files.unloaded() != right.files.unloaded();
            let left = comparison_session(store, left, materialize).await;
            let right = comparison_session(store, right, materialize).await;
            same_session(&left, &right);
        }
    }

    #[tokio::test]
    async fn recovery_comparison_materializes_lists_without_hiding_mutations() {
        let store = Store::open("memory:///").unwrap();
        let id = everruns_contracts::typed_id::SessionId::new();
        let mut session = crate::state::SessionState::default();
        session.files.commit(
            "fixture-op".into(),
            vec![crate::files::Change::Put {
                path: "/fixture".into(),
                encoding: "utf-8".into(),
                content: crate::files::Content::Inline {
                    data: "original".into(),
                },
                size: 8,
                readonly: false,
                if_absent: false,
                expected: None,
            }],
            1,
        );
        let list = store
            .put_file_list(None, id, session.files.version, &session.files.to_store())
            .await
            .unwrap();
        assert!(session.files.record_stored(list));
        let mut loaded = ShardState::default();
        loaded.sessions.insert(id, session.clone());
        assert_eq!(session.files.unload(), 1);
        let mut unloaded = ShardState::default();
        unloaded.sessions.insert(id, session);
        assert_ne!(value(&loaded.sessions[&id]), value(&unloaded.sessions[&id]));
        same_replayed_state(&store, &loaded, &unloaded).await;
        let materialized = comparison_session(&store, &unloaded.sessions[&id], true).await;
        assert_eq!(
            materialized.files.entries,
            loaded.sessions[&id].files.entries
        );
        unloaded.sessions.insert(id, materialized);
        unloaded
            .sessions
            .get_mut(&id)
            .unwrap()
            .files
            .entries
            .get_mut("/fixture")
            .unwrap()
            .readonly = true;
        assert_ne!(
            value(&loaded.sessions[&id]),
            value(&unloaded.sessions[&id]),
            "real workspace differences must remain visible"
        );
    }

    /// Read only the already-restored off-host cohort. This is natural recorded
    /// traffic, not a new load test or any production read/provider operation.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn offline_actual_sparse_archive_replay_preserves_the_full_latest_state() {
        let Some(root) = std::env::var_os("EVERRUNS_OFFLINE_RECOVERY_ROOT") else {
            return;
        };
        let Some(hours) = std::env::var("EVERRUNS_OFFLINE_REPLAY_HOURS").ok() else {
            return;
        };
        let hours: u64 = hours.parse().unwrap();
        assert!((1..=12).contains(&hours));
        let root = PathBuf::from(root).canonicalize().unwrap();
        assert!(root.metadata().unwrap().mode() & 0o077 == 0);
        let receipt: serde_json::Value = serde_json::from_slice(
            &std::fs::read(root.join("current-primary-exact-view-receipt.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(receipt["complete"], true);
        let source = Store::open(
            url::Url::from_directory_path(root.join("legacy-current-exact-view"))
                .unwrap()
                .as_str(),
        )
        .unwrap();
        let expected = crate::restore::state_at(&source, 0, None).await.unwrap();
        let cutoff = expected
            .state
            .clock_ms
            .checked_sub((hours * 3600000) as i64)
            .unwrap();
        let base = source
            .snapshot_copies(0)
            .await
            .unwrap()
            .into_iter()
            .filter(|c| c.inc == expected.state.incarnation && c.clock_ms <= cutoff)
            .max_by_key(|c| (c.clock_ms, c.index))
            .expect("real older base required; never fabricate sparse proof");
        let base_clock = base.clock_ms;
        let base_index = base.index;
        let started = std::time::Instant::now();
        let actual = crate::restore::offline_from_base(&source, 0, base)
            .await
            .expect("offline sparse replay failed; inspect private evidence");
        println!(
            "{}",
            serde_json::json!({"kind":"offline-sparse-state-diff-categories",
            "raw":session_diff_categories(&expected.state,&actual.state,false),
            "actual_snapshot_projection":session_diff_categories(&expected.state,&actual.state,true)})
        );
        same_replayed_state(&source, &expected.state, &actual.state).await;
        println!(
            "{}",
            serde_json::json!({"kind":"offline-real-sparse-replay","hours_requested":hours,
            "actual_gap_ms":expected.state.clock_ms-base_clock,"base_index":base_index,"last_index":actual.last,
            "replayed":actual.replayed,"sessions":actual.state.sessions.len(),"elapsed_ms":started.elapsed().as_millis(),
            "all_serialized_fields_compared":true,"independent_final_tip_witness":false,"production_io":0,"executors_started":false})
        );
    }
}
