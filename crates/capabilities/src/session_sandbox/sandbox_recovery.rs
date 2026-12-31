use everruns_contracts::error_causes::WithCauses as _;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, Weak};

use everruns_core::event_emitter::EventEmitter;
use everruns_core::events::{EventContext, EventData, EventRequest, SandboxLifecycleData};
use everruns_core::tool_context::ToolContext;
use everruns_core::tools::ToolExecutionResult;

use super::{
    SessionSandboxConfig, SessionSandboxProvider, SessionSandboxState, SessionSandboxStatus,
    now_rfc3339, save_session_sandbox_state,
};

type SessionSandboxLock = tokio::sync::Mutex<()>;

static SESSION_SANDBOX_LOCKS: LazyLock<Mutex<HashMap<String, Weak<SessionSandboxLock>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(super) fn lifecycle_lock(
    session_id: everruns_contracts::typed_id::SessionId,
) -> Arc<SessionSandboxLock> {
    let mut locks = SESSION_SANDBOX_LOCKS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    locks.retain(|_, lock| lock.strong_count() > 0);
    let key = session_id.to_string();
    if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(SessionSandboxLock::new(()));
    locks.insert(key, Arc::downgrade(&lock));
    lock
}

async fn emit_lifecycle_event(
    context: &ToolContext,
    state: &SessionSandboxState,
    previous_instance_id: &str,
    recovered: bool,
) {
    let Some(emitter) = context.event_emitter.as_ref() else {
        return;
    };
    let data = SandboxLifecycleData {
        sandbox_id: state.sandbox.as_ref().map(|sandbox| sandbox.id.to_string()),
        provider: state.provider.clone(),
        previous_instance_id: previous_instance_id.to_string(),
        current_instance_id: recovered.then(|| state.instance.external_id.clone()),
        generation: state.sandbox.as_ref().map(|sandbox| sandbox.generation),
        process_state_lost: true,
    };
    let event_data = if recovered {
        EventData::SandboxRecovered(data)
    } else {
        EventData::SandboxInstanceLost(data)
    };
    let request = EventRequest::new(
        context.session_id,
        context
            .event_context
            .clone()
            .unwrap_or_else(EventContext::empty),
        event_data,
    );
    if let Err(error) = emitter.emit(request).await {
        tracing::warn!(error = %error.with_causes(), "failed to emit managed Sandbox lifecycle event");
    }
}

/// Where a replaced sandbox's state holds the notice its agent has not seen
/// yet. The next command the agent runs carries it (`take_replacement_notice`).
pub(super) const REPLACED_NOTICE_KEY: &str = "replaced_notice";

/// The agent's next command learns that the sandbox it knew is gone.
///
/// Decision (owner, 2026-12-07): restore is eventual. A lost sandbox is not
/// rebuilt to look like the old one; a new one gets the session's files, and
/// the agent is told what survived so it decides what to redo.
fn mark_replaced(state: &mut SessionSandboxState, previous_instance_id: &str) {
    if !state.instance.metadata.is_object() {
        state.instance.metadata = serde_json::json!({});
    }
    state.instance.metadata[REPLACED_NOTICE_KEY] = serde_json::json!({
        "previous_instance_id": previous_instance_id,
        "at": now_rfc3339(),
    });
}

/// What the agent is told after its sandbox was replaced.
pub const REPLACEMENT_NOTICE: &str = "Your sandbox was replaced: the previous one was lost. \
The session's files were put back into /workspace. Everything else the old sandbox held \
is gone: installed packages, running processes, build outputs, and files you did not keep \
with keep_file. Check what you still need and set it up again.";

/// Take the pending replacement notice, if any, and record that the agent
/// has seen it. Saved only when there was one.
pub async fn take_replacement_notice(
    context: &ToolContext,
    state: &mut SessionSandboxState,
) -> Option<&'static str> {
    let metadata = state.instance.metadata.as_object_mut()?;
    metadata.remove(REPLACED_NOTICE_KEY)?;
    state.updated_at = now_rfc3339();
    if let Err(error) = save_session_sandbox_state(context, state).await {
        // Shown again on the next command rather than never.
        tracing::warn!(
            error = %error.with_causes(),
            "could not record the sandbox replacement notice as seen"
        );
    }
    Some(REPLACEMENT_NOTICE)
}

/// Where a host that mounts the session's files into the sandbox records
/// the mount in the sandbox's state metadata (`{"mounted": bool, ...}`).
/// A resume clears `mounted`: a stopped sandbox loses its mounts, so the
/// host mounts again before the next call.
pub const MOUNT_KEY: &str = "everruns_mount";

/// A paused sandbox keeps its mount record (providers answer a pause with
/// fresh metadata). Without it the resume cannot tell that the workspace was
/// a mount: files were pushed into a folder the agent may not write to, and
/// `/repos` no longer named the checkouts (2026-12-27).
pub(super) fn keep_mount(
    instance: &mut super::SessionSandboxInstance,
    mount: Option<serde_json::Value>,
) {
    let Some(mount) = mount else { return };
    if !instance.metadata.is_object() {
        instance.metadata = serde_json::json!({});
    }
    instance.metadata[MOUNT_KEY] = mount;
}

/// The same sandbox, resumed in place, keeps its mount record with
/// `mounted` cleared (providers answer a resume with fresh metadata); a
/// replacement starts without one.
fn carry_mount(
    instance: &mut super::SessionSandboxInstance,
    previous_instance_id: &str,
    mount: Option<serde_json::Value>,
) {
    let Some(mut mount) = mount.filter(serde_json::Value::is_object) else {
        return;
    };
    if instance.external_id != previous_instance_id {
        return;
    }
    mount["mounted"] = serde_json::json!(false);
    // Saving Running before the next mount must not reactivate the token
    // from before the pause.
    if let Some(fields) = mount.as_object_mut() {
        fields.remove("generation");
    }
    // A resumed instance names the provider's root again; the files are
    // mounted at the record's.
    if let Some(root) = mount.get("root").and_then(|r| r.as_str()) {
        instance.workspace_path = Some(root.to_owned());
    }
    if !instance.metadata.is_object() {
        instance.metadata = serde_json::json!({});
    }
    instance.metadata[MOUNT_KEY] = mount;
}

pub(super) async fn resume_if_needed(
    context: &ToolContext,
    provider: &dyn SessionSandboxProvider,
    config: &SessionSandboxConfig,
    state: &mut SessionSandboxState,
) -> Result<(), ToolExecutionResult> {
    let observed = match state.status {
        SessionSandboxStatus::Paused | SessionSandboxStatus::Lost => state.status,
        SessionSandboxStatus::Running => {
            provider
                .status(context, config, state)
                .await?
                .session_status
        }
    };
    if observed == SessionSandboxStatus::Running {
        return Ok(());
    }

    let previous_instance_id = state.instance.external_id.clone();
    let lost = observed == SessionSandboxStatus::Lost;
    if lost {
        emit_lifecycle_event(context, state, &previous_instance_id, false).await;
    }
    let mount = state.instance.metadata.get(MOUNT_KEY).cloned();
    state.instance = provider.resume(context, config, &state.instance).await?;
    carry_mount(&mut state.instance, &previous_instance_id, mount);
    // A provider may answer a resume with a different physical sandbox: the
    // old one was deleted while paused, which a stored `Paused` status cannot
    // know. Unless the provider restored the workspace into it, the new one is
    // empty, so it gets the starter files and the init commands again.
    let replaced = state.instance.external_id != previous_instance_id;
    if replaced && state.instance.metadata["recovered"] != true {
        state.init_completed_at = None;
        super::workspace_seed::mark_pending(&mut state.instance);
        mark_replaced(state, &previous_instance_id);
    }
    state.status = SessionSandboxStatus::Running;
    state.last_init_error = None;
    state.updated_at = now_rfc3339();
    save_session_sandbox_state(context, state).await?;
    if replaced && !lost {
        emit_lifecycle_event(context, state, &previous_instance_id, false).await;
    }
    if lost || replaced {
        emit_lifecycle_event(context, state, &previous_instance_id, true).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use everruns_contracts::typed_id::{EventId, SessionId};
    use everruns_core::events::{Event, EventRequest, SANDBOX_INSTANCE_LOST, SANDBOX_RECOVERED};

    use super::*;
    use crate::session_sandbox::tests::{
        MemorySecrets, reset_test_provider_state, test_config_with_init, test_instance,
        test_provider_state,
    };
    use crate::session_sandbox::{SessionSandboxInstance, ensure_session_sandbox_running};
    use serde_json::json;

    #[derive(Default)]
    struct RecordingEmitter(Mutex<Vec<EventRequest>>);

    #[async_trait]
    impl EventEmitter for RecordingEmitter {
        async fn emit(
            &self,
            request: EventRequest,
        ) -> Result<Event, everruns_contracts::error::AgentLoopError> {
            self.0.lock().unwrap().push(request.clone());
            Ok(request.into_event(EventId::new(), 1))
        }
    }

    #[tokio::test]
    async fn loss_and_recovery_events_identify_both_incarnations() {
        let emitter = Arc::new(RecordingEmitter::default());
        let mut context = ToolContext::new(SessionId::new());
        context.event_emitter = Some(emitter.clone());
        let mut state = SessionSandboxState {
            sandbox: None,
            provider: "daytona".to_string(),
            status: SessionSandboxStatus::Lost,
            instance: SessionSandboxInstance {
                external_id: "physical-old".to_string(),
                ..Default::default()
            },
            init_completed_at: None,
            last_init_error: None,
            created_at: now_rfc3339(),
            updated_at: now_rfc3339(),
        };

        emit_lifecycle_event(&context, &state, "physical-old", false).await;
        state.instance.external_id = "physical-new".to_string();
        emit_lifecycle_event(&context, &state, "physical-old", true).await;

        let requests = emitter.0.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].event_type, SANDBOX_INSTANCE_LOST);
        assert_eq!(requests[1].event_type, SANDBOX_RECOVERED);
        let EventData::SandboxRecovered(data) = &requests[1].data else {
            panic!("expected sandbox.recovered payload");
        };
        assert_eq!(data.provider, "daytona");
        assert_eq!(data.previous_instance_id, "physical-old");
        assert_eq!(data.current_instance_id.as_deref(), Some("physical-new"));
        assert!(data.process_state_lost);
    }

    #[tokio::test]
    async fn ensure_running_replaces_provider_instance_when_remote_status_is_lost() {
        let external_id = "sb_lost";
        reset_test_provider_state(external_id, SessionSandboxStatus::Lost);

        let storage = Arc::new(MemorySecrets::default());
        let context = ToolContext::with_storage_store(
            everruns_contracts::typed_id::SessionId::new(),
            storage,
        );
        let mut state = SessionSandboxState {
            sandbox: None,
            provider: "core-test-session-sandbox".to_string(),
            status: SessionSandboxStatus::Running,
            instance: test_instance(external_id),
            init_completed_at: Some(now_rfc3339()),
            last_init_error: None,
            created_at: now_rfc3339(),
            updated_at: now_rfc3339(),
        };
        save_session_sandbox_state(&context, &mut state)
            .await
            .unwrap();

        let resolved = ensure_session_sandbox_running(&context, &test_config_with_init(vec![]))
            .await
            .unwrap();

        let provider_state = test_provider_state(external_id);
        assert_eq!(provider_state.resume_calls, 1);
        assert_eq!(resolved.status, SessionSandboxStatus::Running);
        assert_eq!(resolved.instance.metadata, json!({ "resumed": true }));
    }

    #[tokio::test]
    async fn ensure_running_initializes_a_sandbox_that_replaced_a_deleted_one() {
        let external_id = "sb_gone_paused";
        reset_test_provider_state(external_id, SessionSandboxStatus::Paused);
        reset_test_provider_state("sb_new_paused", SessionSandboxStatus::Running);

        let storage = Arc::new(MemorySecrets::default());
        let context = ToolContext::with_storage_store(
            everruns_contracts::typed_id::SessionId::new(),
            storage,
        );
        let mut state = SessionSandboxState {
            sandbox: None,
            provider: "core-test-session-sandbox".to_string(),
            // Stored as paused: nothing asks the provider whether it survived.
            status: SessionSandboxStatus::Paused,
            instance: test_instance(external_id),
            init_completed_at: Some(now_rfc3339()),
            last_init_error: None,
            created_at: now_rfc3339(),
            updated_at: now_rfc3339(),
        };
        save_session_sandbox_state(&context, &mut state)
            .await
            .unwrap();

        let config = test_config_with_init(vec!["echo ready"]);
        let resolved = ensure_session_sandbox_running(&context, &config)
            .await
            .unwrap();

        assert_eq!(resolved.instance.external_id, "sb_new_paused");
        assert_eq!(resolved.status, SessionSandboxStatus::Running);
        assert_eq!(
            test_provider_state("sb_new_paused").exec_commands,
            vec!["echo ready"],
            "the empty replacement is initialized again"
        );
        assert!(resolved.init_completed_at.is_some());

        // The same sandbox, resumed in place, keeps its init.
        ensure_session_sandbox_running(&context, &config)
            .await
            .unwrap();
        assert_eq!(test_provider_state("sb_new_paused").exec_commands.len(), 1);
    }

    /// The mount record is what makes the next call mount the session's files
    /// again. Lost in a pause, the workspace came back as an empty folder the
    /// agent cannot write to (2026-12-27).
    #[tokio::test]
    async fn a_pause_keeps_the_mount_record_for_the_next_resume() {
        let external_id = "sb_mounted_pause";
        reset_test_provider_state(external_id, SessionSandboxStatus::Running);
        let context =
            ToolContext::with_storage_store(SessionId::new(), Arc::new(MemorySecrets::default()));
        let mut instance = test_instance(external_id);
        instance.workspace_path = Some("/home/daytona/workspace".into());
        instance.metadata = json!({ MOUNT_KEY: {
            "sandbox": external_id, "mode": "mount", "mounted": true,
            "generation": "before", "root": "/home/daytona/workspace"
        }});
        let mut state = SessionSandboxState {
            sandbox: None,
            provider: "core-test-session-sandbox".to_string(),
            status: SessionSandboxStatus::Running,
            instance,
            init_completed_at: Some(now_rfc3339()),
            last_init_error: None,
            created_at: now_rfc3339(),
            updated_at: now_rfc3339(),
        };
        save_session_sandbox_state(&context, &mut state)
            .await
            .unwrap();
        let config = test_config_with_init(vec![]);

        let paused = crate::session_sandbox::pause_session_sandbox(&context, &config)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(paused.status, SessionSandboxStatus::Paused);
        assert_eq!(paused.instance.metadata["remote_state"], "stopped");
        assert_eq!(paused.instance.metadata[MOUNT_KEY]["mode"], "mount");

        let resumed = ensure_session_sandbox_running(&context, &config)
            .await
            .unwrap();
        let mount = &resumed.instance.metadata[MOUNT_KEY];
        assert_eq!(mount["mode"], "mount");
        assert_eq!(mount["mounted"], false, "the next call mounts again");
        assert_eq!(
            resumed.instance.workspace_path.as_deref(),
            Some("/home/daytona/workspace")
        );
    }

    #[test]
    fn a_resume_in_place_keeps_the_mount_record_unmounted() {
        let record = json!({
            "sandbox": "sb_1", "mode": "mount", "mounted": true, "exp_ms": 5, "generation": "before",
            "root": "/home/daytona/workspace"
        });
        let mut same = test_instance("sb_1");
        same.metadata = json!({ "remote_state": "started" });
        same.workspace_path = Some("/home/daytona".into());
        carry_mount(&mut same, "sb_1", Some(record.clone()));
        assert_eq!(
            same.workspace_path.as_deref(),
            Some("/home/daytona/workspace"),
            "the resumed sandbox's workspace is the mounted folder"
        );
        assert_eq!(same.metadata["remote_state"], "started");
        assert_eq!(same.metadata[MOUNT_KEY]["mode"], "mount");
        assert_eq!(same.metadata[MOUNT_KEY]["mounted"], false);
        assert!(same.metadata[MOUNT_KEY].get("generation").is_none());

        let mut replaced = test_instance("sb_2");
        replaced.metadata = json!({});
        let provider_root = replaced.workspace_path.clone();
        carry_mount(&mut replaced, "sb_1", Some(record));
        assert!(replaced.metadata.get(MOUNT_KEY).is_none());
        assert_eq!(replaced.workspace_path, provider_root);

        let mut none = test_instance("sb_1");
        none.metadata = json!({});
        carry_mount(&mut none, "sb_1", None);
        assert!(none.metadata.get(MOUNT_KEY).is_none());
    }
}
