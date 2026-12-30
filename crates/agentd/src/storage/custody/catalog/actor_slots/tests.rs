use super::*;

#[tokio::test]
async fn actor_creation_crash_cuts_reopen_only_known_unreturned_reservations() {
    for cut in 0..4 {
        let root = tempfile::tempdir().unwrap();
        let metadata = root.path().join(".custody");
        let catalog = Catalog::create(&metadata).unwrap().scoped(0, 0);
        let path = metadata.join("actors/0-1.lease");
        if cut < 2 {
            catalog
                .gate()
                .unwrap()
                .db
                .execute(
                    "INSERT INTO actor_slots VALUES(0,?1,0,NULL)",
                    params![&1u64.to_le_bytes()],
                )
                .unwrap();
            if cut == 1 {
                OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(0o600)
                    .open(&path)
                    .unwrap()
                    .sync_all()
                    .unwrap();
                File::open(path.parent().unwrap())
                    .unwrap()
                    .sync_all()
                    .unwrap();
            }
        } else {
            let file = catalog.gate().unwrap().actor_file(1, &path).unwrap();
            if cut == 3 {
                use std::io::Write;
                (&file).write_all(b"interrupted-token").unwrap();
                file.sync_all().unwrap();
            }
            drop(file);
        }
        drop(catalog);
        let reopened = Catalog::open(&metadata).unwrap().scoped(0, 0);
        let actor = reopened.actor(1).await.unwrap();
        actor.check_owned().unwrap();
        let named = stamp(&OpenOptions::new().read(true).open(&path).unwrap()).unwrap();
        assert_eq!(
            reopened.gate().unwrap().actor_inventory(0).unwrap()[&1],
            Some(named)
        );
        assert!(
            reopened.actor(1).await.is_err(),
            "a now-returned owner remains exclusive"
        );
    }
}

#[tokio::test]
async fn missing_registered_slots_and_unknown_files_are_not_silently_repaired() {
    for registered in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let catalog = Catalog::create(&root.path().join(".custody"))
            .unwrap()
            .scoped(0, 0);
        let path = root.path().join(".custody/actors/0-1.lease");
        if registered {
            let actor = catalog.actor(1).await.unwrap();
            drop(actor);
            std::fs::rename(&path, root.path().join("preserved-slot")).unwrap();
        } else {
            OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&path)
                .unwrap();
        }
        assert!(catalog.actor(1).await.is_err());
        assert_eq!(
            path.exists(),
            !registered,
            "rejection must not create or overwrite an unknown domain"
        );
    }
}
