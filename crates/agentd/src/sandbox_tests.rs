#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;

fn bash(script: &str) -> String {
    let out = std::process::Command::new("bash")
        .arg("-c")
        .arg(script)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn a_scan_lists_the_workspace_and_its_digest_matches_the_paths() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("workspace");
    std::fs::create_dir_all(root.join("src/deep")).unwrap();
    std::fs::create_dir_all(root.join("node_modules/x")).unwrap();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(root.join("a.md"), "a").unwrap();
    std::fs::write(root.join("a.b"), "ab").unwrap();
    std::fs::write(root.join("src/deep/b.rs"), "fn b() {}").unwrap();
    std::fs::write(root.join("node_modules/x/i.js"), "skip").unwrap();
    std::fs::write(root.join(".git/HEAD"), "skip").unwrap();
    let root = root.to_str().unwrap();
    let listing = listing_path(root);
    let script = scan_script(root, "0");

    let scan = parse_scan(&bash(&script)).unwrap();

    assert!(scan.present);
    assert_eq!(scan.count, 3);
    let changed = scan.changed.unwrap();
    let paths: BTreeSet<String> = changed.keys().cloned().collect();
    assert_eq!(
        paths,
        BTreeSet::from(["/a.b".into(), "/a.md".into(), "/src/deep/b.rs".into()])
    );
    assert_eq!(
        digest(&paths),
        scan.digest,
        "the shell and Rust digests agree"
    );
    assert_eq!(changed["/src/deep/b.rs"].size, 9);

    // Nothing changed since the scan: the next one lists no file.
    let again = scan_script(root, &scan.now);
    let next = parse_scan(&bash(&again)).unwrap();
    assert_eq!(next.changed.unwrap().len(), 0);
    assert_eq!(next.digest, scan.digest);

    // A change after it is listed, and only it.
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(format!("{root}/a.md"), "changed").unwrap();
    let after = parse_scan(&bash(&again)).unwrap();
    assert_eq!(
        after.changed.unwrap().into_keys().collect::<Vec<_>>(),
        ["/a.md"]
    );
    assert_eq!(
        parse_listing(&std::fs::read_to_string(&listing).unwrap()).len(),
        3
    );
}

#[test]
fn a_missing_workspace_scans_as_absent() {
    let script = scan_script("/nonexistent/everruns-fs-test", "0");
    let scan = parse_scan(&bash(&script)).unwrap();
    assert!(!scan.present);
}

#[test]
fn skipped_paths_are_tool_caches_and_checkouts() {
    assert!(skipped("/node_modules/x.js"));
    assert!(skipped("/app/.git/HEAD"));
    assert!(skipped("/target/debug/x"));
    assert!(!skipped("/src/target.rs"));
    assert!(!skipped("/notes.md"));
}

#[test]
fn an_entry_matches_content_inline_or_by_blob_digest() {
    let entry = |content: Content| -> Entry {
        let mut entry: Entry = serde_json::from_value(json!({})).unwrap();
        entry.content = content;
        entry
    };
    let inline = entry(Content::Inline { data: "hi".into() });
    assert!(same(&inline, "hi", "text"));
    assert!(!same(&inline, "hi", "base64"));
    assert!(!same(&inline, "ho", "text"));
    let blob = entry(Content::Blob {
        sha256: hex::encode(sha2::Sha256::digest(b"large")),
    });
    assert!(same(&blob, "large", "text"));
    assert!(!same(&blob, "larger", "text"));
}

#[test]
fn sandbox_times_compare_as_numbers() {
    assert!(newer("1731830000.200000000", "1731830000.1"));
    assert!(!newer("1731830000.1", "1731830000.100000000"));
    assert!(newer("1", "0"));
}

#[test]
fn only_a_session_sandbox_entry_is_taken() {
    let entry = json!({ "ref": "session_sandbox", "config": { "provider": "daytona" } });
    assert_eq!(capability_entry(&entry), Some(entry));
    assert_eq!(capability_entry(&json!({ "ref": "bashkit_shell" })), None);
}

/// A v2 session's activation gives integration tools the sandbox workspace
/// a v1 worker gives them: a session with a managed sandbox gets it, one
/// without does not (the GitHub repository tools answered "need a
/// sandbox" on every moved session, 2026-12-02).
#[test]
fn a_session_with_a_managed_sandbox_gets_the_sandbox_workspace() {
    use everruns_contracts::runtime::sandbox_workspace::SandboxWorkspaceExt;
    let definition = |capabilities: Value| {
        json!({
            "schema_version": 1,
            "name": "developer",
            "instructions": "Work on repositories.",
            "capabilities": capabilities,
        })
    };
    let sandboxed = definition(json!([
        { "ref": "github" },
        { "ref": "session_sandbox", "config": { "provider": "daytona" } },
    ]));
    let capabilities = workspace_capabilities(&sandboxed);
    assert_eq!(capabilities.len(), 1);
    let mut extensions = everruns_core::tool_context::ToolContextExtensions::default();
    everruns_capabilities::capabilities::install_sandbox_workspace(&mut extensions, &capabilities);
    assert!(extensions.get::<SandboxWorkspaceExt>().is_some());

    let plain = definition(json!([{ "ref": "github" }]));
    assert!(workspace_capabilities(&plain).is_empty());
    assert!(workspace_capabilities(&json!({ "name": 3 })).is_empty());
}

#[test]
fn the_providers_are_linked() {
    for provider in ["daytona", "e2b", "boxd", "modal", "kubernetes"] {
        assert!(
            everruns_capabilities::session_sandbox::create_session_sandbox_provider(provider)
                .is_some(),
            "{provider} is registered"
        );
    }
}

/// An org whose only secret is one sandbox key, sealed under `secret`.
struct OneKey {
    secret: String,
}

#[async_trait]
impl OrgMaterial for OneKey {
    fn tenant(&self, _: SessionId) -> Option<String> {
        Some("org_1".into())
    }
    async fn connection(
        &self,
        _: &str,
        _: &str,
    ) -> anyhow::Result<Option<everruns_contracts::dataplane::Connection>> {
        Ok(None)
    }
    async fn secret(&self, _: &str, _: &str) -> anyhow::Result<Vec<u8>> {
        anyhow::bail!("not used")
    }
    async fn open_secret(
        &self,
        _: &str,
        secret_id: &str,
    ) -> anyhow::Result<Option<crate::mcp::OpenedSecret>> {
        Ok(
            (secret_id == self.secret).then(|| crate::mcp::OpenedSecret {
                revision: 1,
                plain: b"dtn-key".to_vec(),
                data_key: [0; 32],
                data_key_id: "k".into(),
            }),
        )
    }
}

/// The lease sweep finds the key a lease's own account was sealed under,
/// as the session's pin named it: an org-scoped account (connection and
/// its owner) and a person's own (owner only). Before, every such lookup
/// answered nothing and the sweep could never release the box.
#[tokio::test]
async fn a_lease_finds_the_key_its_account_was_sealed_under() {
    let owner = uuid::Uuid::now_v7();
    let account = uuid::Uuid::now_v7();
    for (connection, secret) in [
        (
            Some(account),
            sandbox_key_secret("daytona", Some(owner), Some(account)),
        ),
        (None, sandbox_key_secret("daytona", Some(owner), None)),
    ] {
        let material: Arc<dyn OrgMaterial> = Arc::new(OneKey { secret });
        let sandboxes = Arc::new(OrgSandboxes::default());
        sandboxes.bind(Arc::downgrade(&material));
        let resolver = sandboxes.connections(SessionId::new());
        let key = match connection {
            Some(connection) => resolver
                .get_connection_token_for_connection(connection, owner, "daytona")
                .await
                .unwrap(),
            None => resolver
                .get_connection_token_for_user(owner, "daytona")
                .await
                .unwrap(),
        };
        assert_eq!(key.as_deref(), Some("dtn-key"), "{connection:?}");
        // Another account's lease finds nothing.
        let stranger = resolver
            .get_connection_token_for_connection(uuid::Uuid::now_v7(), owner, "daytona")
            .await
            .unwrap();
        assert_eq!(stranger, None);
    }
}

/// A fresh checkout is thousands of files: its pull goes in commits a shard
/// takes, in path order, none past the change or byte bounds, and a change
/// larger than the byte bound goes alone (prod, 2026-12-05: one commit of a
/// whole checkout came back 413 after every call).
#[test]
fn a_large_pull_commits_in_bounded_batches() {
    let put = |path: String, len: usize| Change::Put {
        path,
        encoding: "text".into(),
        content: Content::Inline {
            data: "x".repeat(len),
        },
        size: len as u64,
        readonly: false,
        if_absent: false,
        expected: None,
    };
    // 8,692 small files, as in the everruns checkout.
    let changes: Vec<Change> = (0..8_692)
        .map(|i| put(format!("/repo/src/f{i:05}.rs"), 4_000))
        .collect();
    let batches = commit_batches(changes);
    assert!(batches.len() > 1);
    let mut seen = Vec::new();
    for batch in &batches {
        assert!(batch.len() <= COMMIT_CHANGES);
        assert!(batch.iter().map(change_bytes).sum::<usize>() <= COMMIT_BYTES);
        seen.extend(batch.iter().map(|c| change_path(c).to_owned()));
    }
    assert_eq!(seen.len(), 8_692, "nothing dropped");
    assert!(seen.windows(2).all(|w| w[0] < w[1]), "order kept");

    let big = vec![
        put("/a".into(), 10),
        put("/b".into(), COMMIT_BYTES + 1),
        put("/c".into(), 10),
    ];
    let batches = commit_batches(big);
    assert_eq!(batches.iter().map(Vec::len).collect::<Vec<_>>(), [1, 1, 1]);
    assert!(commit_batches(Vec::new()).is_empty());
}

/// The executor's shard path takes what the gateway takes, so a workspace
/// commit is not refused by a default body limit.
#[test]
fn the_shard_takes_a_commit_far_larger_than_one_batch() {
    const { assert!(crate::exec_api::PROPOSE_MAX >= 32 * COMMIT_BYTES) };
}
