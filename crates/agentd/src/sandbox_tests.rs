#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;

#[test]
fn skipped_paths_are_tool_caches_and_checkouts() {
    assert!(skipped("/node_modules/x.js"));
    assert!(skipped("/app/.git/HEAD"));
    assert!(skipped("/target/debug/x"));
    assert!(!skipped("/src/target.rs"));
    assert!(!skipped("/notes.md"));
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

fn entry(version: u64, dir: bool) -> Entry {
    let mut entry: Entry = serde_json::from_value(json!({})).unwrap();
    entry.version = version;
    entry.dir = dir;
    entry
}

fn workspace(files: &[(&str, u64)]) -> BTreeMap<String, Entry> {
    files
        .iter()
        .map(|(path, version)| ((*path).to_owned(), entry(*version, path.ends_with('/'))))
        .map(|(path, entry)| (path.trim_end_matches('/').to_owned(), entry))
        .collect()
}

fn mark(version: u64, paths: &[&str]) -> Mark {
    Mark {
        sandbox: "box".into(),
        version,
        paths: Arc::new(paths.iter().map(|p| (*p).to_owned()).collect()),
    }
}

/// A new sandbox gets every session file and directory, minus tool caches.
#[test]
fn a_fresh_push_writes_everything_and_deletes_nothing() {
    let entries = workspace(&[
        ("/a.md", 1),
        ("/src/", 2),
        ("/src/b.rs", 3),
        ("/node_modules/x.js", 3),
    ]);
    let plan = plan(3, &entries, true, None, None).unwrap();
    assert_eq!(plan.kind, "fresh");
    assert_eq!(plan.writes, ["/a.md", "/src/b.rs"]);
    assert_eq!(plan.dirs, ["/src"]);
    assert!(plan.deletes.is_empty());
}

/// A warm push sends only what the workspace changed, and removes only
/// files it pushed itself that the workspace has since removed.
#[test]
fn a_warm_push_sends_changes_and_removes_only_what_it_pushed() {
    let entries = workspace(&[("/a.md", 1), ("/b.md", 5)]);
    let known = mark(3, &["/a.md", "/gone.md"]);
    let plan = plan(
        5,
        &entries,
        false,
        Some(&known),
        Some(&Record { version: 3 }),
    )
    .unwrap();
    assert_eq!(plan.kind, "warm");
    assert_eq!(plan.writes, ["/b.md"]);
    assert_eq!(plan.deletes, ["/gone.md"]);
    assert_eq!(
        plan.paths,
        BTreeSet::from(["/a.md".to_owned(), "/b.md".to_owned()])
    );

    // An unchanged workspace pushes nothing at all.
    assert_eq!(plan_none(5, &entries, &mark(5, &["/a.md", "/b.md"])), None);
}

fn plan_none(
    version: u64,
    entries: &BTreeMap<String, Entry>,
    known: &Mark,
) -> Option<&'static str> {
    plan(
        version,
        entries,
        false,
        Some(known),
        Some(&Record { version }),
    )
    .map(|p| p.kind)
}

/// Another executor (or a restart) does not know what the sandbox holds:
/// it sends what changed since the recorded version and deletes nothing,
/// so files the agent made and never kept survive (before 2026-12-07 a
/// cold push deleted every file the workspace lacked).
#[test]
fn a_cold_push_never_deletes() {
    let entries = workspace(&[("/a.md", 1), ("/b.md", 4)]);
    let plan = plan(4, &entries, false, None, Some(&Record { version: 2 })).unwrap();
    assert_eq!(plan.kind, "cold");
    assert_eq!(plan.writes, ["/b.md"]);
    assert!(plan.deletes.is_empty());

    // No record at all: everything goes in, still nothing is deleted.
    let plan = super::plan(4, &entries, false, None, None).unwrap();
    assert_eq!(plan.writes, ["/a.md", "/b.md"]);
    assert!(plan.deletes.is_empty());

    // A record at the workspace's version: nothing to write.
    let plan = super::plan(4, &entries, false, None, Some(&Record { version: 4 })).unwrap();
    assert!(plan.writes.is_empty() && plan.deletes.is_empty());
}

#[test]
fn push_permits_cover_the_file_but_never_the_whole_budget_twice() {
    assert_eq!(push_permits(0), 1);
    assert_eq!(push_permits(2048), 2);
    let budget = (PUSH_BYTES_IN_FLIGHT / PERMIT_BYTES) as u32;
    assert_eq!(
        push_permits(10 * PUSH_BYTES_IN_FLIGHT),
        budget,
        "a huge file goes alone"
    );
}

/// The record of the old format (`version` and `at`) still reads.
#[test]
fn an_old_record_reads_its_version() {
    let mut state: SessionSandboxState = serde_json::from_value(json!({
        "provider": "daytona",
        "status": "running",
        "instance": { "external_id": "box", "metadata": { "everruns_fs": { "version": 7, "at": "1.5" } } },
        "created_at": "2026-12-07T00:00:00Z",
        "updated_at": "2026-12-07T00:00:00Z"
    }))
    .unwrap();
    assert_eq!(Record::of(&state), Some(Record { version: 7 }));
    state.instance.metadata = json!({});
    assert_eq!(Record::of(&state), None);
}
