//! Automatic promotion from legacy Daytona v0 to v2.
use super::*;

const LEGACY_RECOVERY_MOUNT: &str = "/mnt/everruns-legacy-recovery";

#[derive(Serialize, Deserialize)]
struct MigrationAttempt {
    seed_volume: String,
    destination: DaytonaRecoveryBinding,
    create_request: serde_json::Value,
}

fn attempt_store_unavailable(error: &ToolExecutionResult) -> bool {
    // The control-plane storage intentionally allows reading only the one
    // sandbox state secret. Other storage errors are real failures and must
    // not turn a previously pinned attempt into a fresh allocation.
    matches!(error,ToolExecutionResult::InternalError(error) if error.message.contains("only the sandbox's state is read from a data plane"))
}

/// Promote only a checkpoint that is bound to this session. The imported
/// bucket is a read-only seed, never the destination; v0 retirement through
/// ordinary provider deletion would otherwise clear the promoted workspace.
pub(super) async fn migrate_recovery(
    client: &DaytonaClient,
    context: &dyn SessionSandboxContext,
    config: &SessionSandboxConfig,
    instance: &SessionSandboxInstance,
    recovery: &DaytonaRecoveryBinding,
) -> Result<SessionSandboxInstance, ToolExecutionResult> {
    let revision = recovery.head_revision.as_deref().ok_or_else(|| {
        ToolExecutionResult::tool_error(
            "Daytona v0 workspace has no committed recovery revision; cannot safely migrate it",
        )
    })?;
    let v2 = client.v2().map_err(ToolExecutionResult::tool_error)?;
    let seed = v2
        .imported_volume(&recovery.volume_id)
        .await
        .map_err(ToolExecutionResult::tool_error)?
        .info();
    let workspace = instance
        .workspace_path
        .clone()
        .unwrap_or_else(|| workspace_path(config));
    let attempt_name = format!("daytona-v2-migration:{}:{revision}", instance.external_id);
    let prior = match context.get_provider_secret(&attempt_name).await {
        Ok(value) => Ok(value),
        Err(error) if attempt_store_unavailable(&error) => Err(error),
        Err(error) => return Err(error),
    };
    let pinned = prior
        .as_ref()
        .ok()
        .and_then(|value| value.as_deref())
        .map(serde_json::from_str::<MigrationAttempt>)
        .transpose()
        .map_err(ToolExecutionResult::internal_error)?;
    let mut destination = if let Some(attempt) = pinned.as_ref() {
        if attempt.seed_volume != seed.id {
            return Err(ToolExecutionResult::tool_error(
                "Daytona migration seed identity changed during retry",
            ));
        }
        let volume = v2
            .volume(&attempt.destination.volume_id)
            .await
            .map_err(ToolExecutionResult::tool_error)?;
        let expected_volume_name = format!("{}-v2", recovery.volume_name);
        let configured_id = config
            .provider_config
            .get("recovery")
            .and_then(|recovery| recovery.get("volume_id"))
            .and_then(serde_json::Value::as_str)
            .filter(|id| crate::daytona::v2::is_volume_id(id));
        let matches_config = if let Some(id) = configured_id {
            attempt.destination.volume_id == id
        } else {
            attempt.destination.volume_name == expected_volume_name
                && volume.info().name == expected_volume_name
        };
        if !volume.is_independent_ready_bucket()
            || !matches_config
            || attempt.destination.mount_path != recovery.mount_path
            || attempt.destination.subpath != recovery.subpath
            || attempt.destination.retained_revisions != recovery.retained_revisions
            || attempt.destination.head_revision.as_deref() != Some(revision)
        {
            return Err(ToolExecutionResult::tool_error(
                "Pinned Daytona migration destination is no longer a ready independent bucket",
            ));
        }
        attempt.destination.clone()
    } else {
        let mut settings = recovery_settings(config, &workspace)?.ok_or_else(|| {
            ToolExecutionResult::tool_error(
                "Daytona recovery settings disappeared during migration",
            )
        })?;
        // The old authoritative binding, not a changed configuration, determines
        // the source mount/subpath. Use an independent v2 destination.
        settings.mount_path = recovery.mount_path.clone();
        settings.retained_revisions = recovery.retained_revisions;
        settings.volume_name = recovery.volume_name.clone();
        resolve_recovery_binding(client, context, settings).await?
    };
    if destination.volume_id == seed.id
        || destination.subpath != recovery.subpath
        || destination.mount_path == LEGACY_RECOVERY_MOUNT
        || workspace == LEGACY_RECOVERY_MOUNT
        || workspace.starts_with(&format!("{LEGACY_RECOVERY_MOUNT}/"))
        || LEGACY_RECOVERY_MOUNT.starts_with(&format!("{workspace}/"))
        || destination
            .mount_path
            .starts_with(&format!("{LEGACY_RECOVERY_MOUNT}/"))
        || LEGACY_RECOVERY_MOUNT.starts_with(&format!("{}/", destination.mount_path))
    {
        return Err(ToolExecutionResult::tool_error(
            "Daytona v2 recovery seed and destination must be separate and session scoped",
        ));
    }
    destination.head_revision = Some(revision.to_owned());

    let legacy_body = configured_create_body(context, config, Some(&destination)).await?;
    let mut body = crate::daytona::v2::CreateSandbox::from_legacy_request(legacy_body)
        .map_err(ToolExecutionResult::tool_error)?;
    body.volumes.push(crate::daytona::v2::VolumeMount {
        volume: seed.id.clone(),
        mount_path: LEGACY_RECOVERY_MOUNT.to_string(),
        subpath: recovery.subpath.clone(),
        read_only: true,
    });
    body.name = Some(format!("everruns-migrate-{}", context.session_id()).replace('_', "-"));
    // Stable across a crash between create and committing the returned
    // SessionSandboxInstance: the same connection and immutable Session
    // configuration select the exact source and deterministic destination.
    // Daytona rejects changed arguments for a still-live create key; do
    // not force a new create on that conflict. The hosted state store
    // fences promotion by generation; portable hosts serialize per Session.
    let base_key = format!(
        "everruns-v0-{}-{}-{revision}",
        context.session_id(),
        instance.external_id
    );
    body.idempotency_key = Some(base_key.clone());
    let create_request =
        serde_json::to_value(&body).map_err(ToolExecutionResult::internal_error)?;
    if let Some(attempt) = pinned {
        if attempt.create_request != create_request || attempt.destination != destination {
            return Err(ToolExecutionResult::tool_error(
                "Daytona migration retry changed pinned create arguments",
            ));
        }
    } else if prior.is_ok() {
        // The provider uses an encrypted, session-scoped attempt record when
        // the host supports it. Control-plane contexts intentionally restricted
        // to the main sandbox state rely on the deterministic name and the
        // provider's same-body idempotency check, and never widen secret reads.
        let attempt = MigrationAttempt {
            seed_volume: seed.id,
            destination: destination.clone(),
            create_request,
        };
        let serialized =
            serde_json::to_string(&attempt).map_err(ToolExecutionResult::internal_error)?;
        context
            .set_provider_secret(&attempt_name, &serialized)
            .await?;
    }
    let mut candidate = client
        .create_v2_sandbox(&body)
        .await
        .map_err(ToolExecutionResult::tool_error)?;
    for _ in 0..3 {
        if !matches!(
            candidate.state.as_str(),
            "destroyed" | "destroying" | "error"
        ) {
            break;
        }
        // A prior candidate may have expired. Replay the next key derived from
        // that terminal ID, not a random ID that could admit duplicates.
        body.idempotency_key = Some(format!("{base_key}-{}", candidate.id));
        candidate = client
            .create_v2_sandbox(&body)
            .await
            .map_err(ToolExecutionResult::tool_error)?;
    }
    let id = candidate.id.clone();
    // Acquire the cleanup lease before copying archives. The accepted create
    // can be replayed only while the provider keeps that physical sandbox.
    // Protect it from the ordinary orphan sweep throughout the attempt.
    let lease = SandboxState {
        sandbox_id: id.clone(),
        workspace_path: workspace.clone(),
        started_at: chrono::Utc::now().to_rfc3339(),
    };
    touch_sandbox_lease_with_credential(
        context,
        &lease,
        candidate.name.clone(),
        Some(config.credential.clone()),
    )
    .await?;
    let setup = async {
        ensure_sandbox_started(client, &id).await?.ok_or_else(|| {
            ToolExecutionResult::tool_error("Daytona migration candidate disappeared")
        })?;
        network::apply_to_running(client, &id, &network::egress_rules(context, config)?).await?;
        // Copy the exact committed revision plus other complete retained
        // revisions. A COMPLETE marker is written last and the copied bytes
        // are checked before publication. Never prune or write the seed.
        let command = migration_copy_command(LEGACY_RECOVERY_MOUNT, &destination, revision);
        run_sandbox_maintenance_command(
            client,
            &id,
            &command,
            "copy and verify legacy checkpoint revisions",
        )
        .await?;
        // Stop/start flushes the persistent attachment and forces a new
        // mount read before publication; a successful write observed only in
        // the original running sandbox is not a durable recovery proof.
        client
            .stop_sandbox(&id)
            .await
            .map_err(ToolExecutionResult::tool_error)?;
        wait_for_sandbox_state(client, &id, "stopped").await?;
        ensure_sandbox_started(client, &id).await?.ok_or_else(|| {
            ToolExecutionResult::tool_error(
                "Daytona migration candidate disappeared after stopping",
            )
        })?;
        network::apply_to_running(client, &id, &network::egress_rules(context, config)?).await?;
        restore_workspace(client, &id, &workspace, &destination).await?;
        start_configured_desktop(client, config, &id).await?;
        touch_sandbox_lease_with_credential(
            context,
            &SandboxState {
                sandbox_id: id.clone(),
                workspace_path: workspace.clone(),
                started_at: chrono::Utc::now().to_rfc3339(),
            },
            candidate.name.clone(),
            Some(config.credential.clone()),
        )
        .await?;
        Ok::<(), ToolExecutionResult>(())
    }
    .await;
    if let Err(error) = setup {
        // Keep the already accepted candidate and idempotency key recoverable;
        // stop compute only. In particular, do not invoke provider delete or
        // clear either recovery volume after a partial copy.
        if let Err(stop_error) = client.stop_sandbox(&id).await {
            warn!(sandbox_id=%id,error=%stop_error.with_causes(),"Failed to stop incomplete Daytona migration candidate");
        }
        return Err(error);
    }
    // Return the new binding only after restore and lease succeeded. The host
    // persists the new physical ID and binding together. v0 retirement is left
    // to compute-only lease/orphan cleanup; its recovery data is preserved.
    Ok(SessionSandboxInstance {
        external_id: id,
        display_name: candidate.name,
        workspace_path: Some(workspace),
        provider_state: json!({"recovery":destination,"api_version":"v2"}),
        metadata: json!({"remote_state":"started","recovered":true,"replaced":instance.external_id}),
    })
}

fn migration_copy_command(
    seed_path: &str,
    destination: &DaytonaRecoveryBinding,
    revision: &str,
) -> String {
    format!(
        r#"set -eu
seed={seed}
target={target}
head={head}
verify() {{
    dir="$1"
    rev="$2"
    test "$(cat "$dir/COMPLETE")" = "$rev"
    test -f "$dir/workspace.tar.gz"
    # Verify the checksum names exactly the archive.
    expected=$(awk 'NR == 1 && NF == 2 && $2 == "workspace.tar.gz" {{hash=$1}} END {{if (NR == 1) print hash}}' "$dir/workspace.tar.gz.sha256")
    printf '%s\n' "$expected" | grep -Eq '^[0-9a-f]{{64}}$'
    actual=$(sha256sum "$dir/workspace.tar.gz" | cut -d " " -f 1)
    test "$actual" = "$expected"
}}
verify "$seed/revisions/$head" "$head"
mkdir -p -- "$target/revisions"
count=0
for source in "$seed"/revisions/rev-*; do
    test -d "$source" || continue
    rev=$(basename "$source")
    printf '%s\n' "$rev" | grep -Eq '^rev-[0-9]+$' || continue
    test -f "$source/COMPLETE" || continue
    count=$((count + 1))
    test "$count" -le 200
    verify "$source" "$rev"
    dest="$target/revisions/$rev"
    mkdir -p -- "$dest"
    if test -f "$dest/COMPLETE"; then
        verify "$dest" "$rev"
        cmp "$source/workspace.tar.gz.sha256" "$dest/workspace.tar.gz.sha256"
    else
        cp "$source/workspace.tar.gz" "$dest/workspace.tar.gz"
        cp "$source/workspace.tar.gz.sha256" "$dest/workspace.tar.gz.sha256"
        expected=$(awk 'NR == 1 && NF == 2 && $2 == "workspace.tar.gz" {{hash=$1}} END {{if (NR == 1) print hash}}' "$dest/workspace.tar.gz.sha256")
        actual=$(sha256sum "$dest/workspace.tar.gz" | cut -d " " -f 1)
        test "$actual" = "$expected"
        printf '%s\n' "$rev" > "$dest/COMPLETE"
        verify "$dest" "$rev"
    fi
done
verify "$target/revisions/$head" "$head"
printf '%s\n' "$head" > "$target/HEAD""#,
        seed = shell_escape(seed_path),
        target = shell_escape(&destination.mount_path),
        head = shell_escape(revision)
    )
}

pub(super) async fn migrate_archived_instance(
    client: &DaytonaClient,
    context: &dyn SessionSandboxContext,
    config: &SessionSandboxConfig,
    instance: &SessionSandboxInstance,
) -> Result<Option<SessionSandboxInstance>, ToolExecutionResult> {
    let labels = sandbox_labels(context)
        .await
        .into_iter()
        .filter_map(|(key, value)| value.as_str().map(|v| (key, v.to_owned())))
        .collect();
    let receipt_name = format!("daytona-v0-import:{}", instance.external_id);
    // Some hosted contexts intentionally expose only the sandbox's own
    // state to control-plane operations. Do not widen that read boundary.
    // Without a receipt, only a first, warning-free import can be adopted.
    let receipt = match context.get_provider_secret(&receipt_name).await {
        Ok(value) => Ok(value),
        Err(error) if attempt_store_unavailable(&error) => Err(error),
        Err(error) => return Err(error),
    };
    let Some(imported) = client
        .v2()
        .map_err(ToolExecutionResult::tool_error)?
        .import_archived(
            &instance.external_id,
            &labels,
            receipt.as_ref().ok().and_then(|v| v.as_deref()),
        )
        .await
        .map_err(ToolExecutionResult::tool_error)?
    else {
        return Ok(None);
    };
    let id = imported.id.clone();
    if receipt.is_ok() {
        context.set_provider_secret(&receipt_name, &id).await?;
    }
    let setup=async {
        ensure_sandbox_started(client,&id).await?.ok_or_else(||ToolExecutionResult::tool_error("Imported Daytona sandbox disappeared"))?;
        network::apply_to_running(client,&id,&network::egress_rules(context,config)?).await?;
        start_configured_desktop(client,config,&id).await?;
        let workspace=instance.workspace_path.clone().unwrap_or_else(||workspace_path(config));
        touch_sandbox_lease_with_credential(context,&SandboxState{sandbox_id:id.clone(),workspace_path:workspace.clone(),started_at:chrono::Utc::now().to_rfc3339()},Some(imported.name.clone()),Some(config.credential.clone())).await?;
        Ok::<_,ToolExecutionResult>(SessionSandboxInstance{external_id:id.clone(),display_name:Some(imported.name.clone()),workspace_path:Some(workspace),provider_state:json!({"api_version":"v2"}),metadata:json!({"remote_state":"started","recovered":true,"replaced":instance.external_id})})
    }.await;
    if setup.is_err()
        && let Err(error) = client.stop_sandbox(&id).await
    {
        warn!(sandbox_id=%id,error=%error.with_causes(),"Could not stop incomplete imported Daytona sandbox");
    }
    setup.map(Some)
}

#[cfg(test)]
mod tests {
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

    #[tokio::test]
    async fn migration_replays_same_candidate_and_never_writes_legacy_volume() {
        use everruns_contracts::runtime::ToolContext;
        use wiremock::matchers::{method, path, path_regex, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let mock = MockServer::start().await;
        let client = DaytonaClient::with_base_urls("key".to_string(), mock.uri(), mock.uri())
            .with_test_v2(mock.uri());
        let sid = SessionId::new();
        let context = ToolContext::with_storage_store(
            sid,
            std::sync::Arc::new(everruns_core::host::InMemorySessionStorageStore::new()),
        );
        let instance = recovery_instance(&sid, "/mnt/recovery", Some("rev-123"));
        let recovery = recovery_binding(&sid, &instance).unwrap().unwrap();
        let config = SessionSandboxConfig {
            provider: "daytona".to_owned(),
            provider_config: json!({"workspace_path":"/workspace","recovery":{"enabled":true,"volume_name":"everruns-recovery"}}),
            ..Default::default()
        };
        let seed = json!({"id":"vol_seed","name":"everruns-recovery","status":"ready","type":"bucket","imported_from":{"platform":"v0","id":recovery.volume_id}});
        let dest = json!({"id":"vol_dest","name":"everruns-recovery-v2","status":"ready","type":"bucket","imported_from":null});
        Mock::given(method("GET"))
            .and(path("/volumes/search"))
            .and(query_param("imported", "true"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"volumes":[seed],"next_cursor":null})),
            )
            .expect(3)
            .mount(&mock)
            .await;
        Mock::given(method("GET"))
            .and(path("/volumes/vol_seed"))
            .respond_with(ResponseTemplate::new(200).set_body_json(seed))
            .expect(3)
            .mount(&mock)
            .await;
        Mock::given(method("GET"))
            .and(path("/volumes/search"))
            .and(query_param("name", "everruns-recovery-v2"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"volumes":[dest],"next_cursor":null})),
            )
            .expect(1)
            .mount(&mock)
            .await;
        Mock::given(method("GET"))
            .and(path("/volumes/vol_dest"))
            .respond_with(ResponseTemplate::new(200).set_body_json(dest))
            .expect(3)
            .mount(&mock)
            .await;
        let sandbox = json!({"id":"sbx_candidate","name":"migration","status":"running","toolbox_proxy_url":format!("{}/toolbox",mock.uri())});
        let creating = std::sync::atomic::AtomicUsize::new(0);
        let create_response = sandbox.clone();
        Mock::given(method("POST"))
            .and(path("/sandboxes"))
            .respond_with(move |_: &wiremock::Request| {
                let attempt = creating.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut response = create_response.clone();
                if attempt == 2 {
                    response["id"] = json!("sbx_replacement");
                }
                ResponseTemplate::new(202).set_body_json(response)
            })
            .expect(3)
            .mount(&mock)
            .await;
        let running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let stopping = running.clone();
        let starting = running.clone();
        Mock::given(method("POST"))
            .and(path_regex("^/sandboxes/sbx_(candidate|replacement)/stop$"))
            .respond_with(move |_: &wiremock::Request| {
                stopping.store(false, std::sync::atomic::Ordering::SeqCst);
                ResponseTemplate::new(202).set_body_json(json!({}))
            })
            .expect(3)
            .mount(&mock)
            .await;
        Mock::given(method("POST"))
            .and(path_regex("^/sandboxes/sbx_(candidate|replacement)/start$"))
            .respond_with(move |_: &wiremock::Request| {
                starting.store(true, std::sync::atomic::Ordering::SeqCst);
                ResponseTemplate::new(202).set_body_json(json!({}))
            })
            .expect(3)
            .mount(&mock)
            .await;
        Mock::given(method("GET"))
            .and(path_regex("^/sandboxes/sbx_(candidate|replacement)$"))
            .respond_with(move |request: &wiremock::Request| {
                let mut info = sandbox.clone();
                info["id"] = json!(request.url.path().rsplit('/').next().unwrap());
                info["status"] = json!(if running.load(std::sync::atomic::Ordering::SeqCst) {
                    "running"
                } else {
                    "stopped"
                });
                ResponseTemplate::new(200).set_body_json(info)
            })
            .mount(&mock)
            .await;
        Mock::given(method("POST"))
            .and(path_regex(
                "^/toolbox/sbx_(candidate|replacement)/processes$",
            ))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id":"proc_1"})))
            .mount(&mock)
            .await;
        Mock::given(method("GET"))
            .and(path_regex(
                "^/toolbox/sbx_(candidate|replacement)/processes/proc_1/logs$",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"frames":[],"nextCursor":null,"eof":true,"truncatedHead":false}),
            ))
            .mount(&mock)
            .await;
        Mock::given(method("GET"))
            .and(path_regex(
                "^/toolbox/sbx_(candidate|replacement)/processes/proc_1$",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"exitCode":0})))
            .mount(&mock)
            .await;
        let first = migrate_recovery(&client, &context, &config, &instance, &recovery)
            .await
            .unwrap();
        let replay = migrate_recovery(&client, &context, &config, &instance, &recovery)
            .await
            .unwrap();
        assert_eq!(first.external_id, replay.external_id);
        // Simulate expiration/deletion of the candidate and the provider's
        // deduplication record before host promotion. Same arguments may now
        // return a different ID; the old binding must remain untouched.
        let replacement = migrate_recovery(&client, &context, &config, &instance, &recovery)
            .await
            .unwrap();
        assert_eq!(replacement.external_id, "sbx_replacement");
        assert_eq!(replacement.provider_state, first.provider_state);

        assert_eq!(first.provider_state["recovery"]["volume_id"], "vol_dest");
        assert_eq!(first.provider_state["recovery"]["head_revision"], "rev-123");
        assert_eq!(instance.provider_state["recovery"]["volume_id"], "vol_test");
        let requests = mock.received_requests().await.unwrap();
        let creates: Vec<serde_json::Value> = requests
            .iter()
            .filter(|r| r.method.as_str() == "POST" && r.url.path() == "/sandboxes")
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect();
        assert_eq!(creates.len(), 3);
        assert_eq!(
            creates[0], creates[1],
            "provider idempotency requires exactly identical create arguments"
        );
        assert_eq!(creates[0], creates[2]);
        let attempt = context
            .get_provider_secret(&format!(
                "daytona-v2-migration:{}:rev-123",
                instance.external_id
            ))
            .await
            .unwrap()
            .unwrap();
        let attempt: MigrationAttempt = serde_json::from_str(&attempt).unwrap();
        assert_eq!(attempt.destination.volume_id, "vol_dest");
        assert_eq!(attempt.create_request, creates[0]);
        assert_eq!(creates[0]["volumes"][0]["volume"], "vol_dest");
        assert_eq!(creates[0]["volumes"][0]["read_only"], false);
        assert_eq!(creates[0]["volumes"][1]["volume"], "vol_seed");
        assert_eq!(creates[0]["volumes"][1]["read_only"], true);
        assert!(!requests.iter().any(|r| r.method.as_str() == "DELETE"));
    }

    #[test]
    fn migration_copy_is_retryable_and_independent_of_legacy_cleanup() {
        use std::fs;
        use std::process::Command;
        let dir = tempfile::tempdir().unwrap();
        let seed = dir.path().join("seed");
        let target = dir.path().join("target");
        let head = "rev-123";
        for (revision, data) in [
            ("rev-122", b"previous".as_slice()),
            (head, b"current".as_slice()),
        ] {
            let source = seed.join("revisions").join(revision);
            fs::create_dir_all(&source).unwrap();
            fs::write(source.join("workspace.tar.gz"), data).unwrap();
            let result = Command::new("sha256sum")
                .arg("workspace.tar.gz")
                .current_dir(&source)
                .output()
                .unwrap();
            assert!(result.status.success());
            fs::write(source.join("workspace.tar.gz.sha256"), result.stdout).unwrap();
            fs::write(source.join("COMPLETE"), format!("{revision}\n")).unwrap();
        }
        let partial = target.join("revisions").join(head);
        fs::create_dir_all(&partial).unwrap();
        fs::write(partial.join("workspace.tar.gz"), b"interrupted-copy").unwrap();
        let binding = DaytonaRecoveryBinding {
            volume_id: "vol_destination".into(),
            volume_name: "recovery-v2".into(),
            mount_path: target.to_str().unwrap().into(),
            subpath: "sessions/test".into(),
            retained_revisions: 10,
            head_revision: Some(head.into()),
        };
        let script = migration_copy_command(seed.to_str().unwrap(), &binding, head);
        let run = || {
            Command::new("bash")
                .arg("-c")
                .arg(&script)
                .output()
                .unwrap()
        };
        let first = run();
        assert!(
            first.status.success(),
            "{}",
            String::from_utf8_lossy(&first.stderr)
        );
        let second = run();
        assert!(
            second.status.success(),
            "{}",
            String::from_utf8_lossy(&second.stderr)
        );
        assert_eq!(
            fs::read(partial.join("workspace.tar.gz")).unwrap(),
            b"current"
        );
        assert_eq!(
            fs::read(target.join("revisions/rev-122/workspace.tar.gz")).unwrap(),
            b"previous"
        );
        // Rejected corrupt seed never overwrites the verified target.
        fs::write(
            seed.join("revisions").join(head).join("workspace.tar.gz"),
            b"corrupted",
        )
        .unwrap();
        assert!(!run().status.success());
        assert_eq!(
            fs::read(partial.join("workspace.tar.gz")).unwrap(),
            b"current"
        );
        fs::remove_dir_all(&seed).unwrap(); // isolated fixture: simulate old volume cleanup
        assert_eq!(
            fs::read(partial.join("workspace.tar.gz")).unwrap(),
            b"current"
        );
        assert_eq!(
            fs::read_to_string(target.join("HEAD")).unwrap(),
            format!("{head}\n")
        );
    }
}
