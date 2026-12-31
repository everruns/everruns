//! The session's files mounted in its sandbox (session files redesign,
//! 2026-12-07): instead of pushing files in, the sandbox runs `fsdmount`,
//! which serves the session's files at the workspace root straight from the
//! file service (`fsd.rs`). Nothing is copied through the executor, and what
//! the agent writes there is a session file at once.
//!
//! Decisions:
//! - Opt in per deployment: `AGENTD_FSD_SANDBOX_URL` names where sandboxes
//!   reach fsd; the shared link token is required. Without both, new
//!   sandboxes use pushes as before.
//! - Chosen once per sandbox, when it is created: only a fresh sandbox
//!   mounts, since a mount hides whatever the folder held. A sandbox that
//!   started with pushes keeps them for its life.
//! - Only providers whose sandboxes were checked to mount ([`MOUNTING`]).
//! - A mount that fails falls back to pushes for that sandbox (the
//!   provider's network policy may not reach fsd, an image may lack FUSE),
//!   with the reason in its state.
//! - Stopped sandboxes lose their mounts; a resume clears `mounted`
//!   ([`MOUNT_KEY`]) and the next call mounts again. Only the first mount
//!   of a sandbox falls back to pushes: once its folder is the session's
//!   files, a failed remount (fsd briefly unreachable) fails the call and
//!   the next one tries again, rather than leaving the agent a folder that
//!   silently stopped being durable.
//! - Check the FUSE connection even on warm calls. statfs is answered
//!   locally by the daemon. Only detach a disconnected fsd mount.
//! - The token is a file in the sandbox that `fsdmount` reads on every
//!   request, never in a command's text; it is replaced before it expires.

use everruns_contracts::error_causes::WithCauses as _;
use std::time::Duration;

use everruns_capabilities::session_sandbox::{
    MOUNT_KEY, SessionSandboxState, save_session_sandbox_state,
};
use everruns_core::tools::ToolExecutionResult;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::sandbox::Call;

/// Where sandboxes reach the file service.
pub const FSD_SANDBOX_URL_ENV: &str = "AGENTD_FSD_SANDBOX_URL";
/// Providers whose sandboxes mount (FUSE and sudo checked on a live
/// sandbox, 2026-12-07).
pub const MOUNTING: &[&str] = &["daytona"];
/// The token's folder in the sandbox, owner-only.
const TOKEN_DIR: &str = "/tmp/.everruns-fsd";
const TOKEN_FILE: &str = "/tmp/.everruns-fsd/token";
/// A token closer than this to expiry is replaced.
const REFRESH_BEFORE: Duration = Duration::from_secs(2 * 3600);

/// How this process reaches fsd, and signs tokens for it.
#[derive(Clone)]
pub struct FsdLink {
    pub url: String,
    pub key: Vec<u8>,
}

impl FsdLink {
    /// From the configured public URL, signing with the executor's actual fleet token.
    pub(crate) fn from_env(link_token: Option<&str>) -> Option<Self> {
        let url = std::env::var(FSD_SANDBOX_URL_ENV).ok()?;
        let url = url.trim().trim_end_matches('/').to_owned();
        if url.is_empty() {
            return None;
        }
        let Some(key) = crate::fsd::key_from(link_token) else {
            tracing::warn!("Sandbox file mounts disabled: configure AGENTD_DP_TOKEN");
            return None;
        };
        Some(Self { url, key })
    }
}

/// A sandbox's mount, as its state records it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct MountRecord {
    /// The sandbox this record is about; a replacement starts over.
    pub sandbox: String,
    /// Fresh on each mount, including when a provider reuses an id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<uuid::Uuid>,
    /// `mount`, or `push` after a mount failed.
    pub mode: String,
    #[serde(default)]
    pub mounted: bool,
    /// When the token in the sandbox expires, Unix milliseconds.
    #[serde(default)]
    pub exp_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Where the files are mounted, which is then the sandbox's workspace
    /// root (`workspace_path`): a folder of its own under the provider's
    /// root, which on Daytona is the home folder, never empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
}

/// The folder a fresh sandbox mounts the session's files at: `workspace`
/// under the provider's workspace root (`/home/daytona/workspace`), so the
/// mount hides nothing the image put there; repositories go next to it
/// (`environment_tools::repos_root`). A root already named `workspace` is
/// used as it is.
pub(crate) fn mount_root(provider_root: &str) -> String {
    let root = provider_root.trim_end_matches('/');
    if root.rsplit('/').next() == Some("workspace") {
        root.to_owned()
    } else {
        format!("{root}/workspace")
    }
}

impl MountRecord {
    pub fn of(state: &SessionSandboxState) -> Option<Self> {
        let record: Self =
            serde_json::from_value(state.instance.metadata.get(MOUNT_KEY)?.clone()).ok()?;
        (record.sandbox == state.instance.external_id).then_some(record)
    }

    async fn save(
        &self,
        call: &Call<'_>,
        state: &mut SessionSandboxState,
    ) -> Result<(), ToolExecutionResult> {
        if !state.instance.metadata.is_object() {
            state.instance.metadata = json!({});
        }
        state.instance.metadata[MOUNT_KEY] = serde_json::to_value(self).unwrap_or_default();
        state.updated_at = chrono::Utc::now().to_rfc3339();
        save_session_sandbox_state(call.context, state).await
    }
}

/// The shard can compare this opaque value without ever learning the
/// provider id or opening a session secret.
pub fn binding(sandbox: &str, generation: uuid::Uuid) -> uuid::Uuid {
    uuid::Uuid::new_v5(&generation, sandbox.as_bytes())
}

/// Project only the running mount's binding onto the stored envelope. The
/// same SetSecret replaces both atomically. A control-plane overwrite,
/// pause, failed first mount, or deletion drops the binding automatically.
pub(crate) fn bind_secret(plain: &str, stored: String) -> serde_json::Result<String> {
    use everruns_capabilities::session_sandbox::SessionSandboxStatus;
    let state = serde_json::from_str::<SessionSandboxState>(plain)?;
    let mut envelope: serde_json::Value = serde_json::from_str(&stored)?;
    if let Some(obj) = envelope.as_object_mut() {
        obj.remove("fsd_binding");
        if state.status == SessionSandboxStatus::Running
            && let Some(record) = MountRecord::of(&state)
            && record.mode == "mount"
            && let Some(generation) = record.generation
        {
            obj.insert(
                "fsd_binding".into(),
                json!(binding(&record.sandbox, generation)),
            );
        }
    }
    serde_json::to_string(&envelope)
}

pub(crate) fn stored_binding(stored: &str) -> Option<uuid::Uuid> {
    #[derive(Deserialize)]
    struct Envelope {
        fsd_binding: uuid::Uuid,
    }
    serde_json::from_str::<Envelope>(stored)
        .ok()
        .map(|e| e.fsd_binding)
}

/// What the mount did for one call.
pub(crate) enum Outcome {
    /// The folder is (now) the session's files: nothing to push.
    Mounted(&'static str),
    /// This sandbox is pushed to.
    Push,
}

/// Whether this sandbox mounts: its record says so, or it is fresh and its
/// provider can.
pub(crate) fn wanted(state: &SessionSandboxState, provider: &str, fresh: bool) -> bool {
    match MountRecord::of(state) {
        Some(record) => record.mode == "mount",
        None => fresh && MOUNTING.contains(&provider),
    }
}

/// New sandboxes can start with pushes when mounts are unavailable. An existing
/// mount must fail the call instead of silently switching its workspace mode.
pub(crate) fn select_link<'a>(
    state: &SessionSandboxState,
    provider: &str,
    fresh: bool,
    link: Option<&'a FsdLink>,
) -> Result<Option<&'a FsdLink>, ToolExecutionResult> {
    if !wanted(state, provider, fresh) {
        return Ok(None);
    }
    if link.is_none() && wanted(state, provider, false) {
        return Err(ToolExecutionResult::tool_error(
            "Sandbox workspace mount is unavailable; configure AGENTD_FSD_SANDBOX_URL and AGENTD_DP_TOKEN",
        ));
    }
    Ok(link)
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// The script that installs `fsdmount` if missing and mounts `root`
/// unless it is mounted. POSIX `sh`; prints nothing on success.
pub(crate) fn mount_script(url: &str, root: &str) -> String {
    let script = format!(
        r#"set -e
D={root}
BIN=/usr/local/lib/everruns-fsd-v2/fsdmount
mounted() {{ awk -v d="$D" '$2 == d && $1 == "fsd" && $3 ~ /^fuse/ {{ f = 1 }} END {{ exit !f }}' /proc/mounts; }}
if mounted; then
  if msg=$(LC_ALL=C timeout 5 stat -f -c %T -- "$D" 2>&1); then
    if [ -x "$BIN" ]; then exit 0; fi
    # Upgrade the original client, which unlinked before rename. Do not
    # force a busy live mount off the machine.
    sudo umount -- "$D"
  else
    case "$msg" in
      *"Transport endpoint is not connected"*) sudo umount -l -- "$D" ;;
      *) echo "fsdmount probe failed: $msg" >&2; exit 6 ;;
    esac
  fi
fi
if [ ! -x "$BIN" ]; then
  T=$(mktemp)
  A=$(uname -m)
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL --retry 3 --max-time 60 -o "$T" {url}/v1/fsd/fsdmount/"$A"
  else
    wget -q -T 60 -O "$T" {url}/v1/fsd/fsdmount/"$A"
  fi
  sudo install -D -m 0755 "$T" "$BIN"
  rm -f "$T"
fi
sudo mkdir -p "$D"
if [ -n "$(ls -A "$D" 2>/dev/null)" ]; then
  echo "the workspace folder is not empty" >&2
  exit 4
fi
U=$(id -u); G=$(id -g)
sudo setsid -f sh -c 'FSDMOUNT_TOKEN_FILE={token} exec "$@" >>/tmp/fsdmount.log 2>&1' sh "$BIN" --server {url} --uid "$U" --gid "$G" "$D"
i=0
while [ $i -lt 100 ]; do
  mounted && exit 0
  i=$((i + 1)); sleep 0.1
done
tail -n 20 /tmp/fsdmount.log >&2 2>/dev/null || true
echo "fsdmount did not come up" >&2
exit 5
"#,
        root = shell_quote(root),
        url = shell_quote(url),
        token = TOKEN_FILE,
    );
    format!("sh -c {}", shell_quote(&script))
}

impl Call<'_> {
    /// Write a fresh token for `state`'s sandbox into it.
    async fn write_token(
        &self,
        state: &SessionSandboxState,
        link: &FsdLink,
        tenant: Option<&str>,
        generation: uuid::Uuid,
    ) -> Result<i64, ToolExecutionResult> {
        let ttl = crate::fsd::TOKEN_TTL;
        let token = crate::fsd::mint(
            &link.key,
            self.context.session_id,
            tenant,
            &state.instance.external_id,
            generation,
            ttl,
        );
        self.exec(state, format!("umask 077 && mkdir -p {TOKEN_DIR}"))
            .await?;
        self.provider
            .write_file(
                self.context,
                self.config,
                &state.instance,
                TOKEN_FILE,
                token.as_bytes(),
            )
            .await?;
        Ok(crate::node::now_ms() + ttl.as_millis() as i64)
    }

    /// Mount the session's files at `root` if this sandbox mounts.
    pub(crate) async fn mount(
        &self,
        state: &mut SessionSandboxState,
        link: &FsdLink,
        root: &str,
        tenant: Option<&str>,
    ) -> Result<Outcome, ToolExecutionResult> {
        let record = MountRecord::of(state);
        let root = record
            .as_ref()
            .and_then(|r| r.root.clone())
            .unwrap_or_else(|| mount_root(root));
        // The mounted folder is the workspace root for every tool; a
        // sandbox that falls back to pushes keeps the provider's.
        let provider_root = state.instance.workspace_path.replace(root.clone());
        let now = crate::node::now_ms();
        let remount = record.is_some();
        if let Some(mut current) = record.filter(|r| r.mounted)
            && let Some(generation) = current.generation
        {
            let refresh = current.exp_ms - now <= REFRESH_BEFORE.as_millis() as i64;
            if refresh {
                current.exp_ms = self.write_token(state, link, tenant, generation).await?;
                current.save(self, state).await?;
            }
            // Also repairs a missing mount or a dead FUSE connection. An
            // established durable folder must never fall back to pushes.
            self.exec(state, mount_script(&link.url, &root)).await?;
            return Ok(Outcome::Mounted(if refresh {
                "refresh"
            } else {
                "mounted"
            }));
        }
        let sandbox = state.instance.external_id.clone();
        let generation = uuid::Uuid::new_v4();
        let mut pending = MountRecord {
            sandbox: sandbox.clone(),
            generation: Some(generation),
            mode: "mount".into(),
            mounted: false,
            exp_ms: 0,
            error: None,
            root: Some(root.clone()),
        };
        // fsdmount authenticates its first listing before mounting. Publish
        // this generation first so it can start with no authorization gap.
        pending.save(self, state).await?;
        let mounted = async {
            let exp_ms = self.write_token(state, link, tenant, generation).await?;
            self.exec(state, mount_script(&link.url, &root)).await?;
            Ok::<_, ToolExecutionResult>(exp_ms)
        }
        .await;
        match mounted {
            Ok(exp_ms) => {
                pending.mounted = true;
                pending.exp_ms = exp_ms;
                pending.save(self, state).await?;
                Ok(Outcome::Mounted("mount"))
            }
            Err(error) if remount => {
                // This token may already have reached the sandbox.
                pending.generation = None;
                pending.save(self, state).await?;
                tracing::warn!(
                    session = %self.context.session_id,
                    sandbox = %sandbox,
                    error = %error.with_causes(),
                    "could not mount the session's files again"
                );
                Err(ToolExecutionResult::tool_error(
                    "The sandbox could not reach the session's files after it restarted. \
                     Try the command again in a moment.",
                ))
            }
            Err(error) => {
                let reason = match &error {
                    ToolExecutionResult::ToolError(message) => message.clone(),
                    other => format!("{other:?}"),
                };
                tracing::warn!(
                    session = %self.context.session_id,
                    sandbox = %sandbox,
                    reason = %reason,
                    "could not mount the session's files; pushing to this sandbox instead"
                );
                state.instance.workspace_path = provider_root;
                MountRecord {
                    sandbox,
                    generation: None,
                    mode: "push".into(),
                    mounted: false,
                    exp_ms: 0,
                    error: Some(reason.chars().take(500).collect()),
                    root: None,
                }
                .save(self, state)
                .await?;
                Ok(Outcome::Push)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_capabilities::session_sandbox::{
        SessionSandboxConfig, SessionSandboxContext, SessionSandboxExecRequest,
        SessionSandboxExecResponse, SessionSandboxInstance, SessionSandboxProvider,
        SessionSandboxReadFileResponse, SessionSandboxStatusResponse,
        SessionSandboxWriteFileResponse,
    };
    use everruns_core::tool_context::ToolContext;

    fn state(external_id: &str, metadata: serde_json::Value) -> SessionSandboxState {
        SessionSandboxState {
            sandbox: None,
            provider: "daytona".into(),
            status: everruns_capabilities::session_sandbox::SessionSandboxStatus::Running,
            instance: SessionSandboxInstance {
                external_id: external_id.into(),
                display_name: None,
                workspace_path: None,
                provider_state: json!({}),
                metadata,
            },
            init_completed_at: None,
            last_init_error: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    /// Plays a Daytona sandbox for [`Call::mount`]: records commands and
    /// written files, and fails the mount script when told to.
    #[derive(Default)]
    struct FakeSandbox {
        commands: parking_lot::Mutex<Vec<String>>,
        files: parking_lot::Mutex<Vec<String>>,
        fail_mount: Option<&'static str>,
    }

    #[async_trait::async_trait]
    impl SessionSandboxProvider for FakeSandbox {
        fn id(&self) -> &str {
            "daytona"
        }
        async fn create(
            &self,
            _: &dyn SessionSandboxContext,
            _: &SessionSandboxConfig,
        ) -> Result<SessionSandboxInstance, ToolExecutionResult> {
            unreachable!()
        }
        async fn resume(
            &self,
            _: &dyn SessionSandboxContext,
            _: &SessionSandboxConfig,
            i: &SessionSandboxInstance,
        ) -> Result<SessionSandboxInstance, ToolExecutionResult> {
            Ok(i.clone())
        }
        async fn pause(
            &self,
            _: &dyn SessionSandboxContext,
            _: &SessionSandboxConfig,
            i: &SessionSandboxInstance,
        ) -> Result<SessionSandboxInstance, ToolExecutionResult> {
            Ok(i.clone())
        }
        async fn delete(
            &self,
            _: &dyn SessionSandboxContext,
            _: &SessionSandboxConfig,
            _: &SessionSandboxInstance,
        ) -> Result<(), ToolExecutionResult> {
            Ok(())
        }
        async fn exec(
            &self,
            _: &dyn SessionSandboxContext,
            _: &SessionSandboxConfig,
            _: &SessionSandboxInstance,
            request: &SessionSandboxExecRequest,
        ) -> Result<SessionSandboxExecResponse, ToolExecutionResult> {
            self.commands.lock().push(request.command.clone());
            // Daytona returns one combined stream, in stdout.
            let failed = self
                .fail_mount
                .filter(|_| request.command.contains("FSDMOUNT_TOKEN_FILE="));
            Ok(SessionSandboxExecResponse {
                exit_code: if failed.is_some() { 4 } else { 0 },
                stdout: failed.unwrap_or_default().to_string(),
                stderr: String::new(),
                success: failed.is_none(),
                truncated: false,
                total_lines: 0,
                raw_output: None,
                hint: None,
            })
        }
        async fn read_file(
            &self,
            _: &dyn SessionSandboxContext,
            _: &SessionSandboxConfig,
            _: &SessionSandboxInstance,
            _: &str,
        ) -> Result<SessionSandboxReadFileResponse, ToolExecutionResult> {
            unreachable!()
        }
        async fn write_file(
            &self,
            _: &dyn SessionSandboxContext,
            _: &SessionSandboxConfig,
            _: &SessionSandboxInstance,
            path: &str,
            content: &[u8],
        ) -> Result<SessionSandboxWriteFileResponse, ToolExecutionResult> {
            self.files.lock().push(path.to_owned());
            Ok(SessionSandboxWriteFileResponse {
                path: path.to_owned(),
                bytes_written: content.len(),
            })
        }
        async fn status(
            &self,
            _: &dyn SessionSandboxContext,
            _: &SessionSandboxConfig,
            _: &SessionSandboxState,
        ) -> Result<SessionSandboxStatusResponse, ToolExecutionResult> {
            unreachable!()
        }
    }

    fn context() -> ToolContext {
        ToolContext::with_storage_store(
            everruns_contracts::typed_id::SessionId::new(),
            std::sync::Arc::new(everruns_core::host::InMemorySessionStorageStore::new()),
        )
    }

    fn daytona() -> SessionSandboxConfig {
        SessionSandboxConfig {
            provider: "daytona".into(),
            ..Default::default()
        }
    }

    fn link() -> FsdLink {
        FsdLink {
            url: "https://fsd.example.com".into(),
            key: b"k".to_vec(),
        }
    }

    #[tokio::test]
    async fn a_fresh_sandbox_mounts_in_its_own_folder_under_the_home() {
        let sandbox = FakeSandbox::default();
        let (context, config) = (context(), daytona());
        let call = Call {
            context: &context,
            provider: &sandbox,
            config: &config,
        };
        let mut s = state("sbx-1", json!({}));
        s.instance.workspace_path = Some("/home/daytona".into());
        let outcome = call.mount(&mut s, &link(), "/home/daytona", None).await;
        assert!(
            matches!(outcome, Ok(Outcome::Mounted("mount"))),
            "{:?}",
            outcome.err()
        );
        // The home holds the image's dotfiles: mounting there would hide
        // them (and the script refuses a folder that is not empty).
        assert_eq!(
            s.instance.workspace_path.as_deref(),
            Some("/home/daytona/workspace")
        );
        let record = MountRecord::of(&s).unwrap();
        assert_eq!(record.root.as_deref(), Some("/home/daytona/workspace"));
        assert!(record.mounted);
        let script = sandbox
            .commands
            .lock()
            .iter()
            .find(|c| c.contains("FSDMOUNT_TOKEN_FILE="))
            .cloned()
            .unwrap();
        assert!(
            script.contains("D='\\''/home/daytona/workspace'\\''"),
            "{script}"
        );

        // A live record still probes the daemon, without rotating the token.
        assert!(matches!(
            call.mount(&mut s, &link(), "/home/daytona", None).await,
            Ok(Outcome::Mounted("mounted"))
        ));
        assert_eq!(sandbox.files.lock().len(), 1);
        assert!(sandbox.commands.lock().last().unwrap().contains("stat -f"));
        assert!(script.contains("umount -l"));
        let failed = FakeSandbox {
            fail_mount: Some("disconnected"),
            ..Default::default()
        };
        let retry = Call {
            provider: &failed,
            ..call
        };
        assert!(
            retry
                .mount(&mut s, &link(), "/home/daytona", None)
                .await
                .is_err()
        );
        assert_eq!(MountRecord::of(&s).unwrap().mode, "mount");

        // A resumed sandbox names the home again; the record wins.
        s.instance.workspace_path = Some("/home/daytona".into());
        let mut record = MountRecord::of(&s).unwrap();
        record.mounted = false;
        s.instance.metadata[MOUNT_KEY] = serde_json::to_value(&record).unwrap();
        let outcome = call.mount(&mut s, &link(), "/home/daytona", None).await;
        assert!(matches!(outcome, Ok(Outcome::Mounted("mount"))));
        assert_eq!(
            s.instance.workspace_path.as_deref(),
            Some("/home/daytona/workspace")
        );
    }

    #[tokio::test]
    async fn a_failed_first_mount_keeps_the_providers_root_and_says_why() {
        let sandbox = FakeSandbox {
            fail_mount: Some("the workspace folder is not empty"),
            ..Default::default()
        };
        let (context, config) = (context(), daytona());
        let call = Call {
            context: &context,
            provider: &sandbox,
            config: &config,
        };
        let mut s = state("sbx-1", json!({}));
        s.instance.workspace_path = Some("/home/daytona".into());
        let outcome = call.mount(&mut s, &link(), "/home/daytona", None).await;
        assert!(matches!(outcome, Ok(Outcome::Push)), "{:?}", outcome.err());
        assert_eq!(s.instance.workspace_path.as_deref(), Some("/home/daytona"));
        let record = MountRecord::of(&s).unwrap();
        assert_eq!(record.mode, "push");
        assert!(
            record
                .error
                .as_deref()
                .unwrap()
                .ends_with("exit 4: the workspace folder is not empty"),
            "{:?}",
            record.error
        );
    }

    #[test]
    fn a_sealed_state_only_exposes_the_current_mount_binding() {
        use everruns_contracts::dataplane_seal as seal;
        let generation = uuid::Uuid::new_v4();
        let mut current = state(
            "sbx-1",
            json!({MOUNT_KEY: {
                "mode": "mount", "generation": generation, "sandbox": "sbx-1"
            }}),
        );
        let key = seal::random_key();
        let store = |state: &SessionSandboxState| {
            let plain = serde_json::to_string(state).unwrap();
            let sealed =
                seal::seal_session_secret(&key, "key", "org", "session", "session_sandbox", &plain)
                    .unwrap();
            let stored = bind_secret(&plain, sealed).unwrap();
            assert_eq!(
                seal::open_session_secret(
                    &key,
                    "key",
                    "org",
                    "session",
                    "session_sandbox",
                    &stored
                )
                .unwrap(),
                plain
            );
            assert!(!stored.contains("sbx-1"));
            stored_binding(&stored)
        };
        assert_eq!(store(&current), Some(binding("sbx-1", generation)));
        current.instance.external_id = "sbx-2".into();
        assert_eq!(store(&current), None);
        current.instance.external_id = "sbx-1".into();
        current.status = everruns_capabilities::session_sandbox::SessionSandboxStatus::Paused;
        assert_eq!(store(&current), None);
    }

    #[test]
    fn the_mount_folder_is_its_own_under_the_providers_root() {
        assert_eq!(mount_root("/home/daytona"), "/home/daytona/workspace");
        assert_eq!(mount_root("/home/daytona/"), "/home/daytona/workspace");
        assert_eq!(mount_root("/workspace"), "/workspace");
        assert_eq!(mount_root("/srv/workspace"), "/srv/workspace");
    }

    #[test]
    fn only_fresh_sandboxes_of_mounting_providers_start_mounting() {
        let empty = state("sbx-1", json!({}));
        assert!(wanted(&empty, "daytona", true));
        assert!(
            !wanted(&empty, "daytona", false),
            "a pushed sandbox stays pushed"
        );
        assert!(!wanted(&empty, "e2b", true));
        let mounting = state(
            "sbx-1",
            json!({ MOUNT_KEY: { "sandbox": "sbx-1", "mode": "mount", "mounted": false } }),
        );
        assert!(
            wanted(&mounting, "daytona", false),
            "a resumed mount mounts again"
        );
        let fell_back = state(
            "sbx-1",
            json!({ MOUNT_KEY: { "sandbox": "sbx-1", "mode": "push", "error": "no fuse" } }),
        );
        assert!(!wanted(&fell_back, "daytona", true));
        // A record about another sandbox (this one replaced it) is ignored.
        let replaced = state(
            "sbx-2",
            json!({ MOUNT_KEY: { "sandbox": "sbx-1", "mode": "push" } }),
        );
        assert!(wanted(&replaced, "daytona", true));
        assert!(MountRecord::of(&replaced).is_none());
    }

    #[test]
    fn missing_mount_link_never_switches_an_existing_mount_to_pushes() {
        let new = state("sbx-1", json!({}));
        assert!(select_link(&new, "daytona", true, None).unwrap().is_none());
        let mounting = state(
            "sbx-1",
            json!({ MOUNT_KEY: { "sandbox": "sbx-1", "mode": "mount", "mounted": false } }),
        );
        assert!(select_link(&mounting, "daytona", false, None).is_err());
        let link = link();
        assert!(
            select_link(&mounting, "daytona", false, Some(&link))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn the_mount_script_quotes_and_never_carries_the_token() {
        let script = mount_script("https://fsd.example.com", "/home/daytona/work space");
        assert!(script.starts_with("sh -c '"));
        assert!(script.contains("fsd.example.com"));
        assert!(script.contains("work space"));
        assert!(script.contains("FSDMOUNT_TOKEN_FILE=/tmp/.everruns-fsd/token"));
        assert!(!script.contains("fsd2."));
    }

    #[test]
    fn probe_only_detaches_a_disconnected_daemon() {
        // Run the real shell branches with a fake mount table and provider
        // commands. No mount privileges or network are needed.
        let script = mount_script("https://fsd.example.com", "/work")
            // macOS has no /bin/true, which would enter the real download path.
            .replace("/usr/local/lib/everruns-fsd-v2/fsdmount", "/usr/bin/true");
        let run = |error: &str| {
            let mocks = r#"
                awk() { return 0; }
                timeout() { [ -z "$PROBE_ERROR" ] && return 0; echo "$PROBE_ERROR" >&2; return 1; }
                sudo() { echo "$@"; }
                ls() { return 0; }
            "#;
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(script.replacen("set -e", &format!("set -e\n{mocks}"), 1))
                .env("PROBE_ERROR", error)
                .output()
                .unwrap();
            (out.status.success(), String::from_utf8(out.stdout).unwrap())
        };
        assert_eq!(run(""), (true, String::new()));
        assert_eq!(run("Input/output error"), (false, String::new()));
        let (ok, actions) = run("Transport endpoint is not connected");
        assert!(
            ok && actions.contains("umount -l -- /work") && actions.contains("setsid -f"),
            "{actions}"
        );
    }
}
