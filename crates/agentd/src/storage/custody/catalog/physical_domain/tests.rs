use super::*;
use std::os::unix::fs::PermissionsExt;

fn root() -> tempfile::TempDir {
    let p = tempfile::tempdir().unwrap();
    std::fs::set_permissions(p.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    p
}

#[tokio::test]
async fn native_v2_census_uses_its_physical_domain_without_changing_logical_identity() {
    let p = root();
    let catalog = Catalog::create(&p.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let identity = catalog.gate().unwrap().identity().unwrap();
    catalog.initialize_profile(2).unwrap();
    let owner = catalog.actor(1).await.unwrap();
    assert_eq!(catalog.gate().unwrap().identity().unwrap(), identity);
    assert_eq!(catalog.gate().unwrap().actor_inventory(0).unwrap().len(), 1);
    let gate = catalog.gate().unwrap();
    assert_eq!(
        gate.db
            .query_row("SELECT count(*) FROM actor_slots", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        gate.db
            .query_row("SELECT count(*) FROM physical_actor_slots", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert!(any_actor(&gate.db).unwrap());
    drop(gate);
    drop(owner);
    drop(catalog.actor(1).await.unwrap());
    assert_eq!(catalog.gate().unwrap().actor_inventory(0).unwrap().len(), 1);
}

#[tokio::test]
async fn native_v2_raw_copied_domain_cannot_open_as_a_writer_and_source_is_unchanged() {
    let source = root();
    let target = root();
    let catalog = Catalog::create(&source.path().join(".custody")).unwrap();
    catalog.initialize_profile(2).unwrap();
    let owner = catalog.clone().scoped(0, 0).actor(7).await.unwrap();
    let identity = catalog.gate().unwrap().identity().unwrap();
    // Tiny synthetic coordinator only, not a production data copy or a cold
    // recovery capability. Copying a DB cannot establish all-owner fencing.
    fn copy(from: &Path, to: &Path, remaining: &mut usize) {
        for e in std::fs::read_dir(from).unwrap() {
            assert!(*remaining > 0);
            *remaining -= 1;
            let e = e.unwrap();
            let m = e.metadata().unwrap();
            let output = to.join(e.file_name());
            if m.is_dir() {
                std::fs::create_dir(&output).unwrap();
                std::fs::set_permissions(&output, m.permissions()).unwrap();
                copy(&e.path(), &output, remaining)
            } else {
                assert!(m.is_file() && m.len() <= 4 << 20);
                std::fs::copy(e.path(), output).unwrap();
            }
        }
    }
    copy(source.path(), target.path(), &mut 128);
    let error = Catalog::open(&target.path().join(".custody"))
        .err()
        .unwrap();
    assert!(error.to_string().contains("physical domain differs"));
    owner.check_owned().unwrap();
    assert!(catalog.clone().scoped(0, 0).actor(7).await.is_err());
    assert_eq!(
        Catalog::open(&source.path().join(".custody"))
            .unwrap()
            .gate()
            .unwrap()
            .identity()
            .unwrap(),
        identity
    );
}
