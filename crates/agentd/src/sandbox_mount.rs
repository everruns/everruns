//! The session's files mounted in its sandbox (session files redesign,
//! 2026-12-07): instead of pushing files in, the sandbox runs `fsdmount`,
//! which serves the session's files at the workspace root straight from the
//! file service (`fsd.rs`). Nothing is copied through the executor, and what
//! the agent writes there is a session file at once.
//!
//! Decisions:
//! - Opt in per deployment: `AGENTD_FSD_SANDBOX_URL` names where sandboxes
//!   reach fsd. Unset, every sandbox is pushed to as before.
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
//! - A mount is found in `/proc/mounts`, not with `mountpoint`, which
//!   fails with EIO while fsd is unreachable; the mount itself answers EIO
//!   then and recovers on its own when fsd is back (checked live).
//! - The token is a file in the sandbox that `fsdmount` reads on every
//!   request, never in a command's text; it is replaced before it expires.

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
    /// From `AGENTD_FSD_SANDBOX_URL`, signing with the data plane's key.
    pub fn from_env() -> Option<Self> {
        let url = std::env::var(FSD_SANDBOX_URL_ENV).ok()?;
        let url = url.trim().trim_end_matches('/').to_owned();
        (!url.is_empty()).then(|| Self {
            url,
            key: crate::fsd::signing_key(),
        })
    }
}

/// A sandbox's mount, as its state records it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct MountRecord {
    /// The sandbox this record is about; a replacement starts over.
    pub sandbox: String,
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

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// The script that installs `fsdmount` if missing and mounts `root`
/// unless it is mounted. POSIX `sh`; prints nothing on success.
pub(crate) fn mount_script(url: &str, root: &str) -> String {
    let script = format!(
        r#"set -e
D={root}
mounted() {{ awk -v d="$D" '$2 == d {{ f = 1 }} END {{ exit !f }}' /proc/mounts; }}
mounted && exit 0
if ! command -v fsdmount >/dev/null 2>&1; then
  T=$(mktemp)
  A=$(uname -m)
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL --retry 3 --max-time 60 -o "$T" {url}/v1/fsd/fsdmount/"$A"
  else
    wget -q -T 60 -O "$T" {url}/v1/fsd/fsdmount/"$A"
  fi
  sudo install -m 0755 "$T" /usr/local/bin/fsdmount
  rm -f "$T"
fi
sudo mkdir -p "$D"
if [ -n "$(ls -A "$D" 2>/dev/null)" ]; then
  echo "the workspace folder is not empty" >&2
  exit 4
fi
U=$(id -u); G=$(id -g)
sudo setsid -f sh -c 'FSDMOUNT_TOKEN_FILE={token} exec fsdmount --server {url} --uid '"$U"' --gid '"$G"' '"'$D'"' >>/tmp/fsdmount.log 2>&1'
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
    ) -> Result<i64, ToolExecutionResult> {
        let ttl = crate::fsd::TOKEN_TTL;
        let token = crate::fsd::mint(
            &link.key,
            self.context.session_id,
            &state.instance.external_id,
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
        fresh: bool,
    ) -> Result<Outcome, ToolExecutionResult> {
        if !wanted(state, &self.config.provider, fresh) {
            return Ok(Outcome::Push);
        }
        let record = MountRecord::of(state);
        let root = record
            .as_ref()
            .and_then(|r| r.root.clone())
            .unwrap_or_else(|| mount_root(root));
        // The mounted folder is the workspace root for every tool; a
        // sandbox that falls back to pushes keeps the provider's.
        let provider_root = state.instance.workspace_path.replace(root.clone());
        let now = crate::node::now_ms();
        if let Some(mut record) = record.filter(|r| r.mounted) {
            if record.exp_ms - now > REFRESH_BEFORE.as_millis() as i64 {
                return Ok(Outcome::Mounted("mounted"));
            }
            record.exp_ms = self.write_token(state, link).await?;
            record.save(self, state).await?;
            return Ok(Outcome::Mounted("refresh"));
        }
        let remount = MountRecord::of(state).is_some_and(|r| r.mode == "mount");
        let mounted = async {
            let exp_ms = self.write_token(state, link).await?;
            self.exec(state, mount_script(&link.url, &root)).await?;
            Ok::<_, ToolExecutionResult>(exp_ms)
        }
        .await;
        let sandbox = state.instance.external_id.clone();
        match mounted {
            Ok(exp_ms) => {
                MountRecord {
                    sandbox,
                    mode: "mount".into(),
                    mounted: true,
                    exp_ms,
                    error: None,
                    root: Some(root),
                }
                .save(self, state)
                .await?;
                Ok(Outcome::Mounted("mount"))
            }
            Err(error) if remount => {
                tracing::warn!(
                    session = %self.context.session_id,
                    sandbox = %sandbox,
                    ?error,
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
                .filter(|_| request.command.contains("fsdmount --server"));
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
        let outcome = call.mount(&mut s, &link(), "/home/daytona", true).await;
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
            .find(|c| c.contains("fsdmount --server"))
            .cloned()
            .unwrap();
        assert!(
            script.contains("D='\\''/home/daytona/workspace'\\''"),
            "{script}"
        );

        // A resumed sandbox names the home again; the record wins.
        s.instance.workspace_path = Some("/home/daytona".into());
        let mut record = MountRecord::of(&s).unwrap();
        record.mounted = false;
        s.instance.metadata[MOUNT_KEY] = serde_json::to_value(&record).unwrap();
        let outcome = call.mount(&mut s, &link(), "/home/daytona", false).await;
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
        let outcome = call.mount(&mut s, &link(), "/home/daytona", true).await;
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
    fn the_mount_script_quotes_and_never_carries_the_token() {
        let script = mount_script("https://fsd.example.com", "/home/daytona/work space");
        assert!(script.starts_with("sh -c '"));
        assert!(script.contains("fsd.example.com"));
        assert!(script.contains("work space"));
        assert!(script.contains("FSDMOUNT_TOKEN_FILE=/tmp/.everruns-fsd/token"));
        assert!(!script.contains("fsd1."));
    }

    #[test]
    fn the_mount_script_is_valid_sh() {
        let script = mount_script("https://fsd.example.com", "/w");
        let inner = script.strip_prefix("sh -c ").unwrap_or_default().to_owned();
        let out = std::process::Command::new("sh")
            .arg("-n")
            .arg("-c")
            .arg(format!("eval {inner}"))
            .output();
        if let Ok(out) = out {
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}
