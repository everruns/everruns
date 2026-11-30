use super::*;

#[tokio::test]
async fn directories_above_a_mount_list_and_stat_it() {
    let workspace: Arc<dyn SessionFileSystem> = Arc::new(FlatStore::default());
    let scope = |key: &str| crate::runtime::dreaming::DreamMemoryScope {
        key: key.into(),
        private: true,
    };
    let fs = MountFs::new(workspace)
        .with_memory_mount("/memory/user", Arc::new(FlatStore::default()), scope("u"))
        .with_memory_mount("/memory/team", Arc::new(FlatStore::default()), scope("t"));
    let paths = |entries: Vec<FileInfo>| {
        let mut paths: Vec<_> = entries
            .into_iter()
            .inspect(|e| assert!(e.is_directory))
            .map(|e| e.path)
            .collect();
        paths.sort();
        paths
    };
    // The memory builtin finds its stores by listing `/memory`.
    assert_eq!(
        paths(fs.list_directory(sid(), "/memory").await.unwrap()),
        ["/memory/team", "/memory/user"]
    );
    assert_eq!(
        paths(fs.list_directory(sid(), "/").await.unwrap()),
        ["/memory"]
    );
    // The workspace alias does not list itself or the root mount.
    assert!(
        fs.list_directory(sid(), "/workspace")
            .await
            .unwrap()
            .is_empty()
    );
    let stat = fs.stat_file(sid(), "/memory").await.unwrap().unwrap();
    assert!(stat.is_directory);
    assert_eq!(stat.path, "/memory");
    assert!(fs.stat_file(sid(), "/elsewhere").await.unwrap().is_none());
}
