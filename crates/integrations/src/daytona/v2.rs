//! Daytona v2 management and toolbox wire contract.
//!
//! The v0 and v2 resource identifiers have different namespaces. In particular,
//! a v0 volume ID is not interchangeable with its imported v2 volume ID.

use reqwest::{Method, Url};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use super::state::{SandboxInfo, SnapshotInfo, VolumeInfo};

pub(super) const API_BASE: &str = "https://api.daytona.com";
const MAX_PAGES: usize = 1_000;

pub(super) fn is_sandbox_id(id: &str) -> bool {
    id.strip_prefix("sbx_").is_some_and(valid_id_suffix)
}

pub(super) fn is_legacy_id(id: &str) -> bool {
    let parts: Vec<_> = id.split('-').collect();
    parts.iter().map(|part| part.len()).eq([8, 4, 4, 4, 12])
        && parts
            .iter()
            .all(|part| part.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(super) fn is_volume_id(id: &str) -> bool {
    id.strip_prefix("vol_").is_some_and(valid_id_suffix)
}

const MAX_NAME_LEN: usize = 128;
const RESERVED_NAME_PREFIXES: [&str; 11] = [
    "sbx_",
    "vol_",
    "fn_",
    "img_",
    "snap_",
    "snap-",
    "build-",
    "refs",
    "by-digest",
    "prj-",
    "glb-",
];

/// A v2 sandbox name for a free-form title. Decision: v0 took any text, and our
/// default title has spaces, but v2 answers 400 unless a name is 1-128 chars of
/// `[A-Za-z0-9._-]` without a leading dot or reserved prefix. Every v2 create
/// and fork goes through here. An overlong name loses its middle, never its
/// unique suffix.
pub(super) fn sandbox_name(title: &str) -> String {
    let mut name = String::with_capacity(title.len());
    for c in title.trim().chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            name.push(c);
        } else if !name.ends_with('-') {
            name.push('-');
        }
    }
    let mut name = name.trim_start_matches(['.', '-']).to_string();
    let lower = name.to_ascii_lowercase();
    if name.is_empty() {
        name = "everruns".to_string();
    } else if RESERVED_NAME_PREFIXES.iter().any(|p| lower.starts_with(p)) {
        name.insert_str(0, "everruns-");
    }
    if name.len() > MAX_NAME_LEN {
        // ASCII only from here, so byte offsets are character offsets.
        const TAIL: usize = 32;
        let tail = name.split_off(name.len() - TAIL);
        name.truncate(MAX_NAME_LEN - TAIL);
        name.push_str(&tail);
    }
    name
}

fn valid_id_suffix(suffix: &str) -> bool {
    !suffix.is_empty()
        && suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct Sandbox {
    pub id: String,
    pub name: String,
    pub status: String,
    pub toolbox_proxy_url: Option<String>,
    #[serde(default)]
    pub labels: Option<BTreeMap<String, String>>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub last_activity_at: Option<String>,
    pub cpu: Option<f64>,
    pub memory_mib: Option<u64>,
    pub disk_mib: Option<u64>,
    pub image_ref: Option<String>,
    imported_from: Option<ImportedFrom>,
}

impl Sandbox {
    pub fn info(&self) -> SandboxInfo {
        SandboxInfo {
            id: self.id.clone(),
            name: Some(self.name.clone()),
            state: state(&self.status),
        }
    }
}

// Map provider status, not request acceptance, into Everruns' existing
// lifecycle vocabulary. Unknown future statuses must not become "started".
pub(super) fn state(status: &str) -> String {
    match status {
        "running" => "started",
        "queued" | "pending" | "assigned" | "booting" => "starting",
        "pausing" => "stopping",
        "paused" => "stopped",
        "deleting" => "destroying",
        "deleted" => "destroyed",
        "failed" | "lost" => "error",
        other => other,
    }
    .to_string()
}

#[derive(Deserialize)]
struct SandboxPage {
    sandboxes: Vec<Sandbox>,
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
struct ImagePage {
    images: Vec<Image>,
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
struct Image {
    id: String,
    name: Option<String>,
    status: String,
    class: String,
    disk_mib: Option<u64>,
    created_at: Option<String>,
    updated_at: Option<String>,
    #[serde(default)]
    deprecated: bool,
    #[serde(default)]
    anonymous: bool,
}

impl Image {
    fn info(self) -> SnapshotInfo {
        SnapshotInfo {
            id: self.id.clone(),
            name: self.name.unwrap_or(self.id),
            state: match self.status.as_str() {
                "ready" => "active".to_string(),
                "failed" | "error" => "error".to_string(),
                "deleting" | "deleted" => "removing".to_string(),
                other => other.to_string(),
            },
            cpu: None,
            mem: None,
            disk: self.disk_mib.map(|bytes| bytes / 1024),
            gpu: None,
            size: None,
            general: None,
            image_name: None,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct ImportedFrom {
    platform: String,
    id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct Volume {
    id: String,
    name: String,
    status: String,
    #[serde(rename = "type")]
    kind: String,
    imported_from: Option<ImportedFrom>,
}

impl Volume {
    fn matches_legacy(&self, id: &str) -> bool {
        self.imported_from
            .as_ref()
            .is_some_and(|source| source.platform == "v0" && source.id == id)
    }

    pub fn is_independent_ready_bucket(&self) -> bool {
        self.kind == "bucket" && self.status == "ready" && self.imported_from.is_none()
    }

    pub fn info(&self) -> VolumeInfo {
        VolumeInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            state: self.status.clone(),
        }
    }
}

#[derive(Deserialize)]
struct LegacySandboxPage {
    sandboxes: Vec<LegacySandbox>,
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
struct LegacySandbox {
    v0_id: String,
    class: String,
    status: String,
    importable: bool,
    labels: Option<BTreeMap<String, String>>,
}

#[derive(Deserialize)]
struct ImportResult {
    sandbox_id: String,
    existing: bool,
    #[serde(default)]
    warnings: Vec<String>,
    #[serde(default)]
    secret_env_vars: Vec<String>,
}

#[derive(Deserialize)]
struct VolumePage {
    volumes: Vec<Volume>,
    next_cursor: Option<String>,
}

#[derive(Debug, Serialize)]
pub(super) struct VolumeMount {
    pub volume: String,
    pub mount_path: String,
    pub subpath: String,
    pub read_only: bool,
}

#[derive(Debug, Serialize)]
pub(super) struct LifecyclePolicy {
    pub idle_expiry_seconds: u64,
    pub on_idle_timeout: &'static str,
    pub wake_on_request: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_timeout: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct NetworkPolicy {
    pub block_all: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_domains: Option<Vec<String>>,
    pub allow_cidrs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub passthrough_domains: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outbound_proxy: Option<Value>,
}

#[derive(Debug, Serialize)]
pub(super) struct CreateSandbox {
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    pub persistent: bool,
    pub create_timeout_seconds: u64,
    pub wait_seconds: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cores_max: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_mib: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_max_mib: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_mib: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_max_mib: Option<u64>,
    pub labels: BTreeMap<String, String>,
    pub env: BTreeMap<String, String>,
    pub lifecycle_policy: LifecyclePolicy,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network_policy: Option<NetworkPolicy>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub volumes: Vec<VolumeMount>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desktop: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

impl CreateSandbox {
    pub fn from_legacy_request(
        body: super::api::management::types::CreateSandbox,
    ) -> Result<Self, String> {
        let (image, tier) = match body.snapshot.as_deref() {
            Some("daytona-small") => (None, Some((0.5, 1024, 10240))),
            Some("daytona-medium") => (None, Some((1.0, 4096, 10240))),
            Some("daytona-large") => (None, Some((2.0, 8192, 10240))),
            Some(snapshot) => (Some(snapshot.to_owned()), Some((0.5, 1024, 10240))),
            None => (None, None),
        };
        let desktop = if body.env.contains_key("DISPLAY") {
            let resolution = body
                .env
                .get(super::computer::RESOLUTION_ENV)
                .map(String::as_str)
                .unwrap_or("1280x720");
            let (width, mut height) = resolution
                .split_once('x')
                .and_then(|(width, height)| {
                    Some((width.parse::<u32>().ok()?, height.parse::<u32>().ok()?))
                })
                .ok_or("Invalid Daytona desktop resolution")?;
            if (width, height) == (1280, 800) {
                height = 720;
            }
            if !matches!((width, height), (1024, 768) | (1280, 720) | (1920, 1080)) {
                return Err(
                    "Daytona v2 desktop supports 1024x768, 1280x720 or 1920x1080".to_string(),
                );
            }
            Some(
                serde_json::json!({"environment":"xfce","resolution":{"width":width,"height":height}}),
            )
        } else {
            None
        };
        let tier = if desktop.is_some() {
            Some((1.0, 2048, 10240))
        } else {
            tier
        };
        let volumes = body
            .volumes
            .iter()
            .map(|mount| {
                let volume = mount
                    .volume_id
                    .clone()
                    .ok_or("Daytona volume identifier is missing")?;
                if !is_volume_id(&volume) {
                    return Err("Daytona v2 create requires a mapped v2 volume identifier");
                }
                Ok(VolumeMount {
                    volume,
                    mount_path: mount
                        .mount_path
                        .clone()
                        .ok_or("Daytona mount path is missing")?,
                    subpath: mount
                        .subpath
                        .clone()
                        .ok_or("Daytona volume subpath is missing")?,
                    read_only: false,
                })
            })
            .collect::<Result<Vec<_>, &str>>()?;
        let managed = body
            .labels
            .get("everruns.managed")
            .is_some_and(|label| label == "true");
        Ok(Self {
            name: body.name.as_deref().map(sandbox_name),
            image,
            persistent: true,
            create_timeout_seconds: 120,
            wait_seconds: 0,
            cpu: tier.map(|t| t.0),
            cores_max: tier.map(|t| t.0),
            memory_mib: tier.map(|t| t.1),
            memory_max_mib: tier.map(|t| t.1),
            disk_mib: tier.map(|t| t.2),
            disk_max_mib: tier.map(|t| t.2),
            labels: body.labels.into_iter().collect(),
            env: body.env.into_iter().collect(),
            lifecycle_policy: LifecyclePolicy {
                idle_expiry_seconds: body
                    .auto_stop_interval
                    .and_then(|value| u64::try_from(value).ok())
                    .unwrap_or(5)
                    .saturating_mul(60),
                on_idle_timeout: "stop",
                wake_on_request: !managed,
                timeout_seconds: body
                    .ttl_minutes
                    .and_then(|minutes| u64::try_from(minutes).ok())
                    .filter(|minutes| *minutes > 0)
                    .map(|minutes| minutes.saturating_mul(60)),
                on_timeout: body
                    .ttl_minutes
                    .filter(|minutes| *minutes > 0)
                    .map(|_| "delete"),
            },
            network_policy: network_policy(
                body.network_block_all,
                body.domain_allow_list.as_deref(),
                body.network_allow_list.as_deref(),
            ),
            volumes,
            desktop,
            idempotency_key: None,
        })
    }
}

// v2 requires default-deny for either kind of allowlist; never translate a
// v0 restricted rule to an open v2 policy.
pub(super) fn network_policy(
    block_all: Option<bool>,
    domains: Option<&str>,
    cidrs: Option<&str>,
) -> Option<NetworkPolicy> {
    let split = |value: Option<&str>| -> Vec<String> {
        value
            .into_iter()
            .flat_map(|v| v.split(','))
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned)
            .collect()
    };
    let allow_domains = split(domains);
    let allow_cidrs = split(cidrs);
    (block_all == Some(true) || !allow_domains.is_empty() || !allow_cidrs.is_empty()).then_some(
        NetworkPolicy {
            block_all: true,
            allow_domains: (!allow_domains.is_empty()).then_some(allow_domains),
            allow_cidrs,
            passthrough_domains: Vec::new(),
            outbound_proxy: None,
        },
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LogPage {
    pub frames: Vec<LogFrame>,
    pub next_cursor: Option<String>,
    pub eof: bool,
    pub truncated_head: bool,
}

#[derive(Deserialize)]
pub(super) struct LogFrame {
    pub cursor: String,
    pub channel: String,
    pub data: String,
}

#[derive(Deserialize)]
struct PolicyStatus {
    desired_revision: i64,
    applied_revision: Option<i64>,
    desired: Option<NetworkPolicy>,
    applied: Option<NetworkPolicy>,
    status: Option<String>,
    error: Option<String>,
}

pub(super) struct Client {
    http: reqwest::Client,
    api: Url,
    key: String,
}

impl Client {
    pub fn new(key: String) -> Result<Self, String> {
        Self::with_api(key, API_BASE)
    }

    pub(super) fn with_api(key: String, api: &str) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|error| format!("Failed to construct Daytona v2 client: {error}"))?;
        Ok(Self {
            http,
            api: Url::parse(api).map_err(|_| "Invalid Daytona v2 API URL".to_string())?,
            key,
        })
    }

    async fn request<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<Value>,
    ) -> Result<T, String> {
        let url = self
            .api
            .join(path)
            .map_err(|_| "Invalid Daytona v2 request path".to_string())?;
        let mut request = self
            .http
            .request(method, url)
            .bearer_auth(&self.key)
            .query(query);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .await
            .map_err(|error| format!("Failed to reach Daytona v2 API: {}", error.without_url()))?;
        let status = response.status();
        if !status.is_success() {
            // Response data may include request credentials. Return status, not
            // raw error body, and never treat 401/403/5xx as a missing resource.
            #[derive(Deserialize)]
            struct ApiError {
                code: Option<String>,
            }
            let code = response
                .json::<ApiError>()
                .await
                .ok()
                .and_then(|body| body.code)
                .filter(|code| {
                    code.len() <= 80
                        && code
                            .bytes()
                            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                });
            return Err(match code {
                Some(code) => format!("Daytona v2 API error ({status}): {code}"),
                None => format!("Daytona v2 API error ({status})"),
            });
        }
        if status == reqwest::StatusCode::NO_CONTENT {
            return serde_json::from_value(Value::Null)
                .map_err(|_| "Unexpected empty Daytona v2 response".to_string());
        }
        response
            .json()
            .await
            .map_err(|_| "Invalid Daytona v2 response".to_string())
    }

    pub async fn raw(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, String> {
        if !path.starts_with('/')
            || path
                .split('/')
                .skip(1)
                .any(|part| part.is_empty() || !valid_id_suffix(part))
        {
            return Err("Invalid Daytona v2 management path".to_string());
        }
        self.request(method, path, &[], body).await
    }

    pub async fn create(&self, body: &CreateSandbox) -> Result<Sandbox, String> {
        self.request(
            Method::POST,
            "/sandboxes",
            &[],
            Some(serde_json::to_value(body).map_err(|_| "Invalid Daytona v2 create request")?),
        )
        .await
    }

    pub async fn sandbox(&self, id: &str) -> Result<Sandbox, String> {
        if !is_sandbox_id(id) {
            return Err("Invalid Daytona v2 sandbox identifier".to_string());
        }
        let sandbox: Sandbox = self
            .request(Method::GET, &format!("/sandboxes/{id}"), &[], None)
            .await?;
        if sandbox.id != id {
            return Err("Daytona returned a different sandbox identifier".to_string());
        }
        Ok(sandbox)
    }

    pub async fn search_sandboxes(&self, labels: &str) -> Result<Vec<Sandbox>, String> {
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        for _ in 0..MAX_PAGES {
            let mut query = vec![("limit", "200"), ("labels", labels)];
            if let Some(ref cursor) = cursor {
                query.push(("cursor", cursor));
            }
            let page: SandboxPage = self
                .request(Method::GET, "/sandboxes/search", &query, None)
                .await?;
            items.extend(page.sandboxes);
            match page.next_cursor {
                Some(next) if !next.is_empty() && seen.insert(next.clone()) => cursor = Some(next),
                Some(_) => return Err("Invalid Daytona v2 sandbox search cursor".to_string()),
                None => return Ok(items),
            }
        }
        Err("Daytona v2 sandbox search exceeded its page limit".to_string())
    }

    pub async fn build_sandbox_by_name(&self, name: &str) -> Result<Sandbox, String> {
        let build_id = name
            .strip_prefix("everruns-builder-")
            .or_else(|| name.strip_prefix("everruns-verify-"))
            .filter(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or("Invalid Daytona build sandbox name")?;
        let label = format!("sbxbuild_{build_id}");
        let filter = serde_json::json!({"everruns.build_id":label}).to_string();
        let query = vec![
            ("name_prefix", name),
            ("labels", filter.as_str()),
            ("limit", "200"),
        ];
        let page: SandboxPage = self
            .request(Method::GET, "/sandboxes/search", &query, None)
            .await?;
        let mut matches = page.sandboxes.into_iter().filter(|item| {
            item.name == name
                && item
                    .labels
                    .as_ref()
                    .and_then(|labels| labels.get("everruns.build_id"))
                    .is_some_and(|value| value == &label)
                && is_sandbox_id(&item.id)
        });
        let item = matches
            .next()
            .ok_or("Daytona v2 API error (404 Not Found): builder not found")?;
        if matches.next().is_some() || page.next_cursor.is_some() {
            return Err("Ambiguous Daytona v2 build sandbox name".to_string());
        }
        self.sandbox(&item.id).await
    }

    pub async fn list_images(&self) -> Result<Vec<SnapshotInfo>, String> {
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        let mut images = Vec::new();
        for _ in 0..MAX_PAGES {
            let mut query = vec![("limit", "200")];
            if let Some(ref cursor) = cursor {
                query.push(("cursor", cursor));
            }
            let page: ImagePage = self
                .request(Method::GET, "/images/search", &query, None)
                .await?;
            images.extend(
                page.images
                    .into_iter()
                    .filter(|image| image.class == "linux" && !image.deprecated && !image.anonymous)
                    .map(Image::info),
            );
            match page.next_cursor {
                Some(next) if !next.is_empty() && seen.insert(next.clone()) => cursor = Some(next),
                Some(_) => return Err("Invalid Daytona v2 image search cursor".to_string()),
                None => return Ok(images),
            }
        }
        Err("Daytona v2 image search exceeded its page limit".to_string())
    }

    pub async fn image(&self, id_or_name: &str) -> Result<SnapshotInfo, String> {
        if id_or_name.is_empty()
            || matches!(id_or_name, "." | "..")
            || !id_or_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        {
            return Err("Invalid Daytona v2 image identifier".to_string());
        }
        let image: Image = self
            .request(Method::GET, &format!("/images/{id_or_name}"), &[], None)
            .await?;
        Ok(image.info())
    }

    pub async fn capture_image(&self, id: &str, name: &str) -> Result<(), String> {
        if !is_sandbox_id(id) {
            return Err("Invalid Daytona v2 sandbox ID".to_string());
        }
        let _: Value = self
            .request(
                Method::POST,
                &format!("/sandboxes/{id}/images"),
                &[],
                Some(serde_json::json!({"name":name})),
            )
            .await?;
        Ok(())
    }

    pub async fn delete_image(&self, id: &str) -> Result<(), String> {
        if !id.strip_prefix("img_").is_some_and(valid_id_suffix) {
            return Err("Invalid Daytona v2 image ID".to_string());
        }
        let _: Value = self
            .request(Method::DELETE, &format!("/images/{id}"), &[], None)
            .await?;
        Ok(())
    }

    pub async fn fork(&self, id: &str, name: &str) -> Result<Sandbox, String> {
        if !is_sandbox_id(id) {
            return Err("Invalid Daytona v2 sandbox ID".to_string());
        }
        #[derive(Deserialize)]
        struct ResultRecord {
            id: String,
        }
        let outcome: ResultRecord = self
            .request(
                Method::POST,
                &format!("/sandboxes/{id}/fork"),
                &[],
                Some(serde_json::json!({"name":sandbox_name(name),"memory":true})),
            )
            .await?;
        self.sandbox(&outcome.id).await
    }

    pub async fn replace_labels(
        &self,
        id: &str,
        labels: std::collections::HashMap<String, String>,
    ) -> Result<(), String> {
        if !is_sandbox_id(id) {
            return Err("Invalid Daytona v2 sandbox ID".to_string());
        }
        let _: Value = self
            .request(
                Method::PUT,
                &format!("/sandboxes/{id}/labels"),
                &[],
                Some(serde_json::json!({"labels":labels})),
            )
            .await?;
        Ok(())
    }

    async fn read_network_policy(&self, id: &str) -> Result<(String, PolicyStatus), String> {
        let url = self
            .api
            .join(&format!("/sandboxes/{id}/network-policy"))
            .map_err(|_| "Invalid Daytona network policy URL")?;
        let response = self
            .http
            .get(url)
            .bearer_auth(&self.key)
            .send()
            .await
            .map_err(|e| format!("Daytona network policy request failed: {}", e.without_url()))?;
        if !response.status().is_success() {
            return Err(format!("Daytona v2 API error ({})", response.status()));
        }
        let etag = response
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .ok_or("Daytona v2 network policy has no ETag")?
            .to_owned();
        let policy = response
            .json()
            .await
            .map_err(|_| "Invalid Daytona v2 network policy")?;
        Ok((etag, policy))
    }

    /// Accepting a conditional write is not proof the restriction is active.
    /// Wait for the same desired revision to be applied before running tools.
    pub async fn apply_network_policy(
        &self,
        id: &str,
        policy: &NetworkPolicy,
    ) -> Result<(), String> {
        if !is_sandbox_id(id) {
            return Err("Invalid Daytona v2 sandbox identifier".to_string());
        }
        let (etag, existing) = self.read_network_policy(id).await?;
        let revision = if existing.desired.as_ref() == Some(policy) {
            existing.desired_revision
        } else {
            let url = self
                .api
                .join(&format!("/sandboxes/{id}/network-policy"))
                .map_err(|_| "Invalid Daytona network policy URL")?;
            let response = self
                .http
                .put(url)
                .bearer_auth(&self.key)
                .header(reqwest::header::IF_MATCH, etag)
                .json(policy)
                .send()
                .await
                .map_err(|e| {
                    format!("Daytona network policy update failed: {}", e.without_url())
                })?;
            if !response.status().is_success() {
                return Err(format!("Daytona v2 API error ({})", response.status()));
            }
            let updated: PolicyStatus = response
                .json()
                .await
                .map_err(|_| "Invalid Daytona v2 network policy response")?;
            updated.desired_revision
        };
        let mut waiting_for = String::new();
        for _ in 0..30 {
            let (_, actual) = self.read_network_policy(id).await?;
            if actual.desired_revision != revision || actual.desired.as_ref() != Some(policy) {
                return Err("Daytona v2 network policy changed before application".to_string());
            }
            if actual.applied_revision == Some(revision)
                && actual.applied.as_ref() == Some(policy)
                && actual.status.as_deref() == Some("applied")
            {
                return Ok(());
            }
            let detail = actual
                .error
                .unwrap_or_else(|| "no reason given".to_string());
            if actual.status.as_deref() == Some("failed") {
                return Err(format!(
                    "Daytona v2 failed to enforce the requested network policy: {detail}"
                ));
            }
            // A pending policy names what it waits for in `error`, for example
            // "waiting for a live runner" while a new sandbox boots.
            waiting_for = detail;
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        Err(format!(
            "Daytona v2 network policy did not become active: {waiting_for}"
        ))
    }

    pub async fn set_autostop(&self, id: &str, minutes: u64) -> Result<(), String> {
        if !is_sandbox_id(id) {
            return Err("Invalid Daytona v2 sandbox identifier".to_string());
        }
        let _: Value = self
            .request(
                Method::PATCH,
                &format!("/sandboxes/{id}/lifecycle-policy"),
                &[],
                Some(serde_json::json!({
                    "idle_expiry_seconds": minutes.saturating_mul(60),
                    "on_idle_timeout": "stop",
                    "wake_on_request": false
                })),
            )
            .await?;
        Ok(())
    }

    pub async fn volume_by_name(&self, name: &str) -> Result<Volume, String> {
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        let mut matching = None;
        for _ in 0..MAX_PAGES {
            let mut query = vec![("limit", "200"), ("name", name)];
            if let Some(ref cursor) = cursor {
                query.push(("cursor", cursor));
            }
            let page: VolumePage = self
                .request(Method::GET, "/volumes/search", &query, None)
                .await?;
            for item in page.volumes {
                if item.name == name && matching.replace(item.id).is_some() {
                    return Err("Multiple v2 volumes match the requested name".to_string());
                }
            }
            match page.next_cursor {
                Some(next) if !next.is_empty() && seen.insert(next.clone()) => cursor = Some(next),
                Some(_) => return Err("Invalid Daytona v2 volume search cursor".to_string()),
                None => {
                    return self
                        .volume(
                            &matching
                                .ok_or("Daytona v2 API error (404 Not Found): volume not found")?,
                        )
                        .await;
                }
            }
        }
        Err("Daytona v2 volume search exceeded its page limit".to_string())
    }

    pub async fn volume(&self, id: &str) -> Result<Volume, String> {
        if !is_volume_id(id) {
            return Err("Invalid Daytona v2 volume identifier".to_string());
        }
        let volume: Volume = self
            .request(Method::GET, &format!("/volumes/{id}"), &[], None)
            .await?;
        if volume.id != id {
            return Err("Daytona returned a different volume identifier".to_string());
        }
        Ok(volume)
    }

    /// Find the imported bucket by the exact immutable v0 ID, not by name.
    /// Do not trust the first page or a duplicate import. Verify the selected
    /// full record again, and require a ready bucket (read-only seed support).
    pub async fn imported_volume(&self, legacy_id: &str) -> Result<Volume, String> {
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        let mut matching = None;
        for _ in 0..MAX_PAGES {
            let mut query = vec![("limit", "200"), ("imported", "true")];
            if let Some(ref cursor) = cursor {
                query.push(("cursor", cursor));
            }
            let page: VolumePage = self
                .request(Method::GET, "/volumes/search", &query, None)
                .await?;
            for item in page.volumes {
                if item.matches_legacy(legacy_id) && matching.replace(item.id).is_some() {
                    return Err("Multiple v2 volumes match the same legacy volume".to_string());
                }
            }
            match page.next_cursor {
                Some(next) if !next.is_empty() && seen.insert(next.clone()) => cursor = Some(next),
                Some(_) => return Err("Invalid Daytona v2 volume search cursor".to_string()),
                None => {
                    let id = matching.ok_or("No imported v2 volume matches the legacy volume")?;
                    let volume = self.volume(&id).await?;
                    if !volume.matches_legacy(legacy_id)
                        || volume.kind != "bucket"
                        || volume.status != "ready"
                    {
                        return Err(
                            "Imported Daytona v2 volume is not an exact ready bucket".to_string()
                        );
                    }
                    return Ok(volume);
                }
            }
        }
        Err("Daytona v2 volume search exceeded its page limit".to_string())
    }

    /// Import a standalone archived v0 container without forcing a second
    /// copy. Validate ownership against the exact original inventory and the
    /// new sandbox's provenance before returning it to the caller.
    pub async fn import_archived(
        &self,
        legacy_id: &str,
        required_labels: &BTreeMap<String, String>,
        verified_import: Option<&str>,
    ) -> Result<Option<Sandbox>, String> {
        if !valid_id_suffix(legacy_id) {
            return Err("Invalid Daytona legacy sandbox ID".to_string());
        }
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        for _ in 0..MAX_PAGES {
            let mut query = vec![("limit", "200")];
            if let Some(ref cursor) = cursor {
                query.push(("cursor", cursor));
            }
            let page: LegacySandboxPage = self
                .request(Method::GET, "/migration/v0/sandboxes", &query, None)
                .await?;
            if let Some(old) = page
                .sandboxes
                .into_iter()
                .find(|record| record.v0_id == legacy_id)
            {
                if old.class != "container" || old.status != "archived" || !old.importable {
                    return Ok(None);
                }
                if required_labels.is_empty()
                    || !required_labels.iter().all(|(key, value)| {
                        old.labels.as_ref().and_then(|labels| labels.get(key)) == Some(value)
                    })
                {
                    return Err(
                        "Legacy Daytona sandbox does not have the expected ownership labels"
                            .to_string(),
                    );
                }
                let imported: ImportResult = self
                    .request(
                        Method::POST,
                        &format!("/migration/v0/sandboxes/{legacy_id}/import"),
                        &[],
                        Some(serde_json::json!({"force":false})),
                    )
                    .await?;
                if (imported.existing && verified_import != Some(imported.sandbox_id.as_str()))
                    || !imported.warnings.is_empty()
                    || !imported.secret_env_vars.is_empty()
                {
                    return Err("Daytona v0 import did not preserve all sandbox settings; manual recovery is required".to_string());
                }
                let sandbox = self.sandbox(&imported.sandbox_id).await?;
                if !sandbox
                    .imported_from
                    .as_ref()
                    .is_some_and(|source| source.platform == "v0" && source.id == legacy_id)
                    || !required_labels.iter().all(|(key, value)| {
                        sandbox.labels.as_ref().and_then(|labels| labels.get(key)) == Some(value)
                    })
                {
                    return Err(
                        "Imported Daytona sandbox does not match the original ownership/provenance"
                            .to_string(),
                    );
                }
                return Ok(Some(sandbox));
            }
            match page.next_cursor {
                Some(next) if !next.is_empty() && seen.insert(next.clone()) => cursor = Some(next),
                Some(_) => return Err("Invalid Daytona v2 migration inventory cursor".to_string()),
                None => return Ok(None),
            }
        }
        Err("Daytona v2 migration inventory exceeded its page limit".to_string())
    }

    pub async fn create_bucket(&self, name: &str) -> Result<Volume, String> {
        self.request(
            Method::POST,
            "/volumes",
            &[],
            Some(serde_json::json!({"name": name, "type": "bucket"})),
        )
        .await
    }

    pub async fn action(&self, id: &str, action: SandboxAction) -> Result<(), String> {
        if !is_sandbox_id(id) {
            return Err("Invalid Daytona v2 sandbox identifier".to_string());
        }
        let (method, suffix) = match action {
            SandboxAction::Start => (Method::POST, "/start"),
            SandboxAction::Stop => (Method::POST, "/stop"),
            SandboxAction::Delete => (Method::DELETE, ""),
        };
        let _: Value = self
            .request(method, &format!("/sandboxes/{id}{suffix}"), &[], None)
            .await?;
        Ok(())
    }
}

pub(super) enum SandboxAction {
    Start,
    Stop,
    Delete,
}

/// Only the authenticated management response can supply the toolbox URL.
/// Restrict it to HTTPS Daytona-hosted proxy endpoints. No redirects, embedded
/// userinfo, query strings, ports, or arbitrary URLs from stored state.
pub(super) fn toolbox_url(base: &str, id: &str) -> Result<Url, String> {
    let mut url = Url::parse(base).map_err(|_| "Invalid Daytona toolbox URL")?;
    let host = url.host_str().ok_or("Missing Daytona toolbox host")?;
    if !is_sandbox_id(id)
        || url.scheme() != "https"
        || !(host.starts_with("proxy.")
            && (host.ends_with(".daytona.com") || host.ends_with(".daytona.app")))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path().trim_end_matches('/') != "/toolbox"
    {
        return Err("Untrusted Daytona v2 toolbox URL".to_string());
    }
    url.path_segments_mut()
        .map_err(|_| "Invalid Daytona toolbox URL")?
        .pop_if_empty()
        .push(id);
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn routing_and_toolbox_boundary() {
        assert!(is_sandbox_id("sbx_A123"));
        assert!(!is_sandbox_id("sbx_../x"));
        assert!(!is_sandbox_id("abc-def"));
        assert_eq!(state("running"), "started");
        assert_eq!(state("assigned"), "starting");
        assert_eq!(state("new-state"), "new-state");
        let url = toolbox_url("https://proxy.iad-2.us-east.daytona.app/toolbox", "sbx_A1").unwrap();
        assert_eq!(
            url.as_str(),
            "https://proxy.iad-2.us-east.daytona.app/toolbox/sbx_A1"
        );
        for base in [
            "http://proxy.daytona.com/toolbox",
            "https://daytona.com.evil.test/toolbox",
            "https://evil.test@proxy.daytona.com/toolbox",
            "https://proxy.daytona.com/toolbox?x=1",
            "https://proxy.daytona.com:8443/toolbox",
            "https://proxy.daytona.com/other",
        ] {
            assert!(toolbox_url(base, "sbx_A1").is_err(), "{base}");
        }
    }

    #[test]
    fn sandbox_names_fit_the_v2_rules() {
        for (title, expected) in [
            (
                "Session Sandbox session_01a2-x7k2",
                "Session-Sandbox-session_01a2-x7k2",
            ),
            (
                "everruns-builder-0123456789abcdef",
                "everruns-builder-0123456789abcdef",
            ),
            ("Café / API (v1.2)-ab12", "Caf-API-v1.2--ab12"),
            (".hidden-ab12", "hidden-ab12"),
            ("build-tools-ab12", "everruns-build-tools-ab12"),
            ("sbx_mine-ab12", "everruns-sbx_mine-ab12"),
            ("日本", "everruns"),
            ("", "everruns"),
        ] {
            assert_eq!(sandbox_name(title), expected, "{title}");
        }
        let long = sandbox_name(&format!("{}-uniq", "a b".repeat(100)));
        assert_eq!(long.len(), MAX_NAME_LEN);
        assert!(long.ends_with("-uniq"));
    }

    #[test]
    fn a_create_request_never_carries_a_name_v2_rejects() {
        let body = super::super::api::management::types::CreateSandbox {
            name: Some("Session Sandbox session_01a2-x7k2".to_string()),
            ..Default::default()
        };
        let request = CreateSandbox::from_legacy_request(body).unwrap();
        assert_eq!(
            request.name.as_deref(),
            Some("Session-Sandbox-session_01a2-x7k2")
        );
    }

    #[tokio::test]
    async fn a_fork_never_carries_a_name_v2_rejects() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/sandboxes/sbx_src/fork"))
            .and(wiremock::matchers::body_json(
                json!({"name":"Session-Sandbox-x7k2","memory":true}),
            ))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({"code":"REACHED"})))
            .expect(1)
            .mount(&server)
            .await;
        let client = Client::with_api("key".to_string(), &server.uri()).unwrap();
        let error = client
            .fork("sbx_src", "Session Sandbox x7k2")
            .await
            .unwrap_err();
        assert!(error.contains("REACHED"), "{error}");
    }

    #[test]
    fn network_policy_never_widens_allowlist() {
        let policy = network_policy(
            Some(false),
            Some("github.com,example.com"),
            Some("10.0.0.0/8"),
        )
        .unwrap();
        assert!(policy.block_all);
        assert_eq!(
            policy.allow_domains.as_deref(),
            Some(["github.com".to_string(), "example.com".to_string()].as_slice())
        );
        assert_eq!(policy.allow_cidrs, ["10.0.0.0/8"]);
        assert!(network_policy(None, None, None).is_none());
    }

    // Daytona fills `error` with what a pending policy is waiting for, such as
    // "waiting for a live runner", and clears it once applied (seen live).
    #[tokio::test]
    async fn a_pending_network_policy_is_not_a_failure() {
        let policy = network_policy(None, Some("github.com"), None).unwrap();
        let reply = |status: &str, applied: bool, error: Option<&str>| {
            ResponseTemplate::new(200)
                .insert_header("etag", "\"np-1\"")
                .set_body_json(json!({
                    "desired": policy, "desired_revision": 1,
                    "applied": applied.then_some(&policy),
                    "applied_revision": applied.then_some(1),
                    "status": status, "error": error,
                }))
        };
        let route = || Mock::given(method("GET")).and(path("/sandboxes/sbx_A1/network-policy"));

        let server = MockServer::start().await;
        let client = Client::with_api("key".into(), &server.uri()).unwrap();
        route()
            .respond_with(reply("pending", false, Some("waiting for a live runner")))
            .up_to_n_times(2)
            .mount(&server)
            .await;
        route()
            .respond_with(reply("applied", true, None))
            .mount(&server)
            .await;
        client
            .apply_network_policy("sbx_A1", &policy)
            .await
            .unwrap();

        let server = MockServer::start().await;
        let client = Client::with_api("key".into(), &server.uri()).unwrap();
        route()
            .respond_with(reply("failed", false, Some("runner refused the rules")))
            .mount(&server)
            .await;
        let error = client
            .apply_network_policy("sbx_A1", &policy)
            .await
            .unwrap_err();
        assert!(error.contains("runner refused the rules"), "{error}");
    }

    #[tokio::test]
    async fn an_imported_sandbox_is_not_accepted_without_warning_free_receipt() {
        let server = MockServer::start().await;
        let client = Client::with_api("key".to_string(), &server.uri()).unwrap();
        let labels = BTreeMap::from([(
            "everruns.session_id".to_string(),
            "session_owned".to_string(),
        )]);
        Mock::given(method("GET")).and(path("/migration/v0/sandboxes"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"sandboxes":[{"v0_id":"old","class":"container","status":"archived","importable":true,"labels":labels}],"next_cursor":null}))).expect(1).mount(&server).await;
        Mock::given(method("POST")).and(path("/migration/v0/sandboxes/old/import"))
            .respond_with(ResponseTemplate::new(202).set_body_json(json!({"sandbox_id":"sbx_prior","existing":true,"warnings":[],"secret_env_vars":[]}))).expect(1).mount(&server).await;
        assert!(client.import_archived("old", &labels, None).await.is_err());
    }

    #[tokio::test]
    async fn imported_volume_uses_exact_source_not_name_across_pages() {
        let server = MockServer::start().await;
        let client = Client::with_api("key".into(), &server.uri()).unwrap();
        let other = json!({"id":"vol_other","name":"same-name","type":"bucket","status":"ready","imported_from":{"platform":"v0","id":"other"}});
        let correct = json!({"id":"vol_correct","name":"renamed","type":"bucket","status":"ready","imported_from":{"platform":"v0","id":"legacy"}});
        Mock::given(method("GET"))
            .and(path("/volumes/search"))
            .and(header("authorization", "Bearer key"))
            .and(query_param("imported", "true"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"volumes":[other],"next_cursor":"p2"})),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/volumes/search"))
            .and(query_param("cursor", "p2"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"volumes":[correct],"next_cursor":null})),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/volumes/vol_correct"))
            .respond_with(ResponseTemplate::new(200).set_body_json(correct))
            .expect(1)
            .mount(&server)
            .await;
        assert_eq!(
            client.imported_volume("legacy").await.unwrap().info().id,
            "vol_correct"
        );
    }
}
