//! A small Kubernetes API client: just the calls the sandbox provider makes.
//!
//! Decision (2026-12): the provider used `kube`, whose client stack (tower,
//! hyper-util, its own TLS and auth layers) added about 8 MB to every server
//! binary for five verbs on four namespaced kinds. This module speaks the REST
//! API directly over the shared `reqwest` + rustls stack and keeps
//! `k8s-openapi` for the object types. What it supports, in the order `kube`
//! tries them:
//!
//! 1. kubeconfig (`KUBECONFIG`, a path list, else `~/.kube/config`): server,
//!    CA (file or data), insecure-skip-tls-verify, and the user's bearer token,
//!    token file, client certificate (file or data), basic auth, or `exec`
//!    credential plugin (the EKS/GKE/AKS way; its token is cached until it
//!    expires).
//! 2. in-cluster: `KUBERNETES_SERVICE_HOST`/`_PORT` and the service account's
//!    token and CA. The token file is re-read on every call, since the kubelet
//!    rotates it.
//!
//! Not supported, refused with an error: legacy `auth-provider` plugins and
//! `tls-server-name`.

use std::collections::HashMap;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use k8s_openapi::{NamespaceResourceScope, Resource};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

const SERVICE_ACCOUNT_DIR: &str = "/var/run/secrets/kubernetes.io/serviceaccount";
const APPLY_PATCH: &str = "application/apply-patch+yaml";

/// A failed Kubernetes call.
#[derive(Debug, Clone)]
pub enum KubeError {
    /// The API server answered with an error status.
    Api {
        code: u16,
        reason: String,
        message: String,
    },
    /// No answer, an unreadable answer, or no usable configuration.
    Transport(String),
}

impl KubeError {
    pub fn is_not_found(&self) -> bool {
        matches!(self, KubeError::Api { code: 404, .. })
    }
}

impl std::fmt::Display for KubeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KubeError::Api {
                code,
                reason,
                message,
            } => write!(f, "Kubernetes API: {message}: {reason} ({code})"),
            KubeError::Transport(message) => write!(f, "Kubernetes: {message}"),
        }
    }
}

impl std::error::Error for KubeError {}

fn transport(err: impl std::fmt::Display) -> KubeError {
    KubeError::Transport(err.to_string())
}

/// A connection to one API server. Cheap to clone.
#[derive(Clone)]
pub struct KubeClient {
    inner: Arc<Inner>,
}

struct Inner {
    http: reqwest::Client,
    /// Scheme, host and optional path prefix, without a trailing slash.
    base: String,
    auth: Auth,
}

enum Auth {
    None,
    Token(String),
    /// Re-read on every call: the kubelet rotates projected tokens.
    TokenFile(PathBuf),
    Basic(String, String),
    Exec(ExecPlugin),
}

impl KubeClient {
    /// Configuration the way `kubectl` finds it: kubeconfig first, then the
    /// in-cluster service account.
    pub async fn try_default() -> Result<Self, KubeError> {
        match kubeconfig_paths() {
            Some(paths) => Self::from_kubeconfig(&paths),
            None => Self::in_cluster(),
        }
    }

    /// An unauthenticated client for a plain-HTTP API server (tests).
    pub fn from_url(url: &str) -> Result<Self, KubeError> {
        Ok(Self {
            inner: Arc::new(Inner {
                http: reqwest::Client::builder().build().map_err(transport)?,
                base: url.trim_end_matches('/').to_string(),
                auth: Auth::None,
            }),
        })
    }

    fn in_cluster() -> Result<Self, KubeError> {
        let host = std::env::var("KUBERNETES_SERVICE_HOST").map_err(|_| {
            transport("no kubeconfig found and not running in a cluster (KUBERNETES_SERVICE_HOST)")
        })?;
        let port = std::env::var("KUBERNETES_SERVICE_PORT").unwrap_or_else(|_| "443".into());
        let host = if host.contains(':') {
            format!("[{host}]")
        } else {
            host
        };
        let dir = Path::new(SERVICE_ACCOUNT_DIR);
        let ca = std::fs::read(dir.join("ca.crt"))
            .map_err(|err| transport(format!("service account CA: {err}")))?;
        let http = tls_client(Some(&ca), None, false)?;
        Ok(Self {
            inner: Arc::new(Inner {
                http,
                base: format!("https://{host}:{port}"),
                auth: Auth::TokenFile(dir.join("token")),
            }),
        })
    }

    fn from_kubeconfig(paths: &[PathBuf]) -> Result<Self, KubeError> {
        let config = Kubeconfig::load(paths)?;
        let (cluster, user, dir) = config.current()?;
        if cluster.tls_server_name.is_some() {
            return Err(transport("kubeconfig tls-server-name is not supported"));
        }
        if user.auth_provider.is_some() {
            return Err(transport(
                "kubeconfig auth-provider plugins are not supported; use an exec plugin",
            ));
        }
        let ca = read_data(
            cluster.certificate_authority_data.as_deref(),
            cluster.certificate_authority.as_deref(),
            &dir,
        )?;
        let cert = read_data(
            user.client_certificate_data.as_deref(),
            user.client_certificate.as_deref(),
            &dir,
        )?;
        let key = read_data(
            user.client_key_data.as_deref(),
            user.client_key.as_deref(),
            &dir,
        )?;
        let identity = match (cert, key) {
            (Some(mut cert), Some(key)) => {
                cert.push(b'\n');
                cert.extend_from_slice(&key);
                Some(cert)
            }
            (None, None) => None,
            _ => {
                return Err(transport(
                    "kubeconfig has a client certificate without its key",
                ));
            }
        };
        let http = tls_client(
            ca.as_deref(),
            identity.as_deref(),
            cluster.insecure_skip_tls_verify,
        )?;
        let auth = if let Some(token) = user.token {
            Auth::Token(token)
        } else if let Some(file) = user.token_file {
            Auth::TokenFile(resolve(&dir, &file))
        } else if let Some(exec) = user.exec {
            Auth::Exec(ExecPlugin::new(exec, &dir))
        } else if let (Some(name), Some(password)) = (user.username, user.password) {
            Auth::Basic(name, password)
        } else {
            Auth::None
        };
        Ok(Self {
            inner: Arc::new(Inner {
                http,
                base: cluster.server.trim_end_matches('/').to_string(),
                auth,
            }),
        })
    }

    /// A request to `path_and_query` (starting with `/`), credentials set.
    pub async fn request(
        &self,
        method: Method,
        path_and_query: &str,
    ) -> Result<reqwest::RequestBuilder, KubeError> {
        let url = format!("{}{path_and_query}", self.inner.base);
        let builder = self.inner.http.request(method, url);
        Ok(match &self.inner.auth {
            Auth::None => builder,
            Auth::Token(token) => builder.bearer_auth(token),
            Auth::TokenFile(path) => {
                let token = tokio::fs::read_to_string(path)
                    .await
                    .map_err(|err| transport(format!("token file {}: {err}", path.display())))?;
                builder.bearer_auth(token.trim())
            }
            Auth::Basic(name, password) => builder.basic_auth(name, Some(password)),
            Auth::Exec(plugin) => builder.bearer_auth(plugin.token().await?),
        })
    }

    async fn call<T: DeserializeOwned>(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<T, KubeError> {
        let response = request.send().await.map_err(transport)?;
        let status = response.status();
        let body = response.bytes().await.map_err(transport)?;
        if !status.is_success() {
            return Err(api_error(status, &body));
        }
        serde_json::from_slice(&body).map_err(|err| transport(format!("unreadable answer: {err}")))
    }
}

fn api_error(status: StatusCode, body: &[u8]) -> KubeError {
    #[derive(Deserialize, Default)]
    struct Status {
        #[serde(default)]
        reason: String,
        #[serde(default)]
        message: String,
    }
    let parsed: Status = serde_json::from_slice(body).unwrap_or_default();
    KubeError::Api {
        code: status.as_u16(),
        reason: if parsed.reason.is_empty() {
            status.canonical_reason().unwrap_or("Unknown").to_string()
        } else {
            parsed.reason
        },
        message: if parsed.message.is_empty() {
            String::from_utf8_lossy(body).chars().take(300).collect()
        } else {
            parsed.message
        },
    }
}

/// How long one call to the cluster's API may take, start to end.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

fn tls_client(
    ca: Option<&[u8]>,
    identity: Option<&[u8]>,
    insecure: bool,
) -> Result<reqwest::Client, KubeError> {
    // Every call ends: an unanswered one would hold a tool call forever.
    // Requests into a sandbox set their own, longer limit.
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(REQUEST_TIMEOUT);
    if let Some(ca) = ca {
        // The cluster CA is the only trust anchor for the API server.
        let certs = reqwest::Certificate::from_pem_bundle(ca)
            .map_err(|err| transport(format!("cluster CA: {err}")))?;
        builder = builder.tls_certs_only(certs);
    }
    if let Some(pem) = identity {
        let identity = reqwest::Identity::from_pem(pem)
            .map_err(|err| transport(format!("client certificate: {err}")))?;
        builder = builder.identity(identity);
    }
    if insecure {
        builder = builder.tls_danger_accept_invalid_certs(true);
    }
    builder.build().map_err(transport)
}

/// The list answer: only `items` is read.
#[derive(Debug, Deserialize)]
pub struct ObjectList<K> {
    pub items: Vec<K>,
}

/// Calls on one namespaced kind, in one namespace.
pub struct Api<K> {
    client: KubeClient,
    /// `/api/v1/namespaces/<ns>/pods` and the like.
    collection: String,
    _kind: PhantomData<K>,
}

impl<K> Api<K>
where
    K: Resource<Scope = NamespaceResourceScope> + Serialize + DeserializeOwned,
{
    pub fn namespaced(client: KubeClient, namespace: &str) -> Self {
        let root = if K::GROUP.is_empty() {
            format!("/api/{}", K::VERSION)
        } else {
            format!("/apis/{}/{}", K::GROUP, K::VERSION)
        };
        Self {
            client,
            collection: format!("{root}/namespaces/{namespace}/{}", K::URL_PATH_SEGMENT),
            _kind: PhantomData,
        }
    }

    fn item(&self, name: &str) -> String {
        format!("{}/{name}", self.collection)
    }

    pub async fn create(&self, object: &K) -> Result<K, KubeError> {
        let request = self.client.request(Method::POST, &self.collection).await?;
        self.client.call(request.json(object)).await
    }

    pub async fn get(&self, name: &str) -> Result<K, KubeError> {
        let request = self.client.request(Method::GET, &self.item(name)).await?;
        self.client.call(request).await
    }

    /// `None` when the object does not exist.
    pub async fn get_opt(&self, name: &str) -> Result<Option<K>, KubeError> {
        match self.get(name).await {
            Ok(object) => Ok(Some(object)),
            Err(err) if err.is_not_found() => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Objects matching `label_selector` (`key=value,...`).
    pub async fn list(&self, label_selector: &str) -> Result<ObjectList<K>, KubeError> {
        let path = format!(
            "{}?labelSelector={}",
            self.collection,
            urlencoding::encode(label_selector)
        );
        let request = self.client.request(Method::GET, &path).await?;
        self.client.call(request).await
    }

    /// Delete `name`; `grace_period_seconds` overrides the object's own.
    pub async fn delete(
        &self,
        name: &str,
        grace_period_seconds: Option<i64>,
    ) -> Result<(), KubeError> {
        let mut request = self
            .client
            .request(Method::DELETE, &self.item(name))
            .await?;
        if let Some(seconds) = grace_period_seconds {
            request = request.json(&serde_json::json!({
                "apiVersion": "v1",
                "kind": "DeleteOptions",
                "gracePeriodSeconds": seconds,
            }));
        }
        self.client
            .call::<serde_json::Value>(request)
            .await
            .map(|_| ())
    }

    /// Server-side apply of `object` as `field_manager`, taking over fields
    /// another manager owns (`force=true`).
    pub async fn apply(&self, name: &str, field_manager: &str, object: &K) -> Result<K, KubeError> {
        let body = serde_json::to_vec(object).map_err(transport)?;
        let path = format!(
            "{}?fieldManager={}&force=true",
            self.item(name),
            urlencoding::encode(field_manager)
        );
        let request = self.client.request(Method::PATCH, &path).await?;
        self.client
            .call(
                request
                    .header(reqwest::header::CONTENT_TYPE, APPLY_PATCH)
                    .body(body),
            )
            .await
    }
}

// ---- kubeconfig ----

fn kubeconfig_paths() -> Option<Vec<PathBuf>> {
    if let Some(list) = std::env::var_os("KUBECONFIG") {
        let paths: Vec<PathBuf> = std::env::split_paths(&list)
            .filter(|path| !path.as_os_str().is_empty() && path.exists())
            .collect();
        if !paths.is_empty() {
            return Some(paths);
        }
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    let path = PathBuf::from(home).join(".kube").join("config");
    path.exists().then(|| vec![path])
}

#[derive(Debug, Default, Deserialize)]
struct KubeconfigFile {
    #[serde(rename = "current-context", default)]
    current_context: Option<String>,
    #[serde(default)]
    contexts: Vec<Named<ContextEntry>>,
    #[serde(default)]
    clusters: Vec<Named<ClusterEntry>>,
    #[serde(default)]
    users: Vec<Named<UserEntry>>,
}

#[derive(Debug, Deserialize)]
struct Named<T> {
    name: String,
    #[serde(alias = "context", alias = "cluster", alias = "user")]
    value: T,
}

#[derive(Debug, Clone, Deserialize)]
struct ContextEntry {
    cluster: String,
    #[serde(default)]
    user: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct ClusterEntry {
    server: String,
    certificate_authority: Option<String>,
    certificate_authority_data: Option<String>,
    #[serde(default)]
    insecure_skip_tls_verify: bool,
    tls_server_name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct UserEntry {
    token: Option<String>,
    #[serde(rename = "tokenFile")]
    token_file: Option<String>,
    client_certificate: Option<String>,
    client_certificate_data: Option<String>,
    client_key: Option<String>,
    client_key_data: Option<String>,
    username: Option<String>,
    password: Option<String>,
    exec: Option<ExecConfig>,
    auth_provider: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExecConfig {
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: Vec<ExecEnv>,
    #[serde(default)]
    api_version: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ExecEnv {
    name: String,
    value: String,
}

/// Every kubeconfig file in order; for each name the first file wins, as
/// `kubectl` merges them. Each entry keeps the directory of its file, which
/// relative paths resolve against.
struct Kubeconfig {
    current_context: Option<String>,
    contexts: HashMap<String, ContextEntry>,
    clusters: HashMap<String, (ClusterEntry, PathBuf)>,
    users: HashMap<String, (UserEntry, PathBuf)>,
}

impl Kubeconfig {
    fn load(paths: &[PathBuf]) -> Result<Self, KubeError> {
        let mut merged = Kubeconfig {
            current_context: None,
            contexts: HashMap::new(),
            clusters: HashMap::new(),
            users: HashMap::new(),
        };
        for path in paths {
            let text = std::fs::read_to_string(path)
                .map_err(|err| transport(format!("kubeconfig {}: {err}", path.display())))?;
            let file: KubeconfigFile = serde_saphyr::from_str(&text)
                .map_err(|err| transport(format!("kubeconfig {}: {err}", path.display())))?;
            let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
            merged.merge(file, &dir);
        }
        Ok(merged)
    }

    fn merge(&mut self, file: KubeconfigFile, dir: &Path) {
        if self.current_context.is_none() {
            self.current_context = file.current_context.filter(|name| !name.is_empty());
        }
        for entry in file.contexts {
            self.contexts.entry(entry.name).or_insert(entry.value);
        }
        for entry in file.clusters {
            self.clusters
                .entry(entry.name)
                .or_insert((entry.value, dir.to_path_buf()));
        }
        for entry in file.users {
            self.users
                .entry(entry.name)
                .or_insert((entry.value, dir.to_path_buf()));
        }
    }

    /// The current context's cluster and user, and the user's directory.
    fn current(self) -> Result<(ClusterEntry, UserEntry, PathBuf), KubeError> {
        let mut this = self;
        let name = this
            .current_context
            .clone()
            .ok_or_else(|| transport("kubeconfig has no current-context"))?;
        let context = this
            .contexts
            .remove(&name)
            .ok_or_else(|| transport(format!("kubeconfig context '{name}' is missing")))?;
        let (cluster, cluster_dir) = this.clusters.remove(&context.cluster).ok_or_else(|| {
            transport(format!(
                "kubeconfig cluster '{}' is missing",
                context.cluster
            ))
        })?;
        let (user, user_dir) = match this.users.remove(&context.user) {
            Some(found) => found,
            None => (UserEntry::default(), cluster_dir.clone()),
        };
        // Cluster paths resolve against the cluster's file; rewrite its CA
        // path now so one directory serves both below.
        let cluster = ClusterEntry {
            certificate_authority: cluster
                .certificate_authority
                .as_deref()
                .map(|path| resolve(&cluster_dir, path).to_string_lossy().into_owned()),
            ..cluster
        };
        Ok((cluster, user, user_dir))
    }
}

fn resolve(dir: &Path, path: &str) -> PathBuf {
    let path = Path::new(path);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        dir.join(path)
    }
}

/// Inline base64 `data` wins over a `file`.
fn read_data(
    data: Option<&str>,
    file: Option<&str>,
    dir: &Path,
) -> Result<Option<Vec<u8>>, KubeError> {
    if let Some(data) = data.filter(|data| !data.is_empty()) {
        return base64::engine::general_purpose::STANDARD
            .decode(data.trim())
            .map(Some)
            .map_err(|err| transport(format!("kubeconfig base64 data: {err}")));
    }
    match file.filter(|file| !file.is_empty()) {
        Some(file) => {
            let path = resolve(dir, file);
            std::fs::read(&path)
                .map(Some)
                .map_err(|err| transport(format!("{}: {err}", path.display())))
        }
        None => Ok(None),
    }
}

// ---- exec credential plugins ----

struct ExecPlugin {
    config: ExecConfig,
    dir: PathBuf,
    cached: Mutex<Option<CachedToken>>,
}

struct CachedToken {
    token: String,
    /// `None`: the plugin gave no expiry, so the token is kept.
    refresh_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl ExecPlugin {
    fn new(config: ExecConfig, dir: &Path) -> Self {
        Self {
            config,
            dir: dir.to_path_buf(),
            cached: Mutex::new(None),
        }
    }

    async fn token(&self) -> Result<String, KubeError> {
        let mut cached = self.cached.lock().await;
        if let Some(entry) = cached.as_ref()
            && entry.refresh_at.is_none_or(|at| chrono::Utc::now() < at)
        {
            return Ok(entry.token.clone());
        }
        let fresh = self.run().await?;
        let token = fresh.token.clone();
        *cached = Some(fresh);
        Ok(token)
    }

    async fn run(&self) -> Result<CachedToken, KubeError> {
        let api_version = self
            .config
            .api_version
            .clone()
            .unwrap_or_else(|| "client.authentication.k8s.io/v1".into());
        let info = serde_json::json!({
            "apiVersion": api_version,
            "kind": "ExecCredential",
            "spec": {"interactive": false},
        });
        // A bare command name is looked up on PATH; a relative path with a
        // separator resolves against the kubeconfig's directory.
        let command = if self.config.command.contains(std::path::MAIN_SEPARATOR) {
            resolve(&self.dir, &self.config.command)
        } else {
            PathBuf::from(&self.config.command)
        };
        let mut process = tokio::process::Command::new(&command);
        process
            .args(&self.config.args)
            .env("KUBERNETES_EXEC_INFO", info.to_string())
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        for var in &self.config.env {
            process.env(&var.name, &var.value);
        }
        let output = tokio::time::timeout(Duration::from_secs(60), process.output())
            .await
            .map_err(|_| transport(format!("exec plugin {} timed out", command.display())))?
            .map_err(|err| transport(format!("exec plugin {}: {err}", command.display())))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(transport(format!(
                "exec plugin {} failed ({}): {}",
                command.display(),
                output.status,
                stderr.trim().chars().take(300).collect::<String>()
            )));
        }
        parse_exec_credential(&output.stdout)
    }
}

fn parse_exec_credential(stdout: &[u8]) -> Result<CachedToken, KubeError> {
    #[derive(Deserialize)]
    struct Credential {
        status: Option<CredentialStatus>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CredentialStatus {
        token: Option<String>,
        expiration_timestamp: Option<chrono::DateTime<chrono::Utc>>,
    }
    let credential: Credential = serde_json::from_slice(stdout)
        .map_err(|err| transport(format!("exec plugin answer: {err}")))?;
    let status = credential
        .status
        .ok_or_else(|| transport("exec plugin answer has no status"))?;
    let token = status
        .token
        .filter(|token| !token.is_empty())
        .ok_or_else(|| {
            transport("exec plugin gave no token (client certificates are not supported)")
        })?;
    Ok(CachedToken {
        token,
        // Refresh a minute early so a call never carries an expired token.
        refresh_at: status
            .expiration_timestamp
            .map(|at| at - chrono::Duration::seconds(60)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use k8s_openapi::api::core::v1::Pod;
    use k8s_openapi::api::networking::v1::NetworkPolicy;

    #[test]
    fn paths_follow_the_kind() {
        let client = KubeClient::from_url("http://k8s/").unwrap();
        let pods: Api<Pod> = Api::namespaced(client.clone(), "sb");
        assert_eq!(pods.item("a"), "/api/v1/namespaces/sb/pods/a");
        let policies: Api<NetworkPolicy> = Api::namespaced(client, "sb");
        assert_eq!(
            policies.collection,
            "/apis/networking.k8s.io/v1/namespaces/sb/networkpolicies"
        );
    }

    fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn kubeconfig_merges_first_wins_and_resolves_relative_paths() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "token.txt", "abc\n");
        let first = write(
            dir.path(),
            "a.yaml",
            r#"
apiVersion: v1
kind: Config
current-context: dev
contexts:
- name: dev
  context: {cluster: c1, user: u1, namespace: x}
clusters:
- name: c1
  cluster: {server: "https://one.example:6443/", insecure-skip-tls-verify: true}
users:
- name: u1
  user: {tokenFile: token.txt}
"#,
        );
        let second = write(
            dir.path(),
            "b.yaml",
            r#"
current-context: other
clusters:
- name: c1
  cluster: {server: "https://two.example"}
"#,
        );
        let (cluster, user, user_dir) = Kubeconfig::load(&[first, second])
            .unwrap()
            .current()
            .unwrap();
        assert_eq!(cluster.server, "https://one.example:6443/");
        assert!(cluster.insecure_skip_tls_verify);
        assert_eq!(
            resolve(&user_dir, user.token_file.as_deref().unwrap()),
            dir.path().join("token.txt")
        );
    }

    #[test]
    fn kubeconfig_without_current_context_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "c.yaml", "clusters: []\n");
        let err = Kubeconfig::load(&[path]).unwrap().current().unwrap_err();
        assert!(err.to_string().contains("current-context"), "{err}");
    }

    #[test]
    fn exec_credential_token_and_expiry() {
        let parsed = parse_exec_credential(
            br#"{"apiVersion":"client.authentication.k8s.io/v1","kind":"ExecCredential",
                "status":{"token":"k8s-aws-v1.x","expirationTimestamp":"2030-01-01T00:15:00Z"}}"#,
        )
        .unwrap();
        assert_eq!(parsed.token, "k8s-aws-v1.x");
        assert_eq!(
            parsed.refresh_at.unwrap().to_rfc3339(),
            "2030-01-01T00:14:00+00:00"
        );
        assert!(parse_exec_credential(br#"{"status":{}}"#).is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn exec_plugin_runs_once_until_expiry() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let count = dir.path().join("count");
        let script = write(
            dir.path(),
            "plugin.sh",
            &format!(
                "#!/bin/sh\necho x >> {}\necho '{{\"status\":{{\"token\":\"t-'$TOKEN_SUFFIX'\"}}}}'\n",
                count.display()
            ),
        );
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let plugin = ExecPlugin::new(
            ExecConfig {
                command: script.to_string_lossy().into_owned(),
                args: vec![],
                env: vec![ExecEnv {
                    name: "TOKEN_SUFFIX".into(),
                    value: "1".into(),
                }],
                api_version: None,
            },
            dir.path(),
        );
        assert_eq!(plugin.token().await.unwrap(), "t-1");
        assert_eq!(plugin.token().await.unwrap(), "t-1");
        assert_eq!(std::fs::read_to_string(count).unwrap().lines().count(), 1);
    }

    #[test]
    fn api_errors_carry_the_status() {
        let err = api_error(
            StatusCode::NOT_FOUND,
            br#"{"kind":"Status","status":"Failure","reason":"NotFound","message":"pods \"a\" not found","code":404}"#,
        );
        assert!(err.is_not_found());
        assert_eq!(
            err.to_string(),
            "Kubernetes API: pods \"a\" not found: NotFound (404)"
        );
        let err = api_error(StatusCode::BAD_GATEWAY, b"upstream down");
        assert!(!err.is_not_found());
        assert!(err.to_string().contains("upstream down"));
    }
}
