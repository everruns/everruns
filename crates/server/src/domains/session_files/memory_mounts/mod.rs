// Live routing for server-managed Memory mounts.
//
// A Memory mount used to be a *snapshot*: `apply_capability_mounts` copied the
// Memory's files into `session_files` when the session was created, so a write
// landed in that session's private copy and died with it. Two sessions of the
// same agent, or two chat threads of the same operator, therefore never saw
// each other's notes. `knowledge/runtime-resources/memory.md` always specified
// write-through; this module is it.
//
// Routing is resolved per call against `memory_files`, so a read sees what
// another session wrote a moment ago and a write is durable the moment it
// returns. Nothing is copied.
//
// Only the **server-managed** mounts route here (`/memory/agent`,
// `/memory/user`, `/memory/shared`). They are derivable from the session row
// alone, which is what makes the resolver durable across a restart without a
// mount table: an org-configured `memory` capability mount names an arbitrary
// `mem_` id that only the session's capability config knows, so those keep the
// existing snapshot behavior until that config is persisted somewhere the file
// service can read.
//
// To keep user memory private, `/memory/user` is resolved from the session's
// person ([`session_person`]), and the file service is keyed by *workspace*. For the default one-session workspace the
// two ids are equal; an attached shared workspace has a different key, finds no
// session row, and therefore gets no mounts at all. A shared workspace can
// never route into a private Memory.

use crate::domains::session_files::refusal;
use everruns_contracts::error_causes::WithCauses as _;
use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use parking_lot::RwLock;
use uuid::Uuid;

use crate::domains::memory::files::{MemoryFileService, MemoryFsError, NewFileInput};
use crate::storage::StorageBackend;
use crate::storage::{
    CreateMemoryRow, MemoryFileInfoRow, MemoryRow, RoomFileAuthor, RoomFileChange, RoomFileStore,
};
use everruns_contracts::runtime::memory::{
    AgentMemoryConfig, MemoryAccess, MemoryStoreKey, MemoryStoreScope, entry_location,
    parse_entry_file,
};
use everruns_contracts::typed_id::ActorId;
use everruns_core::builtins::AGENT_MEMORY_CAPABILITY_ID;

/// Whose private memory a session has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryPerson {
    User(Uuid),
    /// Someone in a channel who has no Everruns account.
    Actor(ActorId),
}

/// The person whose `/memory/user` this session has, if any.
///
/// THREAT[TM-TENANT-013]: a channel's sessions belong to whoever set the
/// channel up, who is not the one talking in them. Their memory is that of
/// the only person in the conversation, and there is none once a second one
/// joins; otherwise a stranger's direct message would read the owner's notes.
pub async fn session_person(
    db: &StorageBackend,
    session: &crate::storage::SessionRow,
) -> Result<Option<MemoryPerson>> {
    if db.is_playground_session(session.id).await? {
        return Ok(None);
    }
    // A helper works for the conversation that started it.
    let root = match session.parent_session_id {
        Some(_) => match db.get_run_root(session.id).await? {
            Some(root) => db.get_session_unscoped(root).await?,
            None => None,
        },
        None => None,
    };
    let session = root.as_ref().unwrap_or(session);
    if session.channel_id.is_none()
        && let Some(owner) = session.resolved_owner_user_id
    {
        return Ok(Some(MemoryPerson::User(owner)));
    }
    let Some(actor) =
        crate::domains::data_plane::personal::person(db, session.org_id, session.id).await?
    else {
        return Ok(None);
    };
    let user: Option<Uuid> = sqlx::query_scalar(
        "SELECT management_user_id FROM actor_bindings
          WHERE org_id = $1 AND actor_id = $2 AND status = 'active'
            AND management_user_id IS NOT NULL LIMIT 1",
    )
    .bind(session.org_id)
    .bind(actor)
    .fetch_optional(db.pool())
    .await?;
    Ok(Some(match user {
        Some(user) => MemoryPerson::User(user),
        None => MemoryPerson::Actor(actor),
    }))
}

/// Mount point of the memory owned by the session's host agent.
pub const AGENT_MEMORY_MOUNT_PATH: &str = "/memory/agent";
/// Mount point of the session owner's private memory.
pub const USER_MEMORY_MOUNT_PATH: &str = "/memory/user";
/// Mount point of the memory shared by every session of one chat surface.
pub const SHARED_MEMORY_MOUNT_PATH: &str = "/memory/shared";
/// Mount point of the folder shared by every agent in one run
/// (`knowledge/runtime-resources/threads.md`, Shared files).
pub const TEAM_FOLDER_MOUNT_PATH: &str = "/shared";
/// Mount point of a room's shared files in an agent's room session
/// (`knowledge/runtime-resources/rooms.md`).
pub const ROOM_FOLDER_MOUNT_PATH: &str = "/room";

/// A room's files mounted in one member's room session: changes go through
/// the room file store, so each one is versioned under that member.
#[derive(Debug, Clone, Copy)]
pub struct RoomMount {
    pub store: RoomFileStore,
    pub author: RoomFileAuthor,
}

/// One resolved mount: where it hangs and which Memory backs it.
#[derive(Debug, Clone)]
pub struct MemoryMount {
    pub org_id: i64,
    pub memory_id: Uuid,
    pub mount_path: String,
    /// Source-backed Memories are read-only whatever the mount says.
    pub readonly: bool,
    /// Set for a room's folder: writes are versioned room file changes.
    pub room: Option<RoomMount>,
}

impl MemoryMount {
    /// The path *inside* the Memory for a session path under this mount, or
    /// `None` when the path is outside it.
    ///
    /// The mount root itself maps to the Memory root, so `/memory/agent` lists
    /// the Memory's `/`.
    fn inner_path(&self, path: &str) -> Option<String> {
        if path == self.mount_path {
            return Some("/".to_string());
        }
        let rest = path.strip_prefix(&self.mount_path)?;
        rest.starts_with('/').then(|| rest.to_string())
    }

    /// True when `path` is a strict ancestor of this mount's root, so a listing
    /// of `path` must show the mount as a directory entry.
    fn is_ancestor_dir(&self, path: &str) -> bool {
        let prefix = if path == "/" {
            "/".to_string()
        } else {
            format!("{path}/")
        };
        self.mount_path.starts_with(&prefix) && self.mount_path != path
    }

    /// The immediate child of `path` on the way to this mount's root, e.g.
    /// `/memory` when listing `/` and the mount is `/memory/agent`.
    fn child_segment_of(&self, path: &str) -> Option<String> {
        if !self.is_ancestor_dir(path) {
            return None;
        }
        let base = if path == "/" { "" } else { path };
        let rest = self.mount_path.strip_prefix(base)?.trim_start_matches('/');
        let segment = rest.split('/').next()?;
        Some(format!("{base}/{segment}"))
    }
}

/// Resolves and serves the server-managed Memory mounts of one workspace.
pub struct MemoryMountRouter {
    db: Arc<StorageBackend>,
    files: MemoryFileService,
    /// Resolution is three or four queries; a session's mounts do not change
    /// after creation, so resolve once per process per workspace.
    cache: RwLock<HashMap<Uuid, Arc<Vec<MemoryMount>>>>,
}

impl MemoryMountRouter {
    pub fn new(db: Arc<StorageBackend>) -> Self {
        Self {
            files: MemoryFileService::new(db.clone()),
            db,
            cache: RwLock::new(HashMap::new()),
        }
    }

    /// Drop a workspace's cached mounts (session deleted, or mounts changed).
    pub fn evict(&self, workspace_id: &Uuid) {
        self.cache.write().remove(workspace_id);
    }

    /// The mounts of one workspace, resolved from its session row.
    pub async fn mounts_for(&self, workspace_id: Uuid) -> Arc<Vec<MemoryMount>> {
        // Application bindings can change after session creation, including
        // on an ancestor or Room. Re-resolve those before using a mount cache.
        let session = self
            .db
            .get_session_unscoped(everruns_contracts::typed_id::SessionId::from_uuid(
                workspace_id,
            ))
            .await
            .ok()
            .flatten();
        let mutable = session.as_ref().is_some_and(|s| {
            s.channel_id.is_some() || s.parent_session_id.is_some() || s.source == "room"
        });
        if !mutable && let Some(cached) = self.cache.read().get(&workspace_id) {
            return cached.clone();
        }
        let (mounts, cacheable) = self.resolve(workspace_id).await.unwrap_or_else(|error| {
            // A resolution failure must not take down file access: fall back to
            // "no mounts", which is the pre-write-through behavior.
            tracing::warn!(
                workspace_id = %workspace_id,
                error = %error.with_causes(),
                "failed to resolve memory mounts; serving workspace files only"
            );
            (Vec::new(), true)
        });
        let resolved = Arc::new(mounts);
        if cacheable && !mutable {
            self.cache.write().insert(workspace_id, resolved.clone());
        }
        resolved
    }

    /// The workspace's mounts, and whether they are final. A room session
    /// resolved before the wake bound it to its room is not: its `/room`
    /// mount appears once the binding exists.
    async fn resolve(&self, workspace_id: Uuid) -> Result<(Vec<MemoryMount>, bool)> {
        let Some(session) = self
            .db
            .get_session_unscoped(everruns_contracts::typed_id::SessionId::from_uuid(
                workspace_id,
            ))
            .await?
        else {
            // A shared workspace, or a workspace with no session: no
            // server-managed memory, by design.
            return Ok((Vec::new(), true));
        };

        let mut mounts = Vec::new();
        match self.agent_memory_config(&session).await? {
            Some(config) => self.push_v2_stores(&mut mounts, &session, &config).await?,
            None => {
                // Without the Memory capability, the agent and person stores
                // stay reachable as files when they already exist.
                if let Some(agent_id) = session.agent_id {
                    self.push_scoped(
                        &mut mounts,
                        session.org_id,
                        "agent",
                        Some(agent_id),
                        None,
                        AGENT_MEMORY_MOUNT_PATH,
                    )
                    .await?;
                }
                if let Some(MemoryPerson::User(user_id)) =
                    session_person(&self.db, &session).await?
                {
                    self.push_scoped(
                        &mut mounts,
                        session.org_id,
                        "user",
                        None,
                        Some(user_id),
                        USER_MEMORY_MOUNT_PATH,
                    )
                    .await?;
                }
            }
        }
        if let Some(name) = self.shared_memory_name(&session).await? {
            self.push_named(&mut mounts, session.org_id, &name, SHARED_MEMORY_MOUNT_PATH)
                .await?;
        }

        if let Some(root) = self.team_folder_owner(&session).await? {
            let memory = self.db.ensure_run_memory(session.org_id, root).await?;
            mounts.push(mount_from_row(&memory, TEAM_FOLDER_MOUNT_PATH));
        }

        let mut cacheable = true;
        match self
            .db
            .find_room_agent_session_by_session(session.id)
            .await?
        {
            Some(binding) => {
                let store = self
                    .db
                    .ensure_room_memory(session.org_id, binding.room_id)
                    .await?;
                mounts.push(MemoryMount {
                    org_id: session.org_id,
                    memory_id: store.memory_id,
                    mount_path: ROOM_FOLDER_MOUNT_PATH.to_string(),
                    readonly: false,
                    room: Some(RoomMount {
                        store,
                        author: RoomFileAuthor {
                            member_id: Some(binding.member_id),
                            session_id: Some(session.id),
                        },
                    }),
                });
            }
            None => cacheable = session.source != "room",
        }

        if let Some((application_id, status)) = self
            .db
            .application_for_session(session.org_id, session.id)
            .await?
        {
            cacheable = false;
            if status == "published" {
                for resource in self.db.application_resources(application_id).await? {
                    if resource.kind
                        != crate::domains::applications::ApplicationResourceKind::Memory
                    {
                        continue;
                    }
                    let memory = self
                        .db
                        .get_memory(session.org_id, resource.resource_id.parse()?)
                        .await?
                        .ok_or_else(|| anyhow!("Application memory unavailable"))?;
                    if memory.status != "active" || memory.scope != "org" {
                        continue;
                    }
                    let mut mount =
                        mount_from_row(&memory, &format!("/application/memory/{}", resource.slug));
                    mount.readonly = memory.is_readonly || !resource.writable;
                    mounts.push(mount);
                }
            }
        }

        // Longest mount path first so resolution is unambiguous if one ever
        // nests inside another.
        mounts.sort_by_key(|mount| std::cmp::Reverse(mount.mount_path.len()));
        Ok((mounts, cacheable))
    }

    /// The session's `agent_memory` configuration: the agent's attachment,
    /// else its harness's. `None` when neither has the capability.
    async fn agent_memory_config(
        &self,
        session: &crate::storage::SessionRow,
    ) -> Result<Option<AgentMemoryConfig>> {
        let parse = |value: &serde_json::Value| {
            AgentMemoryConfig::from_value(value).unwrap_or_else(|error| {
                tracing::warn!(error = %error.with_causes(), "invalid agent_memory config; using defaults");
                AgentMemoryConfig::default()
            })
        };
        if let Some(agent_id) = session.agent_id
            && let Some(row) = self
                .db
                .get_agent_capabilities(agent_id.uuid())
                .await?
                .into_iter()
                .find(|row| row.capability_id == AGENT_MEMORY_CAPABILITY_ID)
        {
            return Ok(Some(parse(&row.config)));
        }
        if let Some(harness_id) = session.harness_id
            && let Some(row) = self
                .db
                .get_harness_capabilities(harness_id.uuid())
                .await?
                .into_iter()
                .find(|row| row.capability_id == AGENT_MEMORY_CAPABILITY_ID)
        {
            return Ok(Some(parse(&row.config)));
        }
        Ok(None)
    }

    /// Mount every store the `agent_memory` config switches on and this
    /// session has an owner for, creating stores on first use.
    ///
    /// Decisions:
    /// - team: owned by the coordinator agent, the agent of the run's first
    ///   session, so it outlives any one run; a first session owns it only
    ///   when its agent starts other agents (Spawn agents or Threads).
    /// - parent: the agent memory of the agent of the session that started
    ///   this one, if it has one; never created on the parent's behalf.
    /// - a named memory is created on first attach, like the shared surface
    ///   memory, so attaching one is all it takes.
    async fn push_v2_stores(
        &self,
        mounts: &mut Vec<MemoryMount>,
        session: &crate::storage::SessionRow,
        config: &AgentMemoryConfig,
    ) -> Result<()> {
        let org_id = session.org_id;
        let mut push = |memory: MemoryRow, store: &MemoryStoreKey, access: MemoryAccess| {
            let mut mount = mount_from_row(&memory, &store.mount_path());
            mount.readonly = mount.readonly || !access.writable();
            mounts.push(mount);
        };
        for (store, access) in config.stores() {
            let memory = match store.scope {
                MemoryStoreScope::Agent => match session.agent_id {
                    Some(agent) => Some(
                        self.ensure_owned(org_id, "agent", Some(agent), None)
                            .await?,
                    ),
                    None => None,
                },
                MemoryStoreScope::User => match session_person(&self.db, session).await? {
                    Some(MemoryPerson::User(user)) => {
                        Some(self.ensure_owned(org_id, "user", None, Some(user)).await?)
                    }
                    Some(MemoryPerson::Actor(actor)) => {
                        Some(self.db.ensure_actor_memory(org_id, actor).await?)
                    }
                    None => None,
                },
                MemoryStoreScope::Org => {
                    Some(ensure_shared_memory(&self.db, org_id, ORG_MEMORY_NAME).await?)
                }
                MemoryStoreScope::Team => match self.team_coordinator(session).await? {
                    Some(agent) => {
                        Some(self.ensure_owned(org_id, "team", Some(agent), None).await?)
                    }
                    None => None,
                },
                MemoryStoreScope::Parent => match self.parent_agent(session).await? {
                    Some(agent) => self
                        .db
                        .get_memory_by_scope_owner(org_id, "agent", Some(agent), None)
                        .await?
                        .filter(|memory| memory.status == "active"),
                    None => None,
                },
                MemoryStoreScope::Named => match store.name.as_deref() {
                    Some(name) => Some(ensure_shared_memory(&self.db, org_id, name).await?),
                    None => None,
                },
            };
            if let Some(memory) = memory {
                push(memory, &store, access);
            }
        }
        Ok(())
    }

    /// Whether the agent of `session` keeps private notes about people.
    pub async fn keeps_person_memory(&self, session: &crate::storage::SessionRow) -> Result<bool> {
        Ok(self
            .agent_memory_config(session)
            .await?
            .is_some_and(|config| {
                config
                    .stores()
                    .iter()
                    .any(|(store, _)| store.scope == MemoryStoreScope::User)
            }))
    }

    async fn ensure_owned(
        &self,
        org_id: i64,
        scope: &str,
        owner_agent_id: Option<everruns_contracts::typed_id::AgentId>,
        owner_user_id: Option<Uuid>,
    ) -> Result<MemoryRow> {
        ensure_owned_memory(&self.db, org_id, scope, owner_agent_id, owner_user_id).await
    }

    /// The agent that owns this session's team memory.
    async fn team_coordinator(
        &self,
        session: &crate::storage::SessionRow,
    ) -> Result<Option<everruns_contracts::typed_id::AgentId>> {
        let Some(root) = self.team_folder_owner(session).await? else {
            return Ok(None);
        };
        if root == session.id {
            return Ok(session.agent_id);
        }
        Ok(self
            .db
            .get_session_unscoped(root)
            .await?
            .and_then(|row| row.agent_id))
    }

    /// The agent of the session that started this one.
    async fn parent_agent(
        &self,
        session: &crate::storage::SessionRow,
    ) -> Result<Option<everruns_contracts::typed_id::AgentId>> {
        let Some(parent) = session.parent_session_id else {
            return Ok(None);
        };
        Ok(self
            .db
            .get_session_unscoped(parent)
            .await?
            .and_then(|row| row.agent_id))
    }

    /// The first session of the run whose shared folder `session` sees.
    ///
    /// Decision: every session started under another one sees its run's
    /// folder, and a first session sees it when its agent starts other agents
    /// (Spawn agents or Threads), so the parent reads what its children wrote.
    /// Both are fixed for the session's life, which keeps the per-process
    /// mount cache truthful on every replica.
    async fn team_folder_owner(
        &self,
        session: &crate::storage::SessionRow,
    ) -> Result<Option<everruns_contracts::typed_id::SessionId>> {
        use everruns_contracts::capability::delegation::{
            SPAWN_AGENTS_CAPABILITY_ID, THREADS_CAPABILITY_ID,
        };
        if session.parent_session_id.is_some() {
            return self.db.get_run_root(session.id).await;
        }
        let Some(agent_id) = session.agent_id else {
            return Ok(None);
        };
        let starts_agents = self
            .db
            .get_agent_capabilities(agent_id.uuid())
            .await?
            .iter()
            .any(|capability| {
                capability.capability_id == SPAWN_AGENTS_CAPABILITY_ID
                    || capability.capability_id == THREADS_CAPABILITY_ID
            });
        Ok(starts_agents.then_some(session.id))
    }

    /// Preserve the operator namespace across the Agent migration and resumed sessions.
    pub(crate) async fn shared_memory_name(
        &self,
        session: &crate::storage::SessionRow,
    ) -> Result<Option<String>> {
        if crate::platform_chat_agent::is_platform_chat(&self.db, session.org_id, session.agent_id)
            .await?
        {
            return Ok(Some(PLATFORM_CHAT_SHARED_MEMORY_NAME.to_string()));
        }
        // Legacy custom bindings retain their original shared namespace.
        match session.harness_id {
            Some(id) => Ok(self
                .db
                .get_harness(session.org_id, id)
                .await?
                .filter(|h| h.is_built_in)
                .and_then(|h| shared_memory_name_for_harness(&h.name))),
            None => Ok(None),
        }
    }

    async fn push_scoped(
        &self,
        mounts: &mut Vec<MemoryMount>,
        org_id: i64,
        scope: &str,
        owner_agent_id: Option<everruns_contracts::typed_id::AgentId>,
        owner_user_id: Option<Uuid>,
        mount_path: &str,
    ) -> Result<()> {
        let memory = self
            .db
            .get_memory_by_scope_owner(org_id, scope, owner_agent_id, owner_user_id)
            .await?
            .filter(|memory| memory.status == "active");
        if let Some(memory) = memory {
            mounts.push(mount_from_row(&memory, mount_path));
        }
        Ok(())
    }

    async fn push_named(
        &self,
        mounts: &mut Vec<MemoryMount>,
        org_id: i64,
        name: &str,
        mount_path: &str,
    ) -> Result<()> {
        let memory = ensure_shared_memory(&self.db, org_id, name).await?;
        mounts.push(mount_from_row(&memory, mount_path));
        Ok(())
    }

    /// Resolve a session path to the Memory that serves it.
    pub async fn route(&self, workspace_id: Uuid, path: &str) -> Option<(MemoryMount, String)> {
        let mounts = self.mounts_for(workspace_id).await;
        mounts
            .iter()
            .find_map(|mount| mount.inner_path(path).map(|inner| (mount.clone(), inner)))
    }

    /// Mounts whose root sits below `path`, so a listing of `path` shows them.
    pub async fn mounts_below(&self, workspace_id: Uuid, path: &str) -> Vec<String> {
        let mounts = self.mounts_for(workspace_id).await;
        let mut segments: Vec<String> = mounts
            .iter()
            .filter_map(|mount| mount.child_segment_of(path))
            .collect();
        segments.sort();
        segments.dedup();
        segments
    }

    /// Every mount of this workspace, for recursive listings.
    pub async fn all_mounts(&self, workspace_id: Uuid) -> Arc<Vec<MemoryMount>> {
        self.mounts_for(workspace_id).await
    }

    async fn memory_row(&self, mount: &MemoryMount) -> Result<MemoryRow> {
        self.db
            .get_memory_by_id(mount.org_id, mount.memory_id)
            .await?
            .ok_or_else(|| refusal::not_found("mounted memory no longer exists"))
    }

    pub async fn read_file(&self, mount: &MemoryMount, inner: &str) -> Result<Option<Vec<u8>>> {
        match self.files.read_file(mount.memory_id, inner).await {
            Ok(read) => Ok(Some(read.content)),
            Err(MemoryFsError::NotFound) => Ok(None),
            Err(MemoryFsError::IsDirectory) => Ok(None),
            Err(error) => Err(map_error(error)),
        }
    }

    pub async fn stat(
        &self,
        mount: &MemoryMount,
        inner: &str,
    ) -> Result<Option<MemoryFileInfoRow>> {
        match self.files.stat(mount.memory_id, inner).await {
            Ok(info) => Ok(Some(info)),
            Err(MemoryFsError::NotFound) => Ok(None),
            Err(error) => Err(map_error(error)),
        }
    }

    pub async fn list_directory(
        &self,
        mount: &MemoryMount,
        inner: &str,
    ) -> Result<Vec<MemoryFileInfoRow>> {
        match self.files.list_directory(mount.memory_id, inner).await {
            Ok(entries) => Ok(entries),
            // The mount root always exists as a directory even when the Memory
            // has no files yet; an empty listing is the truthful answer.
            Err(MemoryFsError::NotFound) if inner == "/" => Ok(Vec::new()),
            Err(error) => Err(map_error(error)),
        }
    }

    pub async fn list_all(&self, mount: &MemoryMount) -> Result<Vec<MemoryFileInfoRow>> {
        Ok(self
            .db
            .list_all_memory_files(mount.memory_id)
            .await?
            .into_iter()
            .map(|row| MemoryFileInfoRow {
                id: row.id,
                memory_id: row.memory_id,
                path: row.path,
                is_directory: row.is_directory,
                size_bytes: row.size_bytes,
                content_hash: row.content_hash,
                created_at: row.created_at,
                updated_at: row.updated_at,
            })
            .collect())
    }

    pub async fn writable_for_dreaming(&self, mount: &MemoryMount) -> Result<bool> {
        let memory = self.memory_row(mount).await?;
        Ok(!mount.readonly && !memory.is_readonly && memory.status == "active")
    }
    pub async fn create_file_if_absent(
        &self,
        mount: &MemoryMount,
        inner: &str,
        content: &str,
    ) -> Result<bool> {
        self.ensure_writable(mount)?;
        check_entry_write(&mount.mount_path, inner, content.as_bytes())?;
        if let Some(room) = mount.room {
            return match self
                .write_room(room, inner, content.as_bytes(), Some(0))
                .await?
            {
                RoomFileChange::Done(_) => Ok(true),
                RoomFileChange::Conflict { .. } => Ok(false),
                other => Err(room_error(other)),
            };
        }
        // Lock lifecycle while atomically creating: an archive or concurrent edit cannot be overwritten.
        let written=sqlx::query("WITH writable AS (SELECT id FROM memories WHERE id=$1 AND org_id=$2 AND status='active' AND NOT is_readonly FOR SHARE) INSERT INTO memory_files(memory_id,path,content,is_directory,size_bytes) SELECT id,$3,$4,false,$5 FROM writable ON CONFLICT(memory_id,path) DO NOTHING")
            .bind(mount.memory_id).bind(mount.org_id).bind(inner).bind(content.as_bytes()).bind(content.len() as i64).execute(self.db.pool()).await?;
        Ok(written.rows_affected() == 1)
    }

    pub async fn write_file(
        &self,
        mount: &MemoryMount,
        inner: &str,
        content: Vec<u8>,
    ) -> Result<()> {
        self.ensure_writable(mount)?;
        check_entry_write(&mount.mount_path, inner, &content)?;
        if let Some(room) = mount.room {
            return match self.write_room(room, inner, &content, None).await? {
                RoomFileChange::Done(_) => Ok(()),
                other => Err(room_error(other)),
            };
        }
        let memory = self.memory_row(mount).await?;
        match self
            .files
            .update_file(&memory, inner, content.clone())
            .await
        {
            Ok(_) => Ok(()),
            Err(MemoryFsError::NotFound) => self
                .files
                .create_file(
                    &memory,
                    NewFileInput {
                        path: inner.to_string(),
                        content: Some(content),
                        is_directory: false,
                    },
                )
                .await
                .map(|_| ())
                .map_err(map_error),
            Err(error) => Err(map_error(error)),
        }
    }

    pub async fn create_directory(&self, mount: &MemoryMount, inner: &str) -> Result<()> {
        self.ensure_writable(mount)?;
        if inner == "/" {
            return Ok(());
        }
        let memory = self.memory_row(mount).await?;
        match self
            .files
            .create_file(
                &memory,
                NewFileInput {
                    path: inner.to_string(),
                    content: None,
                    is_directory: true,
                },
            )
            .await
        {
            Ok(_) => Ok(()),
            // Creating a directory that already exists is not an error for the
            // session filesystem's `ensure_directory_exists` callers.
            Err(MemoryFsError::Conflict(_)) => Ok(()),
            Err(error) => Err(map_error(error)),
        }
    }

    pub async fn delete(&self, mount: &MemoryMount, inner: &str, recursive: bool) -> Result<bool> {
        self.ensure_writable(mount)?;
        if let Some(room) = mount.room {
            return self.delete_room(mount, room, inner, recursive).await;
        }
        let memory = self.memory_row(mount).await?;
        match self.files.delete(&memory, inner, recursive).await {
            Ok(count) => Ok(count > 0),
            Err(MemoryFsError::NotFound) => Ok(false),
            Err(error) => Err(map_error(error)),
        }
    }

    async fn write_room(
        &self,
        room: RoomMount,
        inner: &str,
        content: &[u8],
        expected: Option<i32>,
    ) -> Result<RoomFileChange> {
        if content.len() > crate::domains::rooms::MAX_FILE_BYTES {
            return Err(refusal::too_large(format!(
                "A room file is at most {} bytes",
                crate::domains::rooms::MAX_FILE_BYTES
            )));
        }
        self.db
            .write_room_file(
                room.store,
                inner,
                content,
                expected,
                "write",
                None,
                room.author,
            )
            .await
    }

    /// Delete under `/room`: each file is a versioned room file delete, then
    /// the folders that held them go.
    async fn delete_room(
        &self,
        mount: &MemoryMount,
        room: RoomMount,
        inner: &str,
        recursive: bool,
    ) -> Result<bool> {
        let Some(info) = self.stat(mount, inner).await? else {
            return Ok(false);
        };
        if !info.is_directory {
            return match self
                .db
                .delete_room_file(room.store, inner, None, room.author)
                .await?
            {
                RoomFileChange::Done(_) => Ok(true),
                RoomFileChange::NotFound => Ok(false),
                other => Err(room_error(other)),
            };
        }
        if recursive {
            let prefix = format!("{inner}/");
            for file in self.list_all(mount).await? {
                if !file.is_directory && file.path.starts_with(&prefix) {
                    self.db
                        .delete_room_file(room.store, &file.path, None, room.author)
                        .await?;
                }
            }
        }
        let memory = self.memory_row(mount).await?;
        match self.files.delete(&memory, inner, recursive).await {
            Ok(count) => Ok(count > 0),
            Err(MemoryFsError::NotFound) => Ok(false),
            Err(error) => Err(map_error(error)),
        }
    }

    fn ensure_writable(&self, mount: &MemoryMount) -> Result<()> {
        if mount.readonly {
            return Err(refusal::read_only(format!(
                "Cannot modify readonly file under {}",
                mount.mount_path
            )));
        }
        Ok(())
    }
}

/// Legacy built-in bindings retain the operator namespace after harness retirement.
// THREAT[TM-TENANT-015]: This allowlist preserves existing sharing only. New platform
// conversations are keyed on the managed built-in Agent, never a user-authored name.
pub fn shared_memory_name_for_harness(harness_name: &str) -> Option<String> {
    match harness_name {
        "platform-chat" | "platform-chat-v2" => Some(PLATFORM_CHAT_SHARED_MEMORY_NAME.to_string()),
        _ => None,
    }
}

/// `memories.name` of the organization's default memory, `/memory/org`.
/// Reserved as a store name, so no named memory can take it.
pub const ORG_MEMORY_NAME: &str = "org";

/// The agent, user or team memory of one owner, created on first use. The
/// loser of a creation race reads the winner's row.
pub(crate) async fn ensure_owned_memory(
    db: &StorageBackend,
    org_id: i64,
    scope: &str,
    owner_agent_id: Option<everruns_contracts::typed_id::AgentId>,
    owner_user_id: Option<Uuid>,
) -> Result<MemoryRow> {
    let find = || async {
        Ok::<_, anyhow::Error>(
            db.get_memory_by_scope_owner(org_id, scope, owner_agent_id, owner_user_id)
                .await?
                .filter(|memory| memory.status == "active"),
        )
    };
    if let Some(memory) = find().await? {
        return Ok(memory);
    }
    let owner = owner_agent_id
        .map(|id| id.uuid().simple().to_string())
        .or_else(|| owner_user_id.map(|id| id.simple().to_string()))
        .unwrap_or_default();
    let created = db
        .create_memory(
            org_id,
            CreateMemoryRow {
                public_id: everruns_contracts::typed_id::MemoryId::new().to_string(),
                name: format!("{scope}-memory-{owner}"),
                description: Some(format!("Server-managed {scope} memory.")),
                scope: scope.to_string(),
                owner_agent_id,
                owner_user_id,
                source_type: "manual".to_string(),
                source_config: serde_json::json!({}),
                is_readonly: false,
                sync_status: "idle".to_string(),
                owner_principal_id: None,
                resolved_owner_user_id: None,
            },
        )
        .await;
    match created {
        Ok(memory) => Ok(memory),
        Err(error) => find().await?.ok_or(error),
    }
}

/// Refuse an entry file that would not parse, so every entry in a store is
/// one the engine can read (`everruns_core::builtins::agent_memory`).
/// Only `/memory/<store>` mounts hold entries; other mounts are plain files.
pub fn check_entry_write(mount_path: &str, inner: &str, content: &[u8]) -> Result<()> {
    let Some(label) = mount_path.strip_prefix("/memory/") else {
        return Ok(());
    };
    if entry_location(inner).is_none() {
        return Ok(());
    }
    let Ok(store) = MemoryStoreKey::parse(label) else {
        return Ok(());
    };
    let text = std::str::from_utf8(content).map_err(|_| {
        refusal::invalid_content(format!(
            "{mount_path}{inner}: a memory entry is UTF-8 Markdown"
        ))
    })?;
    parse_entry_file(&store, inner, text)
        .map(|_| ())
        .map_err(|error| refusal::invalid_content(format!("not saved: {error}")))
}

/// Reserved `memories.name` of the Platform Chat shared memory.
///
/// `UNIQUE(org_id, name)` on live rows is what makes a reserved name a
/// sufficient key: no scope, no migration, and no id a built-in harness
/// definition would have to know.
pub const PLATFORM_CHAT_SHARED_MEMORY_NAME: &str = "platform-chat-shared";

/// Creation and resumed-session routing use the same reserved name. A second
/// chat may win creation; adopt its row instead of falling back to private files.
pub(crate) async fn ensure_shared_memory(
    db: &StorageBackend,
    org_id: i64,
    name: &str,
) -> Result<MemoryRow> {
    let find = |rows: Vec<MemoryRow>| {
        rows.into_iter()
            .find(|row| row.name == name && row.status == "active")
    };
    if let Some(memory) = find(db.list_memories(org_id, None, false).await?) {
        return Ok(memory);
    }
    let created = db
        .create_memory(
            org_id,
            CreateMemoryRow {
                public_id: everruns_contracts::typed_id::MemoryId::new().to_string(),
                name: name.to_string(),
                description: Some(
                    "Shared memory for every session of this chat surface.".to_string(),
                ),
                scope: "org".to_string(),
                owner_agent_id: None,
                owner_user_id: None,
                source_type: "manual".to_string(),
                source_config: serde_json::json!({}),
                is_readonly: false,
                sync_status: "idle".to_string(),
                owner_principal_id: None,
                resolved_owner_user_id: None,
            },
        )
        .await;
    match created {
        Ok(memory) => Ok(memory),
        Err(error) => find(db.list_memories(org_id, None, false).await?).ok_or(error),
    }
}

fn mount_from_row(memory: &MemoryRow, mount_path: &str) -> MemoryMount {
    MemoryMount {
        org_id: memory.org_id,
        memory_id: memory.id,
        mount_path: mount_path.to_string(),
        readonly: memory.is_readonly,
        room: None,
    }
}

fn room_error(change: RoomFileChange) -> anyhow::Error {
    match change {
        RoomFileChange::Done(_) => anyhow!("room file change succeeded"),
        RoomFileChange::Conflict { .. } => refusal::changed("the room file changed; read it again"),
        RoomFileChange::NotFound => refusal::not_found("not found"),
        RoomFileChange::WrongKind(why) => refusal::invalid_path(why),
    }
}

fn map_error(error: MemoryFsError) -> anyhow::Error {
    let message = error.to_string();
    match error {
        MemoryFsError::MemoryNotFound | MemoryFsError::NotFound => refusal::not_found(message),
        MemoryFsError::Readonly => refusal::read_only(message),
        MemoryFsError::InvalidPath(_)
        | MemoryFsError::IsDirectory
        | MemoryFsError::NotDirectory => refusal::invalid_path(message),
        MemoryFsError::InvalidEntry(_) => refusal::invalid_content(message),
        MemoryFsError::InvalidPattern(_) => refusal::invalid_pattern(message),
        MemoryFsError::Conflict(_) => refusal::exists(message),
        MemoryFsError::DirectoryNotEmpty => refusal::not_empty(message),
        MemoryFsError::Other(fault) => fault,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mount(path: &str) -> MemoryMount {
        MemoryMount {
            org_id: 1,
            memory_id: Uuid::nil(),
            mount_path: path.to_string(),
            readonly: false,
            room: None,
        }
    }

    #[test]
    fn mount_root_maps_to_memory_root() {
        assert_eq!(
            mount("/memory/agent")
                .inner_path("/memory/agent")
                .as_deref(),
            Some("/")
        );
    }

    #[test]
    fn paths_under_the_mount_keep_their_suffix() {
        let mount = mount("/memory/shared");
        assert_eq!(
            mount.inner_path("/memory/shared/notes/a.md").as_deref(),
            Some("/notes/a.md")
        );
    }

    /// A sibling whose name merely starts with the mount path must not route:
    /// `/memory/userland` is workspace state, not the private memory.
    #[test]
    fn sibling_prefixes_do_not_route() {
        let mount = mount("/memory/user");
        assert!(mount.inner_path("/memory/userland/a.md").is_none());
        assert!(mount.inner_path("/memory/users").is_none());
        assert!(mount.inner_path("/workspace/other").is_none());
    }

    #[test]
    fn listing_an_ancestor_shows_the_mount_on_the_way_down() {
        let mount = mount("/memory/agent");
        assert_eq!(mount.child_segment_of("/").as_deref(), Some("/memory"));
        assert_eq!(
            mount.child_segment_of("/memory").as_deref(),
            Some("/memory/agent")
        );
        // Not an ancestor of itself, and not of an unrelated directory.
        assert!(mount.child_segment_of("/memory/agent").is_none());
        assert!(mount.child_segment_of("/notes").is_none());
    }
}

#[cfg(test)]
mod v2_tests;
