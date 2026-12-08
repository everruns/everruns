//! `fsd`, the file service (session files redesign, 2026-12-07): one way
//! into a session's durable files for clients outside the executor, first
//! of all the `fsdmount` folder a sandbox mounts at `/workspace`.
//!
//! Decisions:
//! - The shard stays the authority on names, versions and quotas; fsd is
//!   stateless. It reads the session's list with one [`FsOp::Tree`] and
//!   commits with one [`FsOp::Commit`], through the gateway like every
//!   other session command.
//! - Contents go straight between fsd and the object store. A write over
//!   [`INLINE_MAX`] is stored as a blob under the session's org first, so
//!   the commit carries only its hash; a read of a blob comes from the store,
//!   never through a shard node.
//! - Bytes held at once are capped ([`BYTES_IN_FLIGHT`], one permit per
//!   KiB) the same way the sandbox push is: however many mounts write at
//!   once, fsd's memory for contents stays under it.
//! - A sandbox authenticates with a short-lived token naming one session
//!   ([`mint`], [`verify`]): HMAC-SHA256 under a key derived from the data
//!   plane's link token, which executors (who mint) and fsd (which checks)
//!   both hold. An install without a link token is open anyway; its key is
//!   then fixed, and the token still keeps a mount to its own session.
//! - Writes are whole files, as a mount flushes them on close or fsync.
//!   `If-Match: <version>` makes one a compare-and-set against the entry's
//!   version.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use everruns_contracts::typed_id::SessionId;
use hmac::{KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api_files::{FsOp, FsResult};
use crate::files::{Change, Content, FILE_MAX, INLINE_MAX};
use crate::gateway::Gateway;
use crate::store::Store;

type ApiError = (StatusCode, String);
type HmacSha256 = hmac::Hmac<sha2::Sha256>;

/// Content bytes one fsd holds at once, reads and writes together.
pub const BYTES_IN_FLIGHT: usize = 512 * 1024 * 1024;
const PERMIT_BYTES: usize = 1024;

/// How long a sandbox's token lasts; the provider mints a new one on every
/// start and resume, the way the egress proxy credential is rotated.
pub const TOKEN_TTL: Duration = Duration::from_secs(12 * 3600);

/// The file service: a gateway to the shards and the object store.
pub struct Fsd {
    gateway: Arc<Gateway>,
    store: Store,
    key: Vec<u8>,
    in_flight: tokio::sync::Semaphore,
}

impl Fsd {
    pub fn new(gateway: Arc<Gateway>, store: Store) -> Arc<Self> {
        Self::with_key(gateway, store, signing_key())
    }

    pub fn with_key(gateway: Arc<Gateway>, store: Store, key: Vec<u8>) -> Arc<Self> {
        Arc::new(Self {
            gateway,
            store,
            key,
            in_flight: tokio::sync::Semaphore::new(BYTES_IN_FLIGHT / PERMIT_BYTES),
        })
    }

    /// The mount protocol, under `/v1/fsd`.
    pub fn router(self: &Arc<Self>) -> Router {
        Router::new()
            .route("/v1/fsd/tree", get(tree))
            .route("/v1/fsd/file/{*path}", get(read).put(write).delete(remove))
            .route("/v1/fsd/mkdir/{*path}", post(mkdir))
            .route("/v1/fsd/rename", post(rename))
            .route("/v1/fsd/fsdmount/{arch}", get(binary))
            .layer(DefaultBodyLimit::max(FILE_MAX as usize + 1))
            .with_state(self.clone())
    }

    async fn call(&self, session: SessionId, op: FsOp) -> Result<Value, ApiError> {
        let body = serde_json::to_value(&op)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let value = self.gateway.session_command(session, "fs", &body).await?;
        match serde_json::from_value::<FsResult>(value) {
            Ok(FsResult::Done { value }) => Ok(value),
            Ok(FsResult::Failed { status, message }) => Err((
                StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST),
                message,
            )),
            Err(error) => Err((StatusCode::BAD_GATEWAY, error.to_string())),
        }
    }

    async fn permits(&self, bytes: usize) -> Result<tokio::sync::SemaphorePermit<'_>, ApiError> {
        let total = BYTES_IN_FLIGHT / PERMIT_BYTES;
        let wanted = bytes.div_ceil(PERMIT_BYTES).clamp(1, total) as u32;
        self.in_flight
            .acquire_many(wanted)
            .await
            .map_err(|e| (StatusCode::SERVICE_UNAVAILABLE, e.to_string()))
    }
}

/// The key tokens are signed with: derived from the data plane's link
/// token (`AGENTD_DP_TOKEN`), which executors and fsd share.
pub fn signing_key() -> Vec<u8> {
    key_from(crate::node_control::link_token().as_deref())
}

fn key_from(link_token: Option<&str>) -> Vec<u8> {
    let mut mac = hmac(link_token.unwrap_or("agentd-open-install").as_bytes());
    mac.update(b"fsd token v1");
    mac.finalize().into_bytes().to_vec()
}

#[allow(clippy::expect_used)] // HMAC takes a key of any length: never fails
fn hmac(key: &[u8]) -> HmacSha256 {
    <HmacSha256 as KeyInit>::new_from_slice(key).expect("HMAC takes a key of any length")
}

/// What a token grants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub session: SessionId,
    /// The sandbox the token was minted for (for logs and revocation).
    pub sandbox: String,
    /// Expiry, Unix milliseconds.
    pub exp_ms: i64,
}

/// A token for `sandbox` to reach `session`'s files until `ttl` from now.
pub fn mint(key: &[u8], session: SessionId, sandbox: &str, ttl: Duration) -> String {
    let grant = Grant {
        session,
        sandbox: sandbox.to_owned(),
        exp_ms: crate::node::now_ms() + ttl.as_millis() as i64,
    };
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let body = b64.encode(serde_json::to_vec(&grant).unwrap_or_default());
    let mut mac = hmac(key);
    mac.update(body.as_bytes());
    format!("fsd1.{body}.{}", b64.encode(mac.finalize().into_bytes()))
}

/// The grant `token` carries, if it is ours and not expired.
pub fn verify(key: &[u8], token: &str, now_ms: i64) -> Option<Grant> {
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let rest = token.strip_prefix("fsd1.")?;
    let (body, sig) = rest.split_once('.')?;
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(key).ok()?;
    mac.update(body.as_bytes());
    mac.verify_slice(&b64.decode(sig).ok()?).ok()?;
    let grant: Grant = serde_json::from_slice(&b64.decode(body).ok()?).ok()?;
    (grant.exp_ms > now_ms).then_some(grant)
}

fn grant(fsd: &Fsd, headers: &HeaderMap) -> Result<Grant, ApiError> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or((StatusCode::UNAUTHORIZED, "missing token".into()))?;
    verify(&fsd.key, token, crate::node::now_ms())
        .ok_or((StatusCode::UNAUTHORIZED, "invalid or expired token".into()))
}

/// A canonical session path from a route's `{*path}`.
fn path_of(raw: &str) -> Result<String, ApiError> {
    let path = format!("/{}", raw.trim_matches('/'));
    if path == "/"
        || path.split('/').any(|p| p == "." || p == "..")
        || path.contains("//")
        || path == "/_"
        || path.starts_with("/_/")
    {
        return Err((StatusCode::BAD_REQUEST, format!("not a file path: {raw}")));
    }
    Ok(path)
}

/// Where fsd finds the `fsdmount` binaries it hands to sandboxes, one file
/// per architecture (`fsdmount-x86_64`, `fsdmount-aarch64`).
pub const FSDMOUNT_DIR_ENV: &str = "AGENTD_FSDMOUNT_DIR";
const FSDMOUNT_DIR_DEFAULT: &str = "/app/fsdmount";

/// `GET /v1/fsd/fsdmount/{arch}`: the mount client for a sandbox to install.
/// Public, like any release download: the binary holds no secret.
async fn binary(Path(arch): Path<String>) -> Result<Response, ApiError> {
    if !matches!(arch.as_str(), "x86_64" | "aarch64") {
        return Err((StatusCode::NOT_FOUND, format!("no fsdmount for {arch}")));
    }
    let dir = std::env::var(FSDMOUNT_DIR_ENV).unwrap_or_else(|_| FSDMOUNT_DIR_DEFAULT.into());
    let path = std::path::Path::new(&dir).join(format!("fsdmount-{arch}"));
    let file = tokio::fs::File::open(&path)
        .await
        .map_err(|_| (StatusCode::NOT_FOUND, format!("no fsdmount for {arch}")))?;
    let body = axum::body::Body::from_stream(tokio_util::io::ReaderStream::new(file));
    Ok(([(header::CONTENT_TYPE, "application/octet-stream")], body).into_response())
}

/// `GET /v1/fsd/tree`: every entry, without contents.
async fn tree(State(fsd): State<Arc<Fsd>>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let grant = grant(&fsd, &headers)?;
    let mut tree = fsd.call(grant.session, FsOp::Tree).await?;
    if let Some(obj) = tree.as_object_mut() {
        // The org is fsd's business, not the mount's.
        obj.remove("tenant");
        if let Some(entries) = obj.get_mut("entries").and_then(Value::as_array_mut) {
            for entry in entries {
                if let Some(e) = entry.as_object_mut() {
                    e.remove("blob");
                }
            }
        }
    }
    Ok(Json(tree))
}

/// `GET /v1/fsd/file/{path}`: the file's bytes, decoded.
async fn read(
    State(fsd): State<Arc<Fsd>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let grant = grant(&fsd, &headers)?;
    let path = path_of(&raw)?;
    let tree = fsd.call(grant.session, FsOp::Tree).await?;
    let entry = tree["entries"]
        .as_array()
        .and_then(|list| list.iter().find(|e| e["path"] == path.as_str()))
        .cloned()
        .ok_or((StatusCode::NOT_FOUND, "Not found".into()))?;
    if entry["dir"] == true {
        return Err((StatusCode::BAD_REQUEST, "is a directory".into()));
    }
    let size = entry["size"].as_u64().unwrap_or(0) as usize;
    let _permit = fsd.permits(size.max(1)).await?;
    let encoding = entry["encoding"].as_str().unwrap_or("text").to_owned();
    let content = match entry["blob"].as_str() {
        Some(sha256) => {
            let owner = tree["tenant"].as_str();
            let bytes = fsd
                .store
                .get_blob(owner, sha256)
                .await
                .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
            String::from_utf8(bytes.to_vec())
                .map_err(|_| (StatusCode::BAD_GATEWAY, "a stored file is not text".into()))?
        }
        None => {
            let raw = fsd
                .call(grant.session, FsOp::Raw { path: path.clone() })
                .await?;
            raw["content"].as_str().unwrap_or_default().to_owned()
        }
    };
    let bytes = everruns_core::SessionFile::decode_content(&content, &encoding).map_err(|_| {
        (
            StatusCode::BAD_GATEWAY,
            "a stored file is not valid base64".into(),
        )
    })?;
    let version = entry["version"].as_u64().unwrap_or(0);
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::ETAG, version.to_string()),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Deserialize, Default)]
struct WriteQuery {
    /// Only replace the entry at this version (`If-Match` works too).
    #[serde(default)]
    expected: Option<u64>,
}

/// `PUT /v1/fsd/file/{path}`: write the whole file.
async fn write(
    State(fsd): State<Arc<Fsd>>,
    Path(raw): Path<String>,
    Query(query): Query<WriteQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let grant = grant(&fsd, &headers)?;
    let path = path_of(&raw)?;
    if body.len() as u64 > FILE_MAX {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("a file holds at most {FILE_MAX} bytes"),
        ));
    }
    let expected = query.expected.or_else(|| {
        headers
            .get(header::IF_MATCH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim_matches('"').parse().ok())
    });
    let _permit = fsd.permits(body.len() * 2).await?;
    let size = body.len() as u64;
    let (content, encoding) = everruns_core::SessionFile::encode_content(&body);
    drop(body);
    let content = if content.len() <= INLINE_MAX {
        Content::Inline { data: content }
    } else {
        let tree = fsd.call(grant.session, FsOp::Tree).await?;
        let sha256 = fsd
            .store
            .put_blob(tree["tenant"].as_str(), content.into_bytes())
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
        Content::Blob { sha256 }
    };
    let change = Change::Put {
        path,
        encoding,
        content,
        size,
        readonly: false,
        if_absent: false,
        expected,
    };
    let reply = fsd
        .call(
            grant.session,
            FsOp::Commit {
                changes: vec![change],
            },
        )
        .await?;
    Ok(Json(json!({ "version": reply["version"] })))
}

#[derive(Deserialize, Default)]
struct RemoveQuery {
    #[serde(default)]
    recursive: bool,
}

/// `DELETE /v1/fsd/file/{path}`: a file, or a folder (`?recursive=true`
/// for one that is not empty).
async fn remove(
    State(fsd): State<Arc<Fsd>>,
    Path(raw): Path<String>,
    Query(query): Query<RemoveQuery>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let grant = grant(&fsd, &headers)?;
    let change = Change::Delete {
        path: path_of(&raw)?,
        recursive: query.recursive,
    };
    let reply = fsd
        .call(
            grant.session,
            FsOp::Commit {
                changes: vec![change],
            },
        )
        .await?;
    Ok(Json(json!({ "version": reply["version"] })))
}

/// `POST /v1/fsd/mkdir/{path}`: a folder and its parents.
async fn mkdir(
    State(fsd): State<Arc<Fsd>>,
    Path(raw): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let grant = grant(&fsd, &headers)?;
    let change = Change::Mkdir {
        path: path_of(&raw)?,
    };
    let reply = fsd
        .call(
            grant.session,
            FsOp::Commit {
                changes: vec![change],
            },
        )
        .await?;
    Ok(Json(json!({ "version": reply["version"] })))
}

#[derive(Deserialize)]
struct RenameBody {
    from: String,
    to: String,
}

/// `POST /v1/fsd/rename`: move a file (contents travel by reference).
async fn rename(
    State(fsd): State<Arc<Fsd>>,
    headers: HeaderMap,
    Json(body): Json<RenameBody>,
) -> Result<Json<Value>, ApiError> {
    let grant = grant(&fsd, &headers)?;
    let change = Change::Move {
        from: path_of(&body.from)?,
        to: path_of(&body.to)?,
    };
    let reply = fsd
        .call(
            grant.session,
            FsOp::Commit {
                changes: vec![change],
            },
        )
        .await?;
    Ok(Json(json!({ "version": reply["version"] })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_names_one_session_until_it_expires() {
        let key = key_from(Some("link"));
        let session = SessionId::new();
        let token = mint(&key, session, "sbx-1", Duration::from_secs(60));
        let now = crate::node::now_ms();
        let grant = verify(&key, &token, now).unwrap();
        assert_eq!(grant.session, session);
        assert_eq!(grant.sandbox, "sbx-1");
        assert!(verify(&key, &token, now + 61_000).is_none(), "expired");
        assert!(
            verify(&key_from(Some("other")), &token, now).is_none(),
            "another fleet's key"
        );
        // A grant edited to name another session fails its signature.
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let (_, rest) = token.split_once('.').unwrap();
        let (_, sig) = rest.split_once('.').unwrap();
        let forged = Grant {
            session: SessionId::new(),
            sandbox: "sbx-1".into(),
            exp_ms: grant.exp_ms,
        };
        let forged = format!(
            "fsd1.{}.{sig}",
            b64.encode(serde_json::to_vec(&forged).unwrap())
        );
        assert!(verify(&key, &forged, now).is_none());
        assert!(verify(&key, "garbage", now).is_none());
    }

    #[test]
    fn paths_stay_inside_the_workspace() {
        assert_eq!(path_of("notes/a.md").unwrap(), "/notes/a.md");
        assert_eq!(path_of("/notes/a.md/").unwrap(), "/notes/a.md");
        for bad in ["", "/", "a/../b", "./a", "_/upload/x", "_", "a//b"] {
            assert!(path_of(bad).is_err(), "{bad:?}");
        }
    }
}
