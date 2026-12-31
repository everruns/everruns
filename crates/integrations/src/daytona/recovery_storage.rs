//! Workspace recovery archives and their explicit deletion semantics.
use super::*;

pub(super) async fn checkpoint_workspace(
    client: &DaytonaClient,
    sandbox_id: &str,
    workspace_path: &str,
    recovery: &DaytonaRecoveryBinding,
) -> Result<String, ToolExecutionResult> {
    let timestamp = chrono::Utc::now()
        .timestamp_nanos_opt()
        .unwrap_or_else(|| chrono::Utc::now().timestamp_micros() * 1_000);
    let revision = format!("rev-{timestamp}");
    let command = format!(
        r#"set -eu
mount={mount}
workspace={workspace}
revision={revision}
protected_revision={protected_revision}
revision_dir="$mount/revisions/$revision"
mkdir -p -- "$revision_dir"
tar --exclude='./node_modules' --exclude='*/node_modules' \
    --exclude='./target' --exclude='*/target' \
    --exclude='./.venv' --exclude='*/.venv' \
    --exclude='./.cache' --exclude='*/.cache' \
    -czf "$revision_dir/workspace.tar.gz" -C "$workspace" .
(cd "$revision_dir" && sha256sum workspace.tar.gz > workspace.tar.gz.sha256)
printf '%s\n' "$revision" > "$revision_dir/COMPLETE"
# Daytona Volume's FUSE layer does not implement rename. HEAD is only a
# convenience marker; persisted provider state remains authoritative.
printf '%s\n' "$revision" > "$mount/HEAD"
kept=0
for candidate in $(ls -1 "$mount/revisions" | sort -r); do
    kept=$((kept + 1))
    if [ "$kept" -gt {retained} ] && [ "$candidate" != "$protected_revision" ]; then
        rm -rf -- "$mount/revisions/$candidate"
    fi
done"#,
        mount = shell_escape(&recovery.mount_path),
        workspace = shell_escape(workspace_path),
        revision = shell_escape(&revision),
        protected_revision = shell_escape(recovery.head_revision.as_deref().unwrap_or("")),
        retained = recovery.retained_revisions,
    );
    run_sandbox_maintenance_command(client, sandbox_id, &command, "checkpoint the workspace")
        .await?;
    Ok(revision)
}

pub(super) async fn restore_workspace(
    client: &DaytonaClient,
    sandbox_id: &str,
    workspace_path: &str,
    recovery: &DaytonaRecoveryBinding,
) -> Result<(), ToolExecutionResult> {
    let Some(revision) = recovery.head_revision.as_deref() else {
        let command = format!(
            r#"set -eu
workspace={workspace}
mkdir -p -- "$workspace"
find "$workspace" -mindepth 1 -maxdepth 1 -exec rm -rf -- {{}} +"#,
            workspace = shell_escape(workspace_path),
        );
        return run_sandbox_maintenance_command(
            client,
            sandbox_id,
            &command,
            "restore the empty workspace",
        )
        .await;
    };
    let verify_command = format!(
        r#"set -eu
mount={mount}
revision={revision}
case "$revision" in
    rev-[0-9]*) ;;
    *) echo "Invalid recovery revision: $revision" >&2; exit 72 ;;
esac
revision_dir="$mount/revisions/$revision"
test "$(cat "$revision_dir/COMPLETE")" = "$revision"
test -f "$revision_dir/workspace.tar.gz"
(cd "$revision_dir" && sha256sum -c workspace.tar.gz.sha256)"#,
        mount = shell_escape(&recovery.mount_path),
        revision = shell_escape(revision),
    );
    run_sandbox_maintenance_command(
        client,
        sandbox_id,
        &verify_command,
        "verify the recovery revision",
    )
    .await?;

    let restore_command = format!(
        r#"set -eu
mount={mount}
workspace={workspace}
revision={revision}
revision_dir="$mount/revisions/$revision"
mkdir -p -- "$workspace"
find "$workspace" -mindepth 1 -maxdepth 1 -exec rm -rf -- {{}} +
tar -xzf "$revision_dir/workspace.tar.gz" -C "$workspace""#,
        mount = shell_escape(&recovery.mount_path),
        workspace = shell_escape(workspace_path),
        revision = shell_escape(revision),
    );
    run_sandbox_maintenance_command(
        client,
        sandbox_id,
        &restore_command,
        "restore the workspace",
    )
    .await
}

pub(super) async fn clear_recovery_storage(
    client: &DaytonaClient,
    sandbox_id: &str,
    recovery: &DaytonaRecoveryBinding,
) -> Result<(), ToolExecutionResult> {
    let command = format!(
        r#"set -eu
mount={mount}
find "$mount" -mindepth 1 -maxdepth 1 -exec rm -rf -- {{}} +"#,
        mount = shell_escape(&recovery.mount_path),
    );
    run_sandbox_maintenance_command(client, sandbox_id, &command, "clear recovery storage").await
}
