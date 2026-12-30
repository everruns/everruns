//! `everruns browser`: the browser on this computer, for the agents its
//! person talks to (the `personal_browser` capability).
//!
//! Decisions:
//! - Chrome runs with a profile of its own, never the person's everyday one:
//!   agents reach only the sites signed in to there. Recent Chrome versions
//!   refuse remote control of the default profile anyway.
//! - The window is visible, so the person sees what happens and can take
//!   over; `--headless` is for machines without a screen.
//! - This process asks the server for work and nothing listens for it. Chrome's
//!   own control port is on loopback, at a random port.
//! - The actions are the hosted `browser` tool's code, so both behave the same.
//!   Private and loopback addresses are refused here as they are there.
//! - What the agent types is never printed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use everruns_contracts::runtime::browser_use::{BrowserUseConfig, clean_state_text};
use everruns_contracts::runtime::personal_browser::{BrowserAnswer, BrowserImage, BrowserWork};
use everruns_contracts::runtime::session_services::{KeyInfo, SecretInfo, SessionStorageStore};
use everruns_contracts::runtime::tool_context::ToolContext;
use everruns_contracts::runtime::tools::{Tool, ToolExecutionResult};
use everruns_contracts::typed_id::SessionId;
use everruns_integrations::browserless::browser_use::BrowserTool;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use super::api::{ApiClient, ApiError};
use crate::user_dirs;

const CONNECTIONS: &str = "/v1/platform/user/browsers";
/// How long Chrome gets to open its control port.
const CHROME_START: Duration = Duration::from_secs(30);
/// How long Chrome gets to close after Ctrl+C.
const CHROME_STOP: Duration = Duration::from_secs(5);
const RETRY_FIRST: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(30);
/// Tries an answer gets before it is dropped.
const ANSWER_ATTEMPTS: u32 = 4;
/// Chrome writes its control port and path here, inside the profile.
const PORT_FILE: &str = "DevToolsActivePort";

#[derive(clap::Args)]
pub struct BrowserArgs {
    /// Folder for the browser profile, where its sign-ins are kept
    #[arg(long, value_name = "DIR")]
    data_dir: Option<PathBuf>,

    /// Chrome, Edge or Chromium program to run (default: the one found)
    #[arg(long, value_name = "FILE")]
    chrome: Option<PathBuf>,

    /// Run without a window
    #[arg(long)]
    headless: bool,
}

pub async fn run(args: BrowserArgs, client: &ApiClient<'_>, quiet: bool) -> Result<()> {
    let profile = match args.data_dir {
        Some(dir) => dir,
        None => user_dirs::data_dir()
            .context("Could not find your data folder; pass --data-dir")?
            .join("everruns")
            .join("browser"),
    };
    let mut chrome = Chrome::open(args.chrome.as_deref(), &profile, args.headless).await?;
    let name = hostname::get()
        .ok()
        .and_then(|name| name.into_string().ok())
        .unwrap_or_else(|| "computer".to_string());
    let id = connect(client, &name).await?;
    if !quiet {
        eprintln!("Your browser is connected as {name}. Agents you allow can use this window.");
        eprintln!("Sign in there to the sites you want them to use. Press Ctrl+C to disconnect.\n");
    }
    let ws_url = chrome.ws_url.clone();
    let outcome = tokio::select! {
        _ = tokio::signal::ctrl_c() => Ok(()),
        outcome = serve(client, &id, &ws_url, quiet) => outcome,
        () = chrome.closed() => Ok(()),
    };
    // Best effort: a connection that stops asking is taken for closed soon.
    let _ = client
        .request(Method::DELETE, &format!("{CONNECTIONS}/{id}"))
        .timeout(Duration::from_secs(5))
        .send()
        .await;
    chrome.stop().await;
    if !quiet {
        eprintln!("Disconnected.");
    }
    outcome
}

async fn connect(client: &ApiClient<'_>, name: &str) -> Result<String> {
    let response = client
        .request(Method::POST, CONNECTIONS)
        .json(&json!({ "name": name }))
        .send()
        .await
        .context("Failed to reach the server")?;
    if response.status() == StatusCode::NOT_FOUND {
        bail!("This server does not support personal browsers yet; update it first");
    }
    if !response.status().is_success() {
        return Err(
            ApiError::from_response("Could not connect the browser", response)
                .await
                .into(),
        );
    }
    let body: Value = response.json().await?;
    body["id"]
        .as_str()
        .map(ToOwned::to_owned)
        .context("The server returned no connection id")
}

/// Run actions one after another until the connection is over.
async fn serve(client: &ApiClient<'_>, id: &str, ws_url: &str, quiet: bool) -> Result<()> {
    let storage = Arc::new(Notes::default());
    let mut retry = RETRY_FIRST;
    loop {
        let sent = client
            .request(Method::POST, &format!("{CONNECTIONS}/{id}/next"))
            .send()
            .await;
        let response = match sent {
            Ok(response) if response.status().is_server_error() => None,
            Ok(response) => Some(response),
            Err(_) => None,
        };
        let Some(response) = response else {
            // The network or the server is away: keep the window, try again.
            tokio::time::sleep(retry).await;
            retry = (retry * 2).min(RETRY_MAX);
            continue;
        };
        retry = RETRY_FIRST;
        match response.status() {
            StatusCode::NO_CONTENT => continue,
            StatusCode::GONE => bail!(
                "Another computer connected as your browser, so this one stopped. Run `everruns browser` again to use this one."
            ),
            status if !status.is_success() => {
                return Err(ApiError::from_response("The connection ended", response)
                    .await
                    .into());
            }
            _ => {}
        }
        let work: BrowserWork = response
            .json()
            .await
            .context("Failed to read an action from the server")?;
        let call = work.call_id;
        if !quiet {
            eprintln!("{}", describe(&work));
        }
        let answer = perform(work, ws_url, &storage).await;
        if !quiet && let Some(error) = &answer.error {
            eprintln!("  {}", clean_state_text(error));
        }
        send_answer(client, &format!("{CONNECTIONS}/{id}/calls/{call}"), &answer).await;
    }
}

async fn send_answer(client: &ApiClient<'_>, path: &str, answer: &BrowserAnswer) {
    let mut delay = RETRY_FIRST;
    for _ in 0..ANSWER_ATTEMPTS {
        match client.request(Method::POST, path).json(answer).send().await {
            Ok(response) if !response.status().is_server_error() => return,
            _ => tokio::time::sleep(delay).await,
        }
        delay *= 2;
    }
}

/// One line about an action. Text the agent types stays out of it.
fn describe(work: &BrowserWork) -> String {
    let action = work.arguments["action"].as_str().unwrap_or("action");
    let agent = match work.agent.as_str() {
        "" => "Agent",
        name => name,
    };
    let line = match work.arguments["url"].as_str() {
        Some(url) => format!("{agent}: {action} {url}"),
        None => format!("{agent}: {action}"),
    };
    // The agent's name and the address are other people's text.
    clean_state_text(&line)
}

async fn perform(work: BrowserWork, ws_url: &str, storage: &Arc<Notes>) -> BrowserAnswer {
    let failed = |error: String| BrowserAnswer {
        error: Some(error),
        ..Default::default()
    };
    let context = ToolContext::new(work.session_id)
        .with_storage_store_arc(storage.clone())
        .with_network_access(work.network_access);
    let tool = BrowserTool::on_own_browser(
        BrowserUseConfig::from_value_or_default(&work.config),
        ws_url.to_string(),
    );
    match tool.execute_with_context(work.arguments, &context).await {
        ToolExecutionResult::Success(result) => BrowserAnswer {
            result,
            ..Default::default()
        },
        ToolExecutionResult::SuccessWithImages { result, images } => BrowserAnswer {
            result,
            images: images
                .into_iter()
                .map(|image| BrowserImage {
                    base64: image.base64,
                    media_type: image.media_type,
                })
                .collect(),
            error: None,
        },
        ToolExecutionResult::ToolError(error) => failed(error),
        _ => failed("The browser could not run this action.".to_string()),
    }
}

// ============================================================================
// Chrome
// ============================================================================

struct Chrome {
    /// None when the profile's window was already open.
    child: Option<tokio::process::Child>,
    ws_url: String,
}

impl Chrome {
    async fn open(program: Option<&Path>, profile: &Path, headless: bool) -> Result<Self> {
        std::fs::create_dir_all(profile)
            .with_context(|| format!("Could not create {}", profile.display()))?;
        // It holds sign-ins: nobody else on this computer may read it.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(profile, std::fs::Permissions::from_mode(0o700))?;
        }
        if let Some(ws_url) = running(profile).await {
            return Ok(Self {
                child: None,
                ws_url,
            });
        }
        let _ = std::fs::remove_file(profile.join(PORT_FILE));
        let program = match program {
            Some(program) => program.to_path_buf(),
            None => installed()
                .into_iter()
                .find(|path| path.is_file())
                .context("Could not find Chrome, Edge or Chromium; pass --chrome")?,
        };
        let mut command = tokio::process::Command::new(&program);
        command
            .arg(format!("--user-data-dir={}", profile.display()))
            .args([
                "--remote-debugging-port=0",
                "--no-first-run",
                "--no-default-browser-check",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if headless {
            command.arg("--headless=new");
        }
        // Chrome's sandbox cannot start as root, which containers run as.
        #[cfg(target_os = "linux")]
        if rustix::process::geteuid().is_root() {
            command.arg("--no-sandbox");
        }
        let mut child = command
            .arg("about:blank")
            .spawn()
            .with_context(|| format!("Could not start {}", program.display()))?;
        let deadline = tokio::time::Instant::now() + CHROME_START;
        while tokio::time::Instant::now() < deadline {
            if let Some(ws_url) = running(profile).await {
                return Ok(Self {
                    child: Some(child),
                    ws_url,
                });
            }
            if let Some(status) = child.try_wait()? {
                bail!("{} stopped at once ({status})", program.display());
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        bail!("{} did not open in time", program.display())
    }

    /// Resolves when the person closes the browser.
    async fn closed(&mut self) {
        match &mut self.child {
            Some(child) => {
                let _ = child.wait().await;
            }
            None => std::future::pending().await,
        }
    }

    /// Ctrl+C reaches Chrome too and it closes by itself, saving sign-ins.
    async fn stop(mut self) {
        let Some(child) = &mut self.child else {
            return;
        };
        #[cfg(unix)]
        if let Some(pid) = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(rustix::process::Pid::from_raw)
        {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
        }
        if tokio::time::timeout(CHROME_STOP, child.wait())
            .await
            .is_err()
        {
            let _ = child.kill().await;
        }
    }
}

/// The control address of the browser that has `profile` open, if one does.
async fn running(profile: &Path) -> Option<String> {
    let text = std::fs::read_to_string(profile.join(PORT_FILE)).ok()?;
    let (port, path) = control_address(&text)?;
    tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .ok()?;
    Some(format!("ws://127.0.0.1:{port}{path}"))
}

/// The port file: the port on one line, the browser's path on the next.
fn control_address(text: &str) -> Option<(u16, &str)> {
    let mut lines = text.lines();
    let port = lines.next()?.trim().parse().ok()?;
    let path = lines.next()?.trim();
    path.starts_with("/devtools/browser/")
        .then_some((port, path))
}

/// Where Chrome, Edge and Chromium are usually installed, best first.
fn installed() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let apps = [
            "Google Chrome.app/Contents/MacOS/Google Chrome",
            "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "Chromium.app/Contents/MacOS/Chromium",
        ];
        let mut roots = vec![PathBuf::from("/Applications")];
        roots.extend(user_dirs::home_dir().map(|home| home.join("Applications")));
        roots
            .iter()
            .flat_map(|root| apps.iter().map(|app| root.join(app)))
            .collect()
    }
    #[cfg(windows)]
    {
        ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
            .iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .flat_map(|root| {
                [
                    root.join(r"Google\Chrome\Application\chrome.exe"),
                    root.join(r"Microsoft\Edge\Application\msedge.exe"),
                ]
            })
            .collect()
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        let names = [
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
            "microsoft-edge",
        ];
        let path = std::env::var_os("PATH").unwrap_or_default();
        let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
        names
            .iter()
            .flat_map(|name| dirs.iter().map(move |dir| dir.join(name)))
            .collect()
    }
}

// ============================================================================
// Bookkeeping
// ============================================================================

/// Element refs, the current tab and action counts, per conversation, for as
/// long as this command runs.
#[derive(Default)]
struct Notes(Mutex<HashMap<(SessionId, String), String>>);

type Stored<T> = everruns_contracts::error::Result<T>;

impl Notes {
    fn values(&self) -> std::sync::MutexGuard<'_, HashMap<(SessionId, String), String>> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[async_trait]
impl SessionStorageStore for Notes {
    async fn set_value(&self, session: SessionId, key: &str, value: &str) -> Stored<()> {
        self.values()
            .insert((session, key.to_string()), value.to_string());
        Ok(())
    }
    async fn get_value(&self, session: SessionId, key: &str) -> Stored<Option<String>> {
        Ok(self.values().get(&(session, key.to_string())).cloned())
    }
    async fn delete_value(&self, session: SessionId, key: &str) -> Stored<bool> {
        Ok(self.values().remove(&(session, key.to_string())).is_some())
    }
    async fn list_keys(&self, _: SessionId) -> Stored<Vec<KeyInfo>> {
        Ok(Vec::new())
    }
    // The browser tool keeps no secrets.
    async fn set_secret(&self, _: SessionId, _: &str, _: &str) -> Stored<()> {
        Ok(())
    }
    async fn get_secret(&self, _: SessionId, _: &str) -> Stored<Option<String>> {
        Ok(None)
    }
    async fn delete_secret(&self, _: SessionId, _: &str) -> Stored<bool> {
        Ok(false)
    }
    async fn list_secrets(&self, _: SessionId) -> Stored<Vec<SecretInfo>> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work(arguments: Value) -> BrowserWork {
        BrowserWork {
            call_id: uuid::Uuid::now_v7(),
            session_id: SessionId::new(),
            agent: "Dot\u{1b}[2J".into(),
            arguments,
            config: Value::Null,
            network_access: None,
        }
    }

    #[test]
    fn a_line_names_the_address_and_never_what_is_typed() {
        let line = describe(&work(
            json!({"action": "navigate", "url": "https://example.com"}),
        ));
        assert!(line.ends_with("navigate https://example.com"), "{line}");
        assert!(!line.contains('\u{1b}'), "{line:?}");
        let line = describe(&work(json!({"action": "type", "text": "hunter2"})));
        assert!(!line.contains("hunter2"), "{line}");
    }

    #[test]
    fn the_port_file_is_read_only_when_it_is_chromes() {
        assert_eq!(
            control_address("9222\n/devtools/browser/abc\n"),
            Some((9222, "/devtools/browser/abc"))
        );
        for text in [
            "",
            "9222",
            "x\n/devtools/browser/abc",
            "9222\n@evil.example/",
        ] {
            assert_eq!(control_address(text), None, "{text}");
        }
    }

    #[tokio::test]
    async fn a_refused_address_is_answered_without_a_browser() {
        let answer = perform(
            work(json!({"action": "navigate", "url": "http://127.0.0.1:8080/"})),
            "ws://127.0.0.1:1/devtools/browser/none",
            &Arc::default(),
        )
        .await;
        assert!(answer.error.unwrap().contains("blocked"));
    }
}
