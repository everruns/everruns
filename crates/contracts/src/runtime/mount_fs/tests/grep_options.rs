use super::*;

#[tokio::test]
async fn grep_options_preserve_workspace_prefix_lookalike_paths() {
    let backend: Arc<dyn SessionFileSystem> = Arc::new(FlatStore::default());
    backend
        .write_file(sid(), "/workspacefoo/target.txt", "needle target", "text")
        .await
        .unwrap();
    backend
        .write_file(sid(), "/foo/decoy.txt", "needle decoy", "text")
        .await
        .unwrap();
    let fs = MountFs::new(backend);
    for (path, expected) in [
        ("/workspacefoo", "/workspacefoo/target.txt"),
        ("/workspacefoo/*.txt", "/workspacefoo/target.txt"),
        ("/workspace/foo/*.txt", "/foo/decoy.txt"),
    ] {
        let result = fs
            .grep_files_with_options(
                sid(),
                "needle",
                &GrepOptions {
                    path_pattern: Some(path.into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let paths: Vec<_> = result.matches.iter().map(|hit| hit.path.as_str()).collect();
        assert_eq!(paths, [expected], "filter {path}");
        let flat = fs.grep_files(sid(), "needle", Some(path)).await.unwrap();
        assert_eq!(
            flat.iter().map(|hit| hit.path.as_str()).collect::<Vec<_>>(),
            [expected],
            "flat filter {path}"
        );
    }
}
