//! Managed sandboxes for sessions on the data plane (data plane v2, step
//! 11.3).
//!
//! An agent's `session_sandbox` capability runs on an executor as it runs on
//! a v1 worker (the same tools and providers), with two differences:
//!
//! - The provider key is a sealed org secret
//!   ([`sandbox_key_secret`]) the control plane wrote when it pinned the
//!   session's sandbox. An executor opens it per call for the calling
//!   session's org, and never for a credential the session's pinned
//!   capability does not name (members cannot send a definition naming one:
//!   `gateway.rs`).
//! - The session's files in the shard are pushed one way into the sandbox
//!   before a sandbox call ([`ShardSandboxSync`]): what the workspace
//!   changed goes in, nothing comes back. The sandbox's disk is disposable
//!   and is the truth for what the agent makes in it; the agent keeps a file
//!   with `keep_file`. A lost sandbox is replaced, gets the session's files
//!   again, and the agent is told the rest is gone. No provider checkpoints.
//!
//! Decision (owner, 2026-12-07, "session files and disposable machines"):
//! no automatic copy back. The pull after every mutating call (read every
//! changed file, 16 at a time, up to 16 MiB each, several copies) ran both
//! live executors out of memory on 2026-12-07, and a restore from the
//! synced subset misled agents about what survived. Every byte this module
//! holds is now bounded by a hard number: one file at a time per push, and
//! [`PUSH_BYTES_IN_FLIGHT`] across the process.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use everruns_capabilities::session_sandbox::{
    SandboxWorkspaceSync, SandboxWorkspaceSyncExt, SessionSandboxConfig,
    SessionSandboxCredentialSource, SessionSandboxExecRequest, SessionSandboxProvider,
    SessionSandboxState, save_session_sandbox_state,
};
use everruns_contracts::dataplane::sandbox_key_secret;
use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::session_sandbox::{SessionSandboxContext, SessionSandboxCredential};
use everruns_contracts::typed_id::SessionId;
use everruns_core::host::HostBackends;
use everruns_core::tool_context::ToolContext;
use everruns_core::tools::ToolExecutionResult;
use parking_lot::Mutex;
use serde_json::{Value, json};

use crate::files::Entry;
use crate::hosting::files::ShardFiles;
use crate::providers::OrgMaterial;

/// Where a sandbox's record of its last push lives, in its state's
/// metadata: the workspace version the sandbox has.
const RECORD: &str = "everruns_fs";
/// Directories the push leaves alone: tool caches and checkouts that belong
/// to the sandbox.
const SKIPPED: &[&str] = &[".git", "node_modules", "target", ".venv", "__pycache__"];
/// File bytes all pushes in this process hold at once. The rest wait.
const PUSH_BYTES_IN_FLIGHT: u64 = 64 * 1024 * 1024;
/// Permit granularity of [`PUSH_BYTES_IN_FLIGHT`]: one permit per KiB.
const PERMIT_BYTES: u64 = 1024;
/// How long an opened provider key is kept.
const KEEP: Duration = Duration::from_secs(30);
/// Sessions whose last sync this process remembers.
const MARKS_MAX: usize = 50_000;

/// What this process last pushed into a session's sandbox.
#[derive(Clone)]
struct Mark {
    sandbox: String,
    version: u64,
    /// The session files the push left in the sandbox (session paths).
    paths: Arc<BTreeSet<String>>,
}

/// The sandboxes of the sessions whose turns run here.
pub struct OrgSandboxes {
    material: OnceLock<Weak<dyn OrgMaterial>>,
    keys: Mutex<lru::LruCache<String, (Instant, Option<String>)>>,
    marks: Mutex<HashMap<SessionId, Mark>>,
    locks: Mutex<HashMap<SessionId, Weak<tokio::sync::Mutex<()>>>>,
    /// Time a push took, by `direction` (`push`) and `kind` (`skip`,
    /// `warm`, `cold`, `fresh`).
    pub sync: crate::prom::Histograms,
    /// Files a push copied, by `direction` and `op` (`write`, `delete`).
    pub files: crate::prom::Counters,
    /// File bytes pushes may hold at once ([`PUSH_BYTES_IN_FLIGHT`]).
    transfer: tokio::sync::Semaphore,
    /// Sandboxes found orphaned before a create, and removed.
    pub orphans: crate::prom::Counters,
    /// Where sandboxes mount the session's files from (`sandbox_mount.rs`);
    /// unset, they are pushed to. Read from the environment on first use.
    fsd: OnceLock<Option<crate::sandbox_mount::FsdLink>>,
}

impl Default for OrgSandboxes {
    fn default() -> Self {
        Self {
            material: OnceLock::new(),
            keys: Mutex::new(lru::LruCache::new(
                std::num::NonZeroUsize::new(10_000).unwrap_or(std::num::NonZeroUsize::MIN),
            )),
            marks: Mutex::default(),
            locks: Mutex::default(),
            sync: Default::default(),
            files: Default::default(),
            orphans: Default::default(),
            fsd: OnceLock::new(),
            transfer: tokio::sync::Semaphore::new((PUSH_BYTES_IN_FLIGHT / PERMIT_BYTES) as usize),
        }
    }
}

impl OrgSandboxes {
    /// Mount sessions' files from `link` instead of pushing them (tests;
    /// otherwise `AGENTD_FSD_SANDBOX_URL`). First call wins.
    pub fn mount_from(&self, link: Option<crate::sandbox_mount::FsdLink>) {
        let _ = self.fsd.set(link);
    }

    fn fsd(&self) -> Option<&crate::sandbox_mount::FsdLink> {
        self.fsd
            .get_or_init(crate::sandbox_mount::FsdLink::from_env)
            .as_ref()
    }

    /// Open provider keys through `material` from now on.
    pub fn bind(&self, material: Weak<dyn OrgMaterial>) {
        let _ = self.material.set(material);
    }

    /// `backends` for one activation of `session`: the control plane's
    /// lookups and provider keys from here (`lookups.rs`), and the sync
    /// that keeps the session's sandbox and its workspace together.
    pub fn attach(
        self: &Arc<Self>,
        session: SessionId,
        backends: HostBackends,
        files: ShardFiles,
        definition: &Value,
    ) -> HostBackends {
        let mut backends = crate::lookups::attach(
            backends,
            Arc::new(SandboxKeys(self.clone(), session)),
            self.material.get(),
            session,
        );
        let sync = SandboxWorkspaceSyncExt(Arc::new(ShardSandboxSync {
            sandboxes: self.clone(),
            files,
        }));
        let capabilities = workspace_capabilities(definition);
        let embedder = backends.tool_context_extensions_factory.take();
        backends.tool_context_extensions_factory = Some(Arc::new(move |org, session| {
            let mut extensions = embedder
                .as_ref()
                .map(|factory| factory(org, session))
                .unwrap_or_default();
            extensions.insert(Arc::new(sync.clone()));
            // Integration tools that run a command in the sandbox (the
            // GitHub repository tools, `github_checkout_pull_request`) reach
            // it through the same extension a v1 worker installs
            // (`runtime_host.rs`); without it they answered "need a sandbox"
            // on every v2 session. Its calls go through the sync above.
            everruns_capabilities::capabilities::install_sandbox_workspace(
                &mut extensions,
                &capabilities,
            );
            extensions
        }));
        backends
    }

    /// `session`'s connection resolver with provider keys from here, for
    /// work outside a turn (the lease sweep, `lease_sweep.rs`).
    pub fn connections(
        self: &Arc<Self>,
        session: SessionId,
    ) -> Arc<dyn everruns_core::UserConnectionResolver> {
        crate::lookups::connections(
            Arc::new(SandboxKeys(self.clone(), session)),
            self.material.get(),
            session,
        )
    }

    /// The provider key the session's pinned sandbox names.
    async fn key(
        &self,
        session: SessionId,
        provider: &str,
        credential: &SessionSandboxCredential,
    ) -> anyhow::Result<Option<String>> {
        if matches!(
            credential.source,
            SessionSandboxCredentialSource::None | SessionSandboxCredentialSource::Platform
        ) {
            return Ok(None);
        }
        let material = self
            .material
            .get()
            .and_then(Weak::upgrade)
            .ok_or_else(|| anyhow::anyhow!("this node does not open org secrets"))?;
        let org = material
            .tenant(session)
            .ok_or_else(|| anyhow::anyhow!("session {session} has no org"))?;
        let secret = sandbox_key_secret(provider, credential.actor_id, credential.connection_id);
        let slot = format!("{org}\n{secret}");
        if let Some((at, key)) = self.keys.lock().get(&slot)
            && at.elapsed() < KEEP
        {
            return Ok(key.clone());
        }
        let key = material
            .open_secret(&org, &secret)
            .await?
            .map(|opened| String::from_utf8(opened.plain))
            .transpose()
            .map_err(|_| anyhow::anyhow!("the {provider} sandbox key is not text"))?;
        self.keys.lock().put(slot, (Instant::now(), key.clone()));
        Ok(key)
    }

    /// One sync of `session` at a time in this process.
    fn lock(&self, session: SessionId) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.locks.lock();
        if let Some(lock) = locks.get(&session).and_then(Weak::upgrade) {
            return lock;
        }
        locks.retain(|_, lock| lock.strong_count() > 0);
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(session, Arc::downgrade(&lock));
        lock
    }

    fn remember(&self, session: SessionId, mark: Mark) {
        let mut marks = self.marks.lock();
        // A forgotten mark costs a cold push (what changed since the
        // record) on the session's next call.
        if marks.len() >= MARKS_MAX && !marks.contains_key(&session) {
            marks.clear();
        }
        marks.insert(session, mark);
    }

    /// This process's mark of `session`, if it still describes `state`.
    fn warm(&self, session: SessionId, state: &SessionSandboxState) -> Option<Mark> {
        let record = Record::of(state)?;
        self.marks.lock().get(&session).cloned().filter(|mark| {
            mark.sandbox == state.instance.external_id && mark.version == record.version
        })
    }
}

/// Provider keys for the sandbox tools; nothing else resolves here
/// (`lookups.rs` adds the rest).
/// One session's sandbox keys: the sealed key its pinned sandbox names
/// (turns), or the one a lease names by its owner and account (the lease
/// sweep releasing what the session left at the provider).
struct SandboxKeys(Arc<OrgSandboxes>, SessionId);

#[async_trait]
impl everruns_core::UserConnectionResolver for SandboxKeys {
    async fn get_connection_token(
        &self,
        _session_id: SessionId,
        _provider: &str,
    ) -> Result<Option<String>> {
        Ok(None)
    }

    async fn get_sandbox_connection_token(
        &self,
        session_id: SessionId,
        provider: &str,
        credential: &SessionSandboxCredential,
    ) -> Result<Option<String>> {
        self.0
            .key(session_id, provider, credential)
            .await
            .map_err(|error| AgentLoopError::store(error.to_string()))
    }

    /// A lease's exact account (an org-scoped one): the key sealed under
    /// the same binding the session's pin named. Without it the lease sweep
    /// could never release a box such an account pays for (2026-12-03:
    /// "the leased resource's exact provider connection is unavailable").
    async fn get_connection_token_for_connection(
        &self,
        connection_id: uuid::Uuid,
        actor_id: uuid::Uuid,
        provider: &str,
    ) -> Result<Option<String>> {
        let credential = SessionSandboxCredential {
            source: SessionSandboxCredentialSource::Organization,
            actor_id: Some(actor_id),
            connection_id: Some(connection_id),
        };
        self.0
            .key(self.1, provider, &credential)
            .await
            .map_err(|error| AgentLoopError::store(error.to_string()))
    }

    /// A lease's owner's own account (a person's or an agent's).
    async fn get_connection_token_for_user(
        &self,
        actor_id: uuid::Uuid,
        provider: &str,
    ) -> Result<Option<String>> {
        let credential = SessionSandboxCredential {
            source: SessionSandboxCredentialSource::SessionUser,
            actor_id: Some(actor_id),
            connection_id: None,
        };
        self.0
            .key(self.1, provider, &credential)
            .await
            .map_err(|error| AgentLoopError::store(error.to_string()))
    }
}

/// A sandbox's last push, as its state records it: the workspace version
/// the sandbox has.
#[derive(Debug, Clone, PartialEq)]
struct Record {
    version: u64,
}

impl Record {
    fn of(state: &SessionSandboxState) -> Option<Self> {
        Some(Self {
            version: state.instance.metadata[RECORD]["version"].as_u64()?,
        })
    }

    async fn save(
        self,
        context: &ToolContext,
        state: &mut SessionSandboxState,
    ) -> std::result::Result<(), ToolExecutionResult> {
        if !state.instance.metadata.is_object() {
            state.instance.metadata = json!({});
        }
        state.instance.metadata[RECORD] = json!({ "version": self.version });
        state.updated_at = chrono::Utc::now().to_rfc3339();
        save_session_sandbox_state(context, state).await
    }
}

/// Whether `path` (a session path) is one the push leaves alone.
fn skipped(path: &str) -> bool {
    path.split('/').any(|part| SKIPPED.contains(&part))
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn tool_error(error: impl std::fmt::Display) -> ToolExecutionResult {
    ToolExecutionResult::tool_error(format!("Workspace sync failed: {error}"))
}

/// The sandbox's root for a session's workspace.
fn root(state: &SessionSandboxState) -> String {
    state
        .instance
        .workspace_path
        .as_deref()
        .unwrap_or("/workspace")
        .trim_end_matches('/')
        .to_owned()
}

/// Pushes a session's files into its sandbox.
struct ShardSandboxSync {
    sandboxes: Arc<OrgSandboxes>,
    files: ShardFiles,
}

/// A sandbox call, for one push.
pub(crate) struct Call<'a> {
    pub(crate) context: &'a ToolContext,
    pub(crate) provider: &'a dyn SessionSandboxProvider,
    pub(crate) config: &'a SessionSandboxConfig,
}

impl Call<'_> {
    pub(crate) async fn exec(
        &self,
        state: &SessionSandboxState,
        command: String,
    ) -> std::result::Result<String, ToolExecutionResult> {
        let response = self
            .provider
            .exec(
                self.context,
                self.config,
                &state.instance,
                &SessionSandboxExecRequest {
                    command,
                    cwd: None,
                    timeout_ms: Some(120_000),
                    output_mode: "full".into(),
                },
            )
            .await?;
        if !response.success {
            // Some providers (Daytona) return one combined stream in stdout.
            let output = match response.stderr.trim() {
                "" => response.stdout.trim(),
                stderr => stderr,
            };
            let start = output.len().saturating_sub(500);
            let start = (start..=output.len())
                .find(|&i| output.is_char_boundary(i))
                .unwrap_or(output.len());
            return Err(tool_error(format!(
                "exit {}: {}",
                response.exit_code,
                &output[start..]
            )));
        }
        Ok(response.stdout)
    }

    /// Write the workspace's files the plan names into the sandbox, remove
    /// its deletes and create its directories. One file at a time, each holding
    /// permits for its size from the executor-wide budget
    /// ([`PUSH_BYTES_IN_FLIGHT`]): however many sessions push at once, the
    /// file bytes held stay under it.
    async fn write(
        &self,
        state: &SessionSandboxState,
        sandboxes: &OrgSandboxes,
        files: &ShardFiles,
        entries: &BTreeMap<String, Entry>,
        plan: &Plan,
    ) -> std::result::Result<(), ToolExecutionResult> {
        let root = root(state);
        let (writes, deletes, dirs) = (&plan.writes, &plan.deletes, &plan.dirs);
        for path in writes {
            let Some(entry) = entries.get(path) else {
                continue;
            };
            let _permit = sandboxes
                .transfer
                .acquire_many(push_permits(entry.size))
                .await
                .map_err(tool_error)?;
            let content = files
                .content(self.context.session_id, entry)
                .await
                .map_err(tool_error)?
                .unwrap_or_default();
            let bytes = everruns_core::SessionFile::decode_content(&content, &entry.encoding)
                .map_err(tool_error)?;
            drop(content);
            self.provider
                .write_file(
                    self.context,
                    self.config,
                    &state.instance,
                    &format!("{root}{path}"),
                    &bytes,
                )
                .await?;
        }
        if deletes.is_empty() && dirs.is_empty() {
            return Ok(());
        }
        let mut script = String::new();
        for path in deletes {
            script.push_str(&format!(
                "rm -f -- {}\n",
                shell_quote(&format!("{root}{path}"))
            ));
        }
        for path in dirs {
            script.push_str(&format!(
                "mkdir -p -- {}\n",
                shell_quote(&format!("{root}{path}"))
            ));
        }
        self.exec(state, script).await?;
        Ok(())
    }
}

/// Permits a file of `size` bytes holds while it is pushed: one per KiB,
/// never more than the whole budget (so a file larger than it still goes,
/// alone).
fn push_permits(size: u64) -> u32 {
    let budget = PUSH_BYTES_IN_FLIGHT / PERMIT_BYTES;
    size.div_ceil(PERMIT_BYTES).clamp(1, budget) as u32
}

/// The workspace's files (not directories) the push writes.
fn synced_files(entries: &BTreeMap<String, Entry>) -> BTreeSet<String> {
    entries
        .iter()
        .filter(|(path, entry)| !entry.dir && !skipped(path))
        .map(|(path, _)| path.clone())
        .collect()
}

/// What one push does.
#[derive(Debug, PartialEq)]
struct Plan {
    kind: &'static str,
    writes: Vec<String>,
    deletes: Vec<String>,
    dirs: Vec<String>,
    /// The session files the sandbox holds after it.
    paths: BTreeSet<String>,
}

/// One push of the workspace at `version` into a sandbox: `fresh` (just
/// created, holds nothing), `warm` (this process pushed it last, at
/// `mark`), or cold (`record`: the version its state says it has, if any).
///
/// Never deletes a file the sandbox made: deletes only ever name files an
/// earlier push in this process wrote and the workspace has since removed.
fn plan(
    version: u64,
    entries: &BTreeMap<String, Entry>,
    fresh: bool,
    mark: Option<&Mark>,
    record: Option<&Record>,
) -> Option<Plan> {
    let wanted = synced_files(entries);
    let dirs_after = |since: Option<u64>| {
        entries
            .iter()
            .filter(|(path, e)| e.dir && !skipped(path) && since.is_none_or(|v| e.version > v))
            .map(|(path, _)| path.clone())
            .collect::<Vec<_>>()
    };
    let writes_after = |since: Option<u64>| {
        wanted
            .iter()
            .filter(|path| since.is_none_or(|v| entries.get(*path).is_some_and(|e| e.version > v)))
            .cloned()
            .collect::<Vec<_>>()
    };
    if fresh {
        return Some(Plan {
            kind: "fresh",
            writes: writes_after(None),
            deletes: Vec::new(),
            dirs: dirs_after(None),
            paths: wanted,
        });
    }
    if let Some(mark) = mark {
        if mark.version == version {
            return None;
        }
        // The workspace changed since this process pushed: its newer files
        // go in, and the files it pushed that the workspace removed go out.
        return Some(Plan {
            kind: "warm",
            writes: writes_after(Some(mark.version)),
            deletes: mark.paths.difference(&wanted).cloned().collect(),
            dirs: dirs_after(Some(mark.version)),
            paths: wanted,
        });
    }
    // This process does not know what the sandbox holds (another executor
    // pushed last, or this one restarted). The sandbox is the truth for its
    // own files: what the workspace changed since the recorded version goes
    // in, and nothing is deleted. Before 2026-12-07 a cold push listed the
    // sandbox and deleted every file the workspace lacked, which removed
    // what the agent made and never kept.
    let since = record.map(|r| r.version);
    if since == Some(version) {
        return Some(Plan {
            kind: "cold",
            writes: Vec::new(),
            deletes: Vec::new(),
            dirs: Vec::new(),
            paths: wanted,
        });
    }
    Some(Plan {
        kind: "cold",
        writes: writes_after(since),
        deletes: Vec::new(),
        dirs: dirs_after(since),
        paths: wanted,
    })
}

impl ShardSandboxSync {
    async fn push_inner(
        &self,
        call: &Call<'_>,
        state: &mut SessionSandboxState,
        fresh: bool,
    ) -> std::result::Result<&'static str, ToolExecutionResult> {
        let session = call.context.session_id;
        if let Some(link) = self.sandboxes.fsd()
            && crate::sandbox_mount::wanted(state, &call.config.provider, fresh)
        {
            let tenant = self.files.owner(session).await.map_err(tool_error)?;
            let root = root(state);
            if let crate::sandbox_mount::Outcome::Mounted(kind) =
                call.mount(state, link, &root, tenant.as_deref()).await?
            {
                return Ok(kind);
            }
        }
        let (version, entries) = self.files.snapshot(session).await.map_err(tool_error)?;
        let mark = self.sandboxes.warm(session, state);
        let record = Record::of(state);
        let Some(plan) = plan(version, &entries, fresh, mark.as_ref(), record.as_ref()) else {
            return Ok("skip");
        };
        call.write(state, &self.sandboxes, &self.files, &entries, &plan)
            .await?;
        drop(entries);
        self.sandboxes.files.add(
            &[("direction", "push"), ("op", "write")],
            plan.writes.len() as u64,
        );
        self.sandboxes.files.add(
            &[("direction", "push"), ("op", "delete")],
            plan.deletes.len() as u64,
        );
        self.sandboxes.remember(
            session,
            Mark {
                sandbox: state.instance.external_id.clone(),
                version,
                paths: Arc::new(plan.paths),
            },
        );
        if record.as_ref().map(|r| r.version) != Some(version) {
            Record { version }.save(call.context, state).await?;
        }
        Ok(plan.kind)
    }
}

#[async_trait]
impl SandboxWorkspaceSync for ShardSandboxSync {
    async fn before_create(
        &self,
        context: &ToolContext,
        provider: &dyn SessionSandboxProvider,
        config: &SessionSandboxConfig,
    ) -> std::result::Result<(), ToolExecutionResult> {
        // A sandbox labeled with this session while the session records
        // none was created by a call whose executor died before it saved
        // the record: remove it before creating the one the session keeps.
        let token = context
            .sandbox_connection_token(&config.provider, &config.credential)
            .await?
            .unwrap_or_default();
        let labels = BTreeMap::from([(
            "everruns.session_id".to_owned(),
            context.session_id.to_string(),
        )]);
        let owned = match provider.list_owned(&token, &labels).await {
            Ok(owned) => owned,
            Err(everruns_contracts::session_sandbox::SandboxAdminError::Unsupported) => {
                return Ok(());
            }
            Err(error) => {
                tracing::warn!(session = %context.session_id, %error, "could not look for an orphaned sandbox");
                return Ok(());
            }
        };
        for sandbox in owned {
            if sandbox.labels.get("everruns.session_id") != labels.get("everruns.session_id") {
                continue;
            }
            match provider.delete_by_id(&token, &sandbox.external_id).await {
                Ok(()) => {
                    self.sandboxes
                        .orphans
                        .inc(&[("provider", config.provider.as_str())]);
                    tracing::info!(session = %context.session_id, sandbox = %sandbox.external_id, "removed an orphaned sandbox");
                }
                Err(error) => {
                    tracing::warn!(session = %context.session_id, sandbox = %sandbox.external_id, %error, "could not remove an orphaned sandbox");
                }
            }
        }
        Ok(())
    }

    async fn push(
        &self,
        context: &ToolContext,
        provider: &dyn SessionSandboxProvider,
        config: &SessionSandboxConfig,
        state: &mut SessionSandboxState,
        fresh: bool,
    ) -> std::result::Result<(), ToolExecutionResult> {
        let started = Instant::now();
        let lock = self.sandboxes.lock(context.session_id);
        let _held = lock.lock().await;
        let call = Call {
            context,
            provider,
            config,
        };
        let kind = self.push_inner(&call, state, fresh).await?;
        self.sandboxes
            .sync
            .observe(&[("direction", "push"), ("kind", kind)], started.elapsed());
        Ok(())
    }
}

/// Capabilities a pinned managed sandbox replaces in its session's agent,
/// as the platform's workers apply one (`apply_sandbox_to_capabilities`).
pub const REPLACED: &[&str] = &[
    "session_sandbox",
    "container_sandbox",
    "daytona",
    "e2b",
    "bashkit_shell",
    "session_file_system",
];

/// The managed sandbox entry of `definition`'s capabilities, the only one
/// the sandbox workspace reads. None when it has none or does not parse.
pub(crate) fn workspace_capabilities(
    definition: &Value,
) -> Arc<[everruns_contracts::CapabilityRef]> {
    crate::host::package(definition)
        .map(|package| {
            package
                .manifest()
                .capabilities
                .iter()
                .filter(|c| {
                    c.id() == everruns_capabilities::session_sandbox::SESSION_SANDBOX_CAPABILITY_ID
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// The sandbox capability's config a control plane pinned for a session
/// (`OrgSession.sandbox`), as a definition's capability entry.
pub fn capability_entry(sandbox: &Value) -> Option<Value> {
    sandbox["ref"]
        .as_str()
        .is_some_and(|id| {
            id == everruns_capabilities::session_sandbox::SESSION_SANDBOX_CAPABILITY_ID
        })
        .then(|| sandbox.clone())
}

#[cfg(test)]
#[path = "sandbox_tests.rs"]
mod tests;
