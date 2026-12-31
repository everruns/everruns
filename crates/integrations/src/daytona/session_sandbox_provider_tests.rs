use super::*;

fn recovery_instance(
    session_id: &SessionId,
    mount_path: &str,
    head_revision: Option<&str>,
) -> SessionSandboxInstance {
    SessionSandboxInstance {
        external_id: "sb_test".to_string(),
        display_name: None,
        workspace_path: Some("/workspace".to_string()),
        provider_state: json!({
            "recovery": {
                "volume_id": "vol_test",
                "volume_name": "everruns-recovery",
                "mount_path": mount_path,
                "subpath": format!("sessions/{session_id}"),
                "retained_revisions": 10,
                "head_revision": head_revision,
            }
        }),
        metadata: json!({}),
    }
}

#[test]
fn recovery_binding_rejects_non_normalized_mount_path() {
    let session_id = SessionId::new();
    let instance = recovery_instance(&session_id, "/mnt/recovery/../workspace", Some("rev-1"));

    assert!(recovery_binding(&session_id, &instance).is_err());
}

#[test]
fn recovery_binding_rejects_revision_path_traversal() {
    let session_id = SessionId::new();
    let instance = recovery_instance(&session_id, "/mnt/recovery", Some("rev-1/../../workspace"));

    assert!(recovery_binding(&session_id, &instance).is_err());
}

#[test]
fn recovery_binding_rejects_another_sessions_subpath() {
    let owner_session_id = SessionId::new();
    let attacker_session_id = SessionId::new();
    let instance = recovery_instance(&owner_session_id, "/mnt/recovery", Some("rev-1"));

    assert!(recovery_binding(&attacker_session_id, &instance).is_err());
}

#[test]
fn recovery_binding_accepts_generated_revision() {
    let session_id = SessionId::new();
    let instance = recovery_instance(
        &session_id,
        "/mnt/recovery",
        Some("rev-1723223212345678900"),
    );

    assert!(recovery_binding(&session_id, &instance).is_ok());
}

#[test]
fn recovery_settings_reject_daytona_home_as_workspace() {
    let config = SessionSandboxConfig {
        provider: "daytona".to_string(),
        credential: Default::default(),
        auto_start: true,
        idle_pause_after_seconds: 180,
        idle_pause_enabled: true,
        provider_config: json!({
            "recovery": { "enabled": true }
        }),
        init: Default::default(),
    };

    assert!(recovery_settings(&config, DAYTONA_WORKSPACE_PATH).is_err());
    assert!(
        recovery_settings(&config, "/home/daytona/workspace/../control").is_err(),
        "a destructive restore target must not contain traversal"
    );
    assert!(
        recovery_settings(&config, "/home/daytona/workspace").is_ok(),
        "a dedicated child worktree should be recoverable"
    );
}

#[test]
fn daytona_idle_stop_is_a_backstop_past_the_everruns_idle_pause() {
    let config = |idle: u64, provider_config| SessionSandboxConfig {
        idle_pause_after_seconds: idle,
        provider_config,
        ..Default::default()
    };
    // 15-minute idle pause: Daytona stops it only 15 minutes later.
    assert_eq!(auto_stop_minutes(&config(900, json!({}))).unwrap(), 30);
    assert_eq!(auto_stop_minutes(&config(181, json!({}))).unwrap(), 19);
    // An explicit template value still wins, within Daytona's range.
    let explicit = config(900, json!({"auto_stop_minutes": 7}));
    assert_eq!(auto_stop_minutes(&explicit).unwrap(), 7);
    assert!(auto_stop_minutes(&config(900, json!({"auto_stop_minutes": 0}))).is_err());
}
