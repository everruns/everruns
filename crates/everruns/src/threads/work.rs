//! Persisted thread delivery obligations. The canonical journal decides whether
//! an input already ran. Live or unknown owners never authorize takeover.
use super::*;
use crate::local::{SqliteDb, process_identity, process_ownership};
use crate::sqlite::{self as sql, OptionalExtension, params};
use everruns_core::session_task::TaskOwnership;

pub(crate) struct ThreadWork {
    pub(super) db: SqliteDb,
    identity: Option<String>,
}
#[derive(Clone)]
pub(crate) struct Delivery {
    pub id: String,
    pub task: String,
    pub thread: SessionId,
    pub parent: SessionId,
    pub content: String,
    pub causes: crate::CausalContext,
    pub interrupted: bool,
}
impl ThreadWork {
    pub fn new(db: SqliteDb) -> Result<Self> {
        db.with_conn(|conn| {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS framework_thread_inputs (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                id TEXT NOT NULL UNIQUE, message_id TEXT NOT NULL, task TEXT NOT NULL, thread TEXT NOT NULL,
                parent TEXT NOT NULL, content TEXT NOT NULL, causes TEXT NOT NULL,
                done INTEGER NOT NULL DEFAULT 0, owner INTEGER, owner_identity TEXT, recovering INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE IF NOT EXISTS framework_thread_lifecycle (thread TEXT PRIMARY KEY,token TEXT NOT NULL,owner INTEGER NOT NULL,identity TEXT);
             CREATE TABLE IF NOT EXISTS framework_thread_owners (thread TEXT PRIMARY KEY,parent TEXT NOT NULL,owner INTEGER NOT NULL,identity TEXT);
             CREATE INDEX IF NOT EXISTS framework_thread_inputs_pending
             ON framework_thread_inputs(thread, done, seq);
             CREATE INDEX IF NOT EXISTS framework_thread_inputs_message ON framework_thread_inputs(thread,message_id);
             CREATE INDEX IF NOT EXISTS framework_thread_inputs_task
             ON framework_thread_inputs(task, done);",
            )
        })?;
        Ok(Self {
            db,
            identity: process_identity(std::process::id()),
        })
    }
    pub async fn lifecycle(&self, thread: SessionId) -> Result<LifecycleGuard> {
        let token = uuid::Uuid::new_v4().to_string();
        loop {
            let acquired = self.db.with_conn_mut(|conn| {
                let tx = conn.transaction_with_behavior(sql::TransactionBehavior::Immediate)?;
                let previous = tx.query_row("SELECT owner,identity FROM framework_thread_lifecycle WHERE thread=?1", [thread.to_string()],
                    |row| Ok((row.get::<_,u32>(0)?,row.get::<_,Option<String>>(1)?))).optional()?;
                if previous.is_some_and(|(pid,identity)| !owner_is_lost(pid,identity.as_deref())) { return Ok(false); }
                tx.execute("INSERT INTO framework_thread_lifecycle(thread,token,owner,identity) VALUES (?1,?2,?3,?4) ON CONFLICT(thread) DO UPDATE SET token=excluded.token,owner=excluded.owner,identity=excluded.identity",
                    params![thread.to_string(),token,std::process::id(),self.identity])?;
                tx.commit()?;
                Ok(true)
            })?;
            if acquired {
                return Ok(LifecycleGuard {
                    db: self.db.clone(),
                    thread,
                    token,
                });
            }
            everruns_contracts::rt::sleep(std::time::Duration::from_millis(10)).await;
        }
    }
    pub fn pending_assignment_ids(
        &self,
        thread: SessionId,
        assignment: &str,
    ) -> Result<Vec<String>> {
        Ok(self.db.with_conn(|conn| {
            let mut query = conn.prepare("SELECT id FROM framework_thread_inputs WHERE thread=?1 AND task=?2 AND done=0 ORDER BY seq")?;
            query.query_map(params![thread.to_string(),assignment],|row|row.get(0))?.collect()
        })?)
    }
    pub fn register_thread(&self, thread: SessionId, parent: SessionId) -> Result<()> {
        self.db.with_conn(|conn| conn.execute("INSERT INTO framework_thread_owners(thread,parent,owner,identity) VALUES (?1,?2,?3,?4) ON CONFLICT(thread) DO NOTHING",params![thread.to_string(),parent.to_string(),std::process::id(),self.identity]))?;
        Ok(())
    }
    pub fn owned(&self, thread: SessionId, parent: SessionId) -> Result<bool> {
        Ok(self.db.with_conn(|conn| conn.query_row("SELECT EXISTS(SELECT 1 FROM framework_thread_owners WHERE thread=?1 AND parent=?2)",params![thread.to_string(),parent.to_string()],|r| r.get(0)))?)
    }
    pub fn owner_lost(&self, thread: SessionId) -> Result<bool> {
        let owner = self.db.with_conn(|conn| {
            conn.query_row(
                "SELECT owner,identity FROM framework_thread_owners WHERE thread=?1",
                [thread.to_string()],
                |r| Ok((r.get::<_, u32>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()
        })?;
        Ok(owner.is_some_and(|(pid, identity)| owner_is_lost(pid, identity.as_deref())))
    }
    pub fn pending_task(&self, task: &str) -> Result<bool> {
        Ok(self.db.with_conn(|conn| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM framework_thread_inputs WHERE task=?1 AND done=0)",
                [task],
                |r| r.get(0),
            )
        })?)
    }
    pub fn live_lease(&self, thread: SessionId) -> Result<bool> {
        Ok(self.db.with_conn(|conn| conn.query_row("SELECT EXISTS(SELECT 1 FROM local_session_leases WHERE session_id=?1 AND holder IS NOT NULL AND expires_at_ms>?2)",params![thread.to_string(),chrono::Utc::now().timestamp_millis()],|r| r.get(0)))?)
    }
    pub fn has_input(&self, id: &str) -> Result<bool> {
        Ok(self.db.with_conn(|conn| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM framework_thread_inputs WHERE id=?1)",
                [id],
                |row| row.get(0),
            )
        })?)
    }
    pub fn has_task(&self, task: &str) -> Result<bool> {
        Ok(self.db.with_conn(|conn| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM framework_thread_inputs WHERE task=?1)",
                [task],
                |r| r.get(0),
            )
        })?)
    }
    pub fn enqueue(&self, d: &Delivery) -> Result<()> {
        let causes = serde_json::to_string(&d.causes.event_metadata())
            .map_err(|e| AgentLoopError::store(e.to_string()))?;
        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO framework_thread_inputs(id,task,thread,parent,content,causes,message_id)
             VALUES (?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(id) DO NOTHING",
                params![
                    d.id,
                    d.task,
                    d.thread.to_string(),
                    d.parent.to_string(),
                    d.content,
                    causes,
                    everruns_contracts::typed_id::MessageId::from_uuid(uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID,d.id.as_bytes())).to_string()
                ],
            )
        })?;
        let same=self.db.with_conn(|conn|conn.query_row("SELECT task=?1 AND thread=?2 AND parent=?3 AND content=?4 FROM framework_thread_inputs WHERE id=?5",params![d.task,d.thread.to_string(),d.parent.to_string(),d.content,d.id],|r|r.get::<_,bool>(0)))?;
        if !same {
            return Err(AgentLoopError::tool(
                "thread input identity conflicts with an existing delivery",
            ));
        }
        Ok(())
    }
    pub fn claim(&self, thread: SessionId) -> Result<Option<Delivery>> {
        self.claim_with(thread, false)
    }
    pub fn claim_steering(&self, thread: SessionId) -> Result<Option<Delivery>> {
        self.claim_with(thread, true)
    }
    fn claim_with(&self, thread: SessionId, steering: bool) -> Result<Option<Delivery>> {
        self.db
            .with_conn_mut(|conn| {
                let tx = conn.transaction_with_behavior(sql::TransactionBehavior::Immediate)?;
                let rows = {
                    let mut query=tx.prepare("SELECT id,task,parent,content,causes,owner,owner_identity,recovering FROM framework_thread_inputs WHERE thread=?1 AND done=0 ORDER BY seq")?;
                    query.query_map([thread.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,Option<u32>>(5)?,r.get::<_,Option<String>>(6)?,r.get::<_,bool>(7)?)))?.collect::<sql::Result<Vec<_>>>()?
                };
                let mut selected=None;
                for row in rows {
                    if let Some(owner)=row.5 {
                        if steering && owner==std::process::id() && row.6==self.identity { continue; }
                        if !owner_is_lost(owner,row.6.as_deref()) { return Ok(None); }
                    }
                    selected=Some(row);break;
                }
                let Some((id,task,parent,content,causes,owner,_identity,recovering))=selected else { return Ok(None); };
                let parent = parent.parse().map_err(|_| sql::Error::InvalidQuery)?;
                let metadata: Option<serde_json::Value> = serde_json::from_str(&causes).map_err(|_| sql::Error::InvalidQuery)?;
                let causes = crate::CausalContext::from_event_metadata(metadata.as_ref());
                tx.execute(
                    "UPDATE framework_thread_inputs SET owner=?1,recovering=MAX(recovering,?3),owner_identity=?4 WHERE id=?2",
                    params![std::process::id(), id,owner.is_some(),self.identity],
                )?;
                tx.commit()?;
                Ok(Some(Delivery {
                    id,
                    task,
                    thread,
                    parent,
                    content,
                    causes,
                    interrupted: recovering || owner.is_some(),
                }))
            })
            .map_err(AgentLoopError::from)
    }
    pub fn recovering_ids(&self, thread: SessionId) -> Result<Vec<String>> {
        // A supervisor may claim the child's epoch before the delivery worker
        // claims its outbox row. Inspect lost owners here too, so cleanup does
        // not depend on task scheduling order at startup.
        let rows=self.db.with_conn(|conn| {
            let mut query=conn.prepare("SELECT id,owner,recovering,owner_identity FROM framework_thread_inputs WHERE thread=?1 AND done=0 ORDER BY seq")?;
            query.query_map([thread.to_string()],|row| Ok((row.get::<_,String>(0)?,row.get::<_,Option<u32>>(1)?,row.get::<_,bool>(2)?,row.get::<_,Option<String>>(3)?)))?.collect::<sql::Result<Vec<_>>>()
        })?;
        Ok(rows
            .into_iter()
            .filter(|(_, owner, recovering, identity)| {
                *recovering || owner.is_some_and(|pid| owner_is_lost(pid, identity.as_deref()))
            })
            .map(|(id, _, _, _)| id)
            .collect())
    }
    pub fn commands_cleaned(&self, thread: SessionId) -> Result<()> {
        // Once this owner has stopped the old commands, periodic reconciliation
        // must not stop commands started by the resumed turn. A later crash is
        // detected again from the durable process owner, regardless of this flag.
        self.db.with_conn(|c| c.execute(
            "UPDATE framework_thread_inputs SET recovering=0 WHERE thread=?1 AND owner=?2 AND owner_identity=?3",
            params![thread.to_string(),std::process::id(),self.identity],
        ))?;
        Ok(())
    }
    pub fn input_for_message(
        &self,
        thread: SessionId,
        message: everruns_contracts::typed_id::MessageId,
    ) -> Result<Option<(String, String)>> {
        Ok(self.db.with_conn(|conn| {
            conn.query_row(
                "SELECT id,task FROM framework_thread_inputs WHERE thread=?1 AND message_id=?2",
                params![thread.to_string(), message.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
        })?)
    }
    pub fn finish(&self, id: &str) -> Result<()> {
        self.db.with_conn(|c| {
            c.execute(
                "UPDATE framework_thread_inputs SET done=1,owner=NULL WHERE id=?1",
                [id],
            )
        })?;
        Ok(())
    }
    pub fn release(&self, id: &str) -> Result<()> {
        self.db.with_conn(|c| {
            c.execute(
                "UPDATE framework_thread_inputs SET owner=NULL WHERE id=?1",
                [id],
            )
        })?;
        Ok(())
    }
}

/// Cross-process cleanup/reopen serialization. A process exit releases the
/// logical lock only after incarnation evidence proves its owner is gone.
/// Cancellation and normal return release it through Drop.
pub(crate) struct LifecycleGuard {
    db: SqliteDb,
    thread: SessionId,
    token: String,
}
impl Drop for LifecycleGuard {
    fn drop(&mut self) {
        let _ = self.db.with_conn(|conn| {
            conn.execute(
                "DELETE FROM framework_thread_lifecycle WHERE thread=?1 AND token=?2",
                params![self.thread.to_string(), self.token],
            )
        });
    }
}

fn owner_is_lost(pid: u32, identity: Option<&str>) -> bool {
    if process_ownership(pid) == TaskOwnership::OwnerLost {
        return true;
    }
    match (identity, process_identity(pid)) {
        (Some(recorded), Some(current)) => recorded != current,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn an_exited_zombie_thread_owner_is_lost_before_its_launcher_reaps_it() {
        let mut child = std::process::Command::new("/bin/true").spawn().unwrap();
        let pid = child.id();
        let result = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                if process_ownership(pid) == TaskOwnership::OwnerLost {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await;
        child.wait().unwrap();
        result.unwrap();
    }
    #[tokio::test]
    async fn lifecycle_locks_serialize_connections_and_fence_a_dead_owners_release() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("work.db");
        let first = ThreadWork::new(SqliteDb::open(&path).unwrap()).unwrap();
        let second = ThreadWork::new(SqliteDb::open(&path).unwrap()).unwrap();
        let thread = SessionId::new();
        let guard = first.lifecycle(thread).await.unwrap();
        let waiting = second.lifecycle(thread);
        tokio::pin!(waiting);
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(std::future::Future::poll(waiting.as_mut(), &mut cx).is_pending());
        drop(guard);
        let old = waiting.await.unwrap();
        second.db.with_conn(|conn|conn.execute("UPDATE framework_thread_lifecycle SET identity='previous-incarnation' WHERE thread=?1",[thread.to_string()])).unwrap();
        let replacement = first.lifecycle(thread).await.unwrap();
        drop(old);
        let waiting = second.lifecycle(thread);
        tokio::pin!(waiting);
        assert!(
            std::future::Future::poll(waiting.as_mut(), &mut cx).is_pending(),
            "a stale token cannot release its replacement"
        );
        drop(replacement);
        drop(waiting.await.unwrap());
    }
    #[test]
    fn a_reused_pid_does_not_hide_the_lost_owner_but_a_live_owner_blocks_replay() {
        let db = SqliteDb::open_in_memory().unwrap();
        let work = ThreadWork::new(db.clone()).unwrap();
        let thread = SessionId::new();
        let parent = SessionId::new();
        work.register_thread(thread, parent).unwrap();
        assert!(!work.owner_lost(thread).unwrap());
        let d = Delivery {
            id: "input".into(),
            task: "assignment".into(),
            thread,
            parent,
            content: "brief".into(),
            causes: Default::default(),
            interrupted: false,
        };
        work.enqueue(&d).unwrap();
        assert!(work.claim(thread).unwrap().is_some());
        assert!(work.claim(thread).unwrap().is_none());
        db.with_conn(|conn|conn.execute("UPDATE framework_thread_inputs SET owner_identity='previous-process-incarnation' WHERE id='input'",[])).unwrap();
        assert!(
            work.claim(thread).unwrap().unwrap().interrupted,
            "the current PID cannot own an old incarnation's input"
        );
        work.release("input").unwrap();
        assert!(
            work.claim(thread).unwrap().unwrap().interrupted,
            "recovery intent survives an intermediate delivery failure"
        );
    }
    #[test]
    fn input_identity_conflicts_are_refused_without_replacing_the_first_content() {
        let db = SqliteDb::open_in_memory().unwrap();
        let work = ThreadWork::new(db).unwrap();
        let mut d = Delivery {
            id: "input".into(),
            task: "assignment".into(),
            thread: SessionId::new(),
            parent: SessionId::new(),
            content: "first".into(),
            causes: Default::default(),
            interrupted: false,
        };
        work.enqueue(&d).unwrap();
        d.content = "conflict".into();
        assert!(work.enqueue(&d).is_err());
        assert_eq!(work.claim(d.thread).unwrap().unwrap().content, "first");
    }
}
