//! Moving a running v1 session onto its org's data plane (data plane v2,
//! Phase C, decision 4A): the session keeps its id, record and history, and
//! from then on runs on a shard.
//!
//! Decisions:
//! - Switch first, then import. The move marks the session as the data
//!   plane's ([`MOVING`]) in the same transaction that records the move, so
//!   from that moment no message reaches the platform's workers; the
//!   control plane refuses its messages ("moving, send again") until the
//!   import is done. The shard does too: the session is created there
//!   closed to messages (`importing`), so one the edge routes straight to
//!   the shard is refused alike, and only the move's last step opens it
//!   ([`session_commands::ACTIVATE`]), after everything below is in. Only a session with no turn running or waiting is
//!   switched, and the move then waits out a turn that started just before
//!   the switch. A turn waiting on tool results is not moved: its call would
//!   be left without an answer.
//! - The import is what a fork carries (`fork_plane.rs`): the conversation
//!   (the people's and the agent's messages with their text and media; tool
//!   calls and their results stay behind, a seeded call without its result
//!   would be refused by a model provider), the values and secrets, the
//!   workspace's files, and the SQL databases, each whole (a fork leaves
//!   those with its parent, as on v1; a move takes the session's own). The v1 log itself stays where it is, in the control
//!   plane's `events`, never deleted; the move records where it ends
//!   (`dp_session_moves.from_sequence`).
//! - Bounded: the newest messages that fit one seed call
//!   ([`SEED_BYTES`], [`SEED_MESSAGES`]); a file larger than a shard holds
//!   stays behind. What stayed behind is in the move's report, never
//!   silently dropped.
//! - A bound secret stays behind: a shard has no egress binding yet, and
//!   copying it unbound would widen where it may be sent.
//! - Resumable: every step is retry-safe (the create, a seed only while the
//!   session is empty, files written only where absent, storage set to the
//!   same values, a database imported again as the same file, the session
//!   opened once more), so a move that stopped midway is run again and
//!   continues.
//! - The session's own settings go with the create as its layer, as for a
//!   session created on a data plane with them (`sessions::session_layer`);
//!   the capabilities its record holds are the resolved set and stay with
//!   its agent.

use std::time::{Duration, Instant};

use base64::Engine as _;
use everruns_contracts::runtime::config_layer::AgentConfigOverlay;
use everruns_contracts::runtime::session_file::InitialFile;
use everruns_contracts::session_commands;
use everruns_contracts::typed_id::SessionId;
use everruns_core::{INPUT_MESSAGE, OUTPUT_MESSAGE_COMPLETED};
use serde::Serialize;
use serde_json::{Value, json};

use super::session_plane::{SessionPlane, conversation_message};
use super::{ControlPlane, DataPlane, org_public};
use crate::storage::SessionRow;

/// The most a seeded conversation carries, serialized.
pub const SEED_BYTES: usize = 1 << 20;
/// The most messages it carries.
pub const SEED_MESSAGES: usize = 4_000;
/// Files sent in one call, base64 encoded, before a call is sent.
const FILES_BATCH_BYTES: usize = 1 << 20;
/// Empty files and long paths must not accumulate without a count bound.
const FILES_BATCH_COUNT: usize = 128;
/// The largest file a shard holds (`crates/agentd/src/api_files.rs`).
const FILE_MAX: i64 = 32 * 1024 * 1024;

/// What a move carried and what stayed behind.
#[derive(Debug, Default, Clone, Serialize, PartialEq)]
pub struct MoveReport {
    pub messages: usize,
    /// The oldest messages left out to fit the seed.
    pub messages_left: usize,
    pub values: usize,
    pub secrets: usize,
    pub files: usize,
    /// SQL databases, each imported whole.
    pub databases: usize,
    /// What stayed behind, and why.
    pub left_behind: Vec<String>,
    /// The conversation was not seeded: the session already held history
    /// on its shard (a message reached it first).
    pub seed_refused: bool,
}

/// How a move ended.
#[derive(Debug, PartialEq)]
pub enum Moved {
    Done(MoveReport),
    /// Not moved, and why (nothing changed).
    Skipped(String),
    /// Not moved because the data plane would not take it
    /// ([`check_session`]): it stays on v1, untouched, and why.
    Refused(String),
}

/// Whether the v1 session `row` runs or waits on a turn now.
async fn busy(cp: &ControlPlane, row: &SessionRow) -> anyhow::Result<Option<String>> {
    match row.status.as_str() {
        "waiting_for_tool_results" => {
            return Ok(Some(
                "a turn is waiting on tool results; answer or cancel it first".into(),
            ));
        }
        "active" => return Ok(Some("a turn is running".into())),
        _ => {}
    }
    let Some(actor) = cp.db.get_session_actor(row.id).await? else {
        return Ok(None);
    };
    let leased = actor.lease_holder.is_some()
        && actor
            .lease_expires_at
            .is_some_and(|at| at > chrono::Utc::now());
    if leased || actor.runnable_since.is_some() || actor.consumed_seq < actor.inbox_seq {
        return Ok(Some("a turn is running or about to".into()));
    }
    Ok(None)
}

/// The last v1 event of a session moved from v1, whose earlier events,
/// trace and cost stay in the control plane; `None` for a session that
/// started on the data plane, or one not moved yet. Reads that answer for
/// the whole session (Trace, Cost, spend) put that history first.
pub async fn v1_history_end(
    db: &crate::storage::Database,
    session: SessionId,
) -> anyhow::Result<Option<i32>> {
    Ok(db
        .dp_session_move(&session.to_string())
        .await?
        .filter(|moved| moved.state == "done")
        .and_then(|moved| moved.from_sequence)
        .filter(|last| *last > 0))
}

/// Move `session` of `org_id` onto its data plane, waiting up to `drain`
/// for a turn that started just before the switch.
pub async fn move_session(
    cp: &ControlPlane,
    org_id: i64,
    session: SessionId,
    drain: Duration,
) -> anyhow::Result<Moved> {
    let org = cp
        .db
        .dp_org(org_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("org {org_id} is not on a data plane"))?;
    let row = cp
        .db
        .get_session(org_id, session)
        .await?
        .ok_or_else(|| anyhow::anyhow!("org {org_id} has no session {session}"))?;
    let harness_id = row
        .harness_id
        .ok_or_else(|| anyhow::anyhow!("session {session} has no harness"))?;
    let public = session.to_string();
    match cp.db.dp_session_move(&public).await? {
        Some(moved) if moved.state == "done" => {
            return Ok(Moved::Skipped("already moved".into()));
        }
        Some(_) => {}
        None => {
            if cp.db.dp_session_on_data_plane(&public).await? {
                return Ok(Moved::Skipped("already on the data plane".into()));
            }
            if let Some(reason) = busy(cp, &row).await? {
                return Ok(Moved::Skipped(reason));
            }
            // Asked before the switch: a session the data plane would refuse
            // used to be switched first and then left closed to messages
            // until a fix shipped (org moves, 2026-12-02).
            if let Err(error) = check(cp, org_id, &row, harness_id).await {
                return Ok(Moved::Refused(format!("{error:#}")));
            }
            let (key, _) = crate::domains::agent_definitions::key_for(
                &cp.db,
                org_id,
                harness_id,
                row.agent_id,
            )
            .await?;
            if !cp
                .db
                .dp_begin_session_move(org_id, &public, &org.data_plane_id, &key)
                .await?
            {
                return Ok(Moved::Skipped("already on the data plane".into()));
            }
        }
    }

    // Switched: no new turn starts on v1. Wait out one that started just
    // before the switch.
    let deadline = Instant::now() + drain;
    loop {
        let row = cp
            .db
            .get_session(org_id, session)
            .await?
            .ok_or_else(|| anyhow::anyhow!("session {session} went away"))?;
        match busy(cp, &row).await? {
            None => break,
            Some(reason) if Instant::now() >= deadline => {
                anyhow::bail!(
                    "{session} is switched but {reason}; its messages wait until the move is run again"
                );
            }
            Some(_) => tokio::time::sleep(Duration::from_millis(500)).await,
        }
    }

    let mut report = MoveReport::default();
    // No v1 turn runs from here on, so the box v1 started is idle for good.
    // A pause that fails does not stop the move: the box still has its
    // provider's own idle stop.
    if let Err(error) = super::sandboxes::pause_v1(cp, session).await {
        report
            .left_behind
            .push(format!("v1 sandbox not paused: {error:#}"));
    }
    super::sessions::create_on_plane(
        cp,
        org_id,
        session,
        harness_id,
        row.agent_id,
        super::sessions::Joining {
            initial_files: &[],
            layer: layer(&row),
            importing: true,
            check: false,
        },
    )
    .await?;
    let plane = SessionPlane::with(cp, org_id, session)
        .await?
        .ok_or_else(|| anyhow::anyhow!("{session} is not marked as the data plane's"))?;

    let from_sequence = seed(cp, &plane, session, &mut report).await?;
    storage(cp, &org, &plane, session, &mut report).await?;
    files(cp, &plane, &row, &mut report).await?;
    databases(cp, &plane, session, &mut report).await?;
    // Imported: the shard takes its messages from now on.
    plane
        .command(&session_commands::ACTIVATE, &json!({}))
        .await?;

    cp.db
        .dp_finish_session_move(&public, from_sequence, &serde_json::to_value(&report)?)
        .await?;
    Ok(Moved::Done(report))
}

/// Whether `org_id`'s data plane would take the v1 session `session`'s
/// move, changing nothing about the session: the create a move starts with,
/// only asked (`sessions::Joining::check`). What follows the create (files,
/// databases, the seed) is bounded and reported per item, and a move that
/// stops there is resumed by running it again.
pub async fn check_session(
    cp: &ControlPlane,
    org_id: i64,
    session: SessionId,
) -> anyhow::Result<()> {
    let row = cp
        .db
        .get_session(org_id, session)
        .await?
        .ok_or_else(|| anyhow::anyhow!("org {org_id} has no session {session}"))?;
    let harness_id = row
        .harness_id
        .ok_or_else(|| anyhow::anyhow!("session {session} has no harness"))?;
    check(cp, org_id, &row, harness_id).await
}

async fn check(
    cp: &ControlPlane,
    org_id: i64,
    row: &SessionRow,
    harness_id: everruns_contracts::typed_id::HarnessId,
) -> anyhow::Result<()> {
    super::sessions::create_on_plane(
        cp,
        org_id,
        row.id,
        harness_id,
        row.agent_id,
        super::sessions::Joining {
            initial_files: &[],
            layer: layer(row),
            importing: true,
            check: true,
        },
    )
    .await
    .map(|_| ())
}

/// The session's own settings, as a layer over its agent.
pub(crate) fn layer(row: &SessionRow) -> Option<AgentConfigOverlay> {
    let layer = AgentConfigOverlay {
        system_prompt: row
            .system_prompt
            .clone()
            .filter(|prompt| !prompt.trim().is_empty()),
        tools: serde_json::from_value(row.tools.clone()).unwrap_or_default(),
        mcp_servers: serde_json::from_value(row.mcp_servers.clone()).unwrap_or_default(),
        network_access: row
            .network_access
            .clone()
            .and_then(|value| serde_json::from_value(value).ok()),
        max_iterations: crate::max_iterations::from_db(row.max_iterations),
        parallel_tool_calls: row.parallel_tool_calls,
        default_model_id: row.model_id,
        // Its own capabilities (a sandbox one is stripped later, the data
        // plane pins its own) and a room's explicit sends, as a new v2
        // session's layer carries them (`sessions::session_layer`): a moved
        // session lost both (v2 parity S1).
        capabilities: serde_json::from_value(row.capabilities.clone()).unwrap_or_default(),
        communication: row
            .hints
            .as_ref()
            .and_then(|hints| {
                hints.get(everruns_contracts::runtime::config_layer::COMMUNICATION_HINT)
            })
            .and_then(|value| serde_json::from_value(value.clone()).ok()),
        ..AgentConfigOverlay::default()
    };
    let empty = layer.system_prompt.is_none()
        && layer.capabilities.is_empty()
        && layer.communication.is_none()
        && layer.tools.is_empty()
        && layer.mcp_servers.is_empty()
        && layer.network_access.is_none()
        && layer.max_iterations.is_none()
        && layer.parallel_tool_calls.is_none()
        && layer.default_model_id.is_none();
    (!empty).then_some(layer)
}

/// Seed the conversation; the last v1 event read.
async fn seed(
    cp: &ControlPlane,
    plane: &SessionPlane,
    session: SessionId,
    report: &mut MoveReport,
) -> anyhow::Result<Option<i32>> {
    // The v1 table itself, not the events port: the session is already
    // switched, so the port would answer from its (still empty) shard.
    // Read newest first, page by page and only the message events, so a
    // session with large diagnostic events is never loaded whole.
    let from_sequence = cp.db.last_event_sequence(session).await?;
    let mut page = crate::storage::ListEventsParams {
        session_id: session,
        before_sequence: from_sequence.map(|last| last.saturating_add(1)),
        filter_types: vec![INPUT_MESSAGE.into(), OUTPUT_MESSAGE_COMPLETED.into()],
        order_desc: true,
        limit: Some(500),
        ..Default::default()
    };
    // The newest that fit.
    let mut bytes = 0;
    let mut kept = Vec::new();
    let mut total = 0;
    let mut full = false;
    loop {
        let (rows, more) = cp
            .db
            .list_events_advanced_page(&page, crate::services::event::EVENT_PAGE_MAX_BYTES)
            .await?;
        for row in &rows {
            page.before_sequence = Some(row.sequence);
            let Some(message) = conversation_message(&row.event_type, &row.data) else {
                continue;
            };
            total += 1;
            if full {
                continue;
            }
            let size = serde_json::to_vec(&message)?.len();
            if kept.len() == SEED_MESSAGES || bytes + size > SEED_BYTES {
                full = true;
                continue;
            }
            bytes += size;
            kept.push(message);
        }
        if !more {
            break;
        }
    }
    kept.reverse();
    report.messages = kept.len();
    report.messages_left = total - kept.len();
    if report.messages_left > 0 {
        report.left_behind.push(format!(
            "the {} oldest messages (the seed holds the newest {})",
            report.messages_left, report.messages
        ));
    }
    if !kept.is_empty() {
        let command = uuid::Uuid::new_v5(&session.uuid(), b"everruns.move");
        let reply = plane
            .command(
                &session_commands::SEED,
                &json!({ "command": command, "messages": kept }),
            )
            .await?;
        // False when the session already held history: a retried move, or
        // a message that reached the shard first.
        report.seed_refused = reply["seeded"] == false;
    }
    Ok(from_sequence)
}

/// Copy the values and secrets; a secret is sealed for the session with the
/// org's data key.
async fn storage(
    cp: &ControlPlane,
    org: &crate::storage::DpOrgRow,
    plane: &SessionPlane,
    session: SessionId,
    report: &mut MoveReport,
) -> anyhow::Result<()> {
    for key in cp.db.list_session_keys(session.uuid()).await? {
        if let Some(row) = cp
            .db
            .get_session_key_value(session.uuid(), &key.key)
            .await?
        {
            plane
                .command(
                    &session_commands::STORAGE,
                    &json!({ "kind": "set_value", "key": row.key, "value": row.value }),
                )
                .await?;
            report.values += 1;
        }
    }
    let secrets = cp.db.list_session_secrets(session.uuid()).await?;
    if secrets.is_empty() {
        return Ok(());
    }
    let data_key = cp.data_key(org)?;
    let org_id = org_public(org.org_id);
    for secret in secrets {
        let Some(row) = cp
            .db
            .get_session_secret(session.uuid(), &secret.name)
            .await?
        else {
            continue;
        };
        if row.binding.is_some() {
            report.left_behind.push(format!(
                "bound secret {}: a shard has no egress binding yet",
                row.name
            ));
            continue;
        }
        let value = cp.encryption()?.decrypt_to_string(&row.value_encrypted)?;
        let sealed = everruns_contracts::dataplane_seal::seal_session_secret(
            &data_key,
            &org.data_key_id,
            &org_id,
            &session.to_string(),
            &row.name,
            &value,
        )
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        plane
            .command(
                &session_commands::STORAGE,
                &json!({ "kind": "set_secret", "name": row.name, "sealed": sealed }),
            )
            .await?;
        report.secrets += 1;
    }
    Ok(())
}

/// Copy the workspace's files, each written only where nothing is yet.
async fn files(
    cp: &ControlPlane,
    plane: &SessionPlane,
    row: &SessionRow,
    report: &mut MoveReport,
) -> anyhow::Result<()> {
    let listed = cp.db.list_all_session_files(row.workspace_id).await?;
    let mut seeder = FileSeeder::new(plane);
    for info in listed.into_iter().filter(|info| !info.is_directory) {
        if info.size_bytes > FILE_MAX {
            report.left_behind.push(format!(
                "file {} ({} bytes): larger than a shard holds",
                info.path, info.size_bytes
            ));
            continue;
        }
        let Some(file) = cp.db.get_session_file(row.workspace_id, &info.path).await? else {
            continue;
        };
        let content = file.content.unwrap_or_default();
        let (content, encoding) = match String::from_utf8(content) {
            Ok(text) => (text, "text"),
            Err(bytes) => (
                base64::engine::general_purpose::STANDARD.encode(bytes.into_bytes()),
                "base64",
            ),
        };
        seeder
            .push(InitialFile {
                path: file.path,
                content,
                encoding: encoding.into(),
                is_readonly: file.is_readonly,
            })
            .await?;
        report.files += 1;
    }
    seeder.finish().await
}

/// The session's SQL databases, each imported whole: v1 keeps a database
/// as its pages, which in order are its SQLite file. A database is never
/// left behind: both planes hold the same limits, so one that does not go
/// stops the move, and the session stays closed until the move is run
/// again.
async fn databases(
    cp: &ControlPlane,
    plane: &SessionPlane,
    session: SessionId,
    report: &mut MoveReport,
) -> anyhow::Result<()> {
    for database in cp.db.list_session_databases(session).await? {
        // Deleted since it was listed.
        let Some((_, pages)) = cp.db.load_session_database_pages(database.id).await? else {
            continue;
        };
        let file = crate::session_sqldb::pages::image(&pages)?;
        let reply = plane
            .command(
                &session_commands::SQLDB,
                &json!({
                    "op": "import",
                    "name": database.name,
                    "file": base64::engine::general_purpose::STANDARD.encode(file),
                }),
            )
            .await?;
        if reply["result"] != "done" {
            anyhow::bail!(
                "database {} was not imported: {}",
                database.name,
                reply["message"].as_str().unwrap_or("no answer")
            );
        }
        report.databases += 1;
    }
    Ok(())
}

/// Files written into a session on its shard, in `seed` calls of about a
/// megabyte each (a larger file goes alone), at most 128 files per call.
/// Moves, forks and attachment staging share the same bound.
pub(crate) struct FileSeeder<'a> {
    plane: &'a dyn DataPlane,
    org: &'a str,
    session: SessionId,
    batch: Vec<InitialFile>,
    bytes: usize,
}

impl<'a> FileSeeder<'a> {
    pub(crate) fn new(plane: &'a SessionPlane) -> Self {
        Self::for_session(plane.plane.as_ref(), &plane.org, plane.session)
    }

    pub(crate) fn for_session(plane: &'a dyn DataPlane, org: &'a str, session: SessionId) -> Self {
        Self {
            plane,
            org,
            session,
            batch: Vec::new(),
            bytes: 0,
        }
    }

    pub(crate) async fn push(&mut self, file: InitialFile) -> anyhow::Result<()> {
        if !self.batch.is_empty()
            && (self.bytes + file.content.len() > FILES_BATCH_BYTES
                || self.batch.len() >= FILES_BATCH_COUNT)
        {
            self.send().await?;
        }
        self.bytes += file.content.len();
        self.batch.push(file);
        Ok(())
    }

    pub(crate) async fn finish(mut self) -> anyhow::Result<()> {
        if !self.batch.is_empty() {
            self.send().await?;
        }
        Ok(())
    }

    async fn send(&mut self) -> anyhow::Result<()> {
        let files = std::mem::take(&mut self.batch);
        self.bytes = 0;
        let reply: Value = self
            .plane
            .session_command(
                self.org,
                self.session,
                &session_commands::FS,
                &json!({ "op": "seed", "files": files }),
            )
            .await?;
        if reply["result"] == "failed" {
            anyhow::bail!(
                "the files were not copied: {}",
                reply["message"].as_str().unwrap_or("unknown reason")
            );
        }
        Ok(())
    }
}

/// Copy every file of `parent` into `child` (a fork's files); how many.
/// One `snapshot` of the parent's files, or file by file when the
/// workspace is larger than a snapshot carries.
pub(crate) async fn copy_files(
    parent: &SessionPlane,
    child: &SessionPlane,
) -> anyhow::Result<usize> {
    let mut seeder = FileSeeder::new(child);
    let mut copied = 0;
    let snapshot = fs(parent, json!({ "op": "snapshot" })).await?;
    match snapshot {
        Ok(value) => {
            for file in value["files"].as_array().into_iter().flatten() {
                seeder.push(initial(file, file["path"].as_str())?).await?;
                copied += 1;
            }
        }
        // Larger than one snapshot carries: file by file.
        Err(413) => {
            let listed = fs(
                parent,
                json!({ "op": "get", "path": "/", "recursive": true }),
            )
            .await?
            .map_err(|status| anyhow::anyhow!("the parent's files were not listed: {status}"))?;
            for info in listed["data"].as_array().into_iter().flatten() {
                if info["is_directory"] == true {
                    continue;
                }
                let path = info["path"].as_str().unwrap_or_default();
                let Ok(mut file) = fs(parent, json!({ "op": "raw", "path": path })).await? else {
                    continue;
                };
                file["readonly"] = info["is_readonly"].clone();
                seeder.push(initial(&file, Some(path))?).await?;
                copied += 1;
            }
        }
        Err(status) => anyhow::bail!("the parent's files were not read: {status}"),
    }
    seeder.finish().await?;
    Ok(copied)
}

/// A workspace call on `plane`: its value, or the status it failed with.
async fn fs(
    plane: &SessionPlane,
    op: serde_json::Value,
) -> anyhow::Result<Result<serde_json::Value, u64>> {
    let reply = plane.command(&session_commands::FS, &op).await?;
    Ok(match reply["result"].as_str() {
        Some("done") => Ok(reply["value"].clone()),
        _ => Err(reply["status"].as_u64().unwrap_or(500)),
    })
}

fn initial(file: &serde_json::Value, path: Option<&str>) -> anyhow::Result<InitialFile> {
    Ok(InitialFile {
        path: path
            .ok_or_else(|| anyhow::anyhow!("a file without a path"))?
            .to_owned(),
        content: file["content"].as_str().unwrap_or_default().to_owned(),
        encoding: file["encoding"].as_str().unwrap_or("text").to_owned(),
        is_readonly: file["readonly"].as_bool().unwrap_or(false),
    })
}

/// Move `org_id`'s v1 sessions (not deleted; archived ones too with
/// `archived`), one at a time. The org must
/// already be on its data plane, so its new sessions are created there.
pub async fn move_org(
    cp: &ControlPlane,
    org_id: i64,
    archived: bool,
    drain: Duration,
) -> anyhow::Result<Vec<(SessionId, anyhow::Result<Moved>)>> {
    anyhow::ensure!(
        cp.db.dp_org(org_id).await?.is_some(),
        "org {org_id} is not on a data plane"
    );
    let mut outcomes = Vec::new();
    // By id, after the last one seen: a skipped session stays v1.
    let mut after = uuid::Uuid::nil();
    loop {
        let page = cp.db.dp_v1_sessions(org_id, archived, after, 200).await?;
        let Some(last) = page.last() else {
            return Ok(outcomes);
        };
        after = *last;
        for id in page {
            let session = SessionId::from_uuid(id);
            let outcome = move_session(cp, org_id, session, drain).await;
            outcomes.push((session, outcome));
        }
    }
}

/// [`check_session`] for each of `org_id`'s v1 sessions (not deleted;
/// archived ones too with `archived`), moving none: what a move of the org
/// would refuse, and why. The org must already be on its data plane.
pub async fn check_org(
    cp: &ControlPlane,
    org_id: i64,
    archived: bool,
) -> anyhow::Result<Vec<(SessionId, anyhow::Result<()>)>> {
    anyhow::ensure!(
        cp.db.dp_org(org_id).await?.is_some(),
        "org {org_id} is not on a data plane"
    );
    let mut outcomes = Vec::new();
    let mut after = uuid::Uuid::nil();
    loop {
        let page = cp.db.dp_v1_sessions(org_id, archived, after, 200).await?;
        let Some(last) = page.last() else {
            return Ok(outcomes);
        };
        after = *last;
        for id in page {
            let session = SessionId::from_uuid(id);
            // A session switched by an earlier move is resumed, not checked.
            if cp.db.dp_session_move(&session.to_string()).await?.is_some() {
                continue;
            }
            outcomes.push((session, check_session(cp, org_id, session).await));
        }
    }
}

/// Pause the v1 sandboxes that `org_id`'s already-moved sessions left
/// running: moves before the move itself paused them ([`move_session`])
/// left the box and its record behind, and neither the data plane's idle
/// sweep nor the v1 one reaches a moved session. One outcome per session,
/// `Ok(true)` when a box was paused.
pub async fn settle_moved_sandboxes(
    cp: &ControlPlane,
    org_id: i64,
) -> anyhow::Result<Vec<(String, anyhow::Result<bool>)>> {
    let mut outcomes = Vec::new();
    for public in cp.db.dp_moved_with_v1_sandbox(org_id).await? {
        let outcome = match public.parse::<SessionId>() {
            Ok(session) => super::sandboxes::pause_v1(cp, session).await,
            Err(error) => Err(anyhow::anyhow!("not a session id: {error}")),
        };
        outcomes.push((public, outcome));
    }
    Ok(outcomes)
}

/// What a batch move did to one org ([`move_orgs`]).
#[derive(Debug, Default, serde::Serialize)]
pub struct OrgMoved {
    pub org_id: i64,
    /// Whether the batch put the org on the data plane first.
    pub enabled: bool,
    pub moved: usize,
    /// Sessions in a turn, left on v1 for a later run.
    pub skipped: usize,
    /// Sessions the data plane would not take, left on v1 untouched; their
    /// reasons are in `failures`.
    pub refused: usize,
    pub failed: usize,
    /// Why each failed session did not move, as `session: error`.
    pub failures: Vec<String>,
    /// Why the org itself was not moved (it is on another data plane, or
    /// enabling it failed); its sessions were not touched.
    pub error: Option<String>,
}

/// Move each org in `orgs` onto data plane `plane`, one after another:
/// enable it there when it is still v1, then move every v1 session of it
/// ([`move_org`]). An org already on another data plane is reported and
/// left alone. A failure in one org never stops the batch; run it again to
/// pick up what was skipped or failed, since moved sessions and enabled
/// orgs are skipped the second time and a session switched by a failed
/// move is resumed.
pub async fn move_orgs(
    cp: &ControlPlane,
    plane: &str,
    orgs: &[i64],
    archived: bool,
    drain: Duration,
) -> Vec<OrgMoved> {
    let mut out = Vec::with_capacity(orgs.len());
    for &org_id in orgs {
        let mut report = OrgMoved {
            org_id,
            ..OrgMoved::default()
        };
        match cp.db.dp_org(org_id).await {
            Ok(Some(row)) if row.data_plane_id != plane => {
                report.error = Some(format!("on data plane {}, not {plane}", row.data_plane_id));
                out.push(report);
                continue;
            }
            Ok(Some(_)) => {}
            Ok(None) => match super::enable_org(cp, org_id, plane).await {
                Ok(_) => report.enabled = true,
                Err(error) => {
                    report.error = Some(format!("enable: {error:#}"));
                    out.push(report);
                    continue;
                }
            },
            Err(error) => {
                report.error = Some(format!("{error:#}"));
                out.push(report);
                continue;
            }
        }
        match move_org(cp, org_id, archived, drain).await {
            Ok(outcomes) => {
                for (session, outcome) in outcomes {
                    match outcome {
                        Ok(Moved::Done(_)) => report.moved += 1,
                        Ok(Moved::Skipped(_)) => report.skipped += 1,
                        Ok(Moved::Refused(reason)) => {
                            report.refused += 1;
                            report
                                .failures
                                .push(format!("{session}: refused: {reason}"));
                        }
                        Err(error) => {
                            report.failed += 1;
                            report.failures.push(format!("{session}: {error:#}"));
                        }
                    }
                }
            }
            Err(error) => report.error = Some(format!("{error:#}")),
        }
        out.push(report);
    }
    out
}
