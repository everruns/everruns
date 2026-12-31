// Workspace virtual filesystem HTTP routes.
//
// Mounted on /v1/platform/workspaces/{workspace_id}/fs/*. The migration that renamed
// `session_files` to `workspace_files` (054) and the equality invariant
// `workspace.id == session.id` for default 1:1 sessions mean
// WorkspaceFileService is already keyed by workspace UUID — these handlers just
// resolve the public `wsp_<32-hex>` ID to that UUID and delegate.
//
// This is the canonical filesystem surface. The legacy
// /v1/platform/sessions/{session_id}/fs/* routes remain mounted but are delisted from
// the published OpenAPI spec (see crates/server/src/openapi/mod.rs).

use crate::api::session_files::{
    CopyFileRequest, CreateFileRequest, DeleteQuery, DeleteResponse, GetQuery, GetResponse,
    GrepRequest, MoveFileRequest, StatRequest, UpdateFileRequest, is_html_preview_path,
    sandboxed_html_response, stream_file_response, wants_raw_file,
};
use crate::auth::{AuthState, ResolvedOrg};
use crate::domains::session_files::queries::{
    USER_MEMORY_MOUNT_PATH, is_user_memory_path, is_user_memory_path_or_ancestor,
    redact_user_memory_files, user_memory_allowed_for_workspace,
};
use crate::domains::session_files::{
    CopyFileInput, CreateDirectoryInput, CreateFileInput, GrepInput, MoveFileInput,
    UpdateFileInput, WorkspaceFileService,
};
use crate::domains::workspaces::{WORKSPACE_MANAGE, WORKSPACE_VIEW};
use crate::storage::StorageBackend;
use crate::storage::WorkspaceRow;
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use everruns_contracts::error_causes::WithCauses;
use everruns_contracts::typed_id::WorkspaceId;
use everruns_core::{Caller, FileInfo, FileStat, GrepResult, Policy, SessionFile};
use futures::StreamExt;
use std::sync::Arc;
use uuid::Uuid;

use super::common::{ApiPolicyResultExt, ListResponse, impl_auth_state};

#[derive(Clone)]
pub struct AppState {
    pub file_service: Arc<WorkspaceFileService>,
    pub db: Arc<StorageBackend>,
    pub auth: AuthState,
}

impl AppState {
    pub fn new(db: Arc<StorageBackend>, auth: AuthState) -> Self {
        Self {
            file_service: Arc::new(
                WorkspaceFileService::new(db.clone()).without_session_knowledge(),
            ),
            db,
            auth,
        }
    }

    pub fn with_virtual_registry(
        mut self,
        registry: Arc<crate::domains::session_files::virtual_mount_registry::VirtualMountRegistry>,
    ) -> Self {
        self.file_service = Arc::new(
            WorkspaceFileService::new(self.db.clone())
                .with_virtual_registry(registry)
                .without_session_knowledge(),
        );
        self
    }
}

impl_auth_state!(AppState);

pub fn routes(state: AppState) -> Router {
    Router::new()
        .route(
            "/v1/platform/workspaces/{workspace_id}/fs/_/move",
            post(move_file),
        )
        .route(
            "/v1/platform/workspaces/{workspace_id}/fs/_/copy",
            post(copy_file),
        )
        .route(
            "/v1/platform/workspaces/{workspace_id}/fs/_/grep",
            post(grep_files),
        )
        .route(
            "/v1/platform/workspaces/{workspace_id}/fs/_/stat",
            post(stat_file),
        )
        .route(
            "/v1/platform/workspaces/{workspace_id}/fs/_/download/{*path}",
            get(download_path),
        )
        .route(
            "/v1/platform/workspaces/{workspace_id}/fs/_/preview/{*path}",
            get(preview_path),
        )
        .route(
            "/v1/platform/workspaces/{workspace_id}/fs",
            get(get_root).post(create_root).delete(delete_root),
        )
        .route(
            "/v1/platform/workspaces/{workspace_id}/fs/{*path}",
            get(get_path)
                .post(create_path)
                .put(update_path)
                .delete(delete_path),
        )
        .layer(DefaultBodyLimit::max(10 * 1024 * 1024))
        // Raw uploads stream to storage; the per-file and session quotas bound
        // them instead of a request body limit.
        .route(
            "/v1/platform/workspaces/{workspace_id}/fs/_/upload/{*path}",
            put(upload_path).layer(DefaultBodyLimit::disable()),
        )
        .with_state(state)
}

const WORKSPACE_PREFIX: &str = "/workspace";

fn normalize_path(path: &str) -> String {
    let path = path.trim_start_matches('/');
    if path.is_empty() {
        return "/".to_string();
    }
    let abs_path = format!("/{path}");
    if abs_path == WORKSPACE_PREFIX {
        "/".to_string()
    } else if let Some(stripped) = abs_path.strip_prefix(WORKSPACE_PREFIX) {
        if stripped.starts_with('/') {
            stripped.to_string()
        } else {
            abs_path
        }
    } else {
        abs_path
    }
}

/// Same rule as the session file commands: only `fs/_/...` is reserved.
fn is_reserved_path(path: &str) -> bool {
    crate::domains::session_files::queries::is_reserved_path(path)
}

/// A workspace the caller passed the org/policy check for, plus whether the
/// caller owns the private `/memory/user` subtree mounted into it.
///
// THREAT[TM-TENANT-013]: `WORKSPACE_VIEW`/`WORKSPACE_MANAGE` are org-wide, so
// they cannot decide access to one member's private memory. Every handler
// below checks `/memory/user` paths against `user_memory_allowed` before it
// calls the file service, so a denial is the same 403 whether or not the path
// exists, and listings drop the subtree instead of failing.
#[derive(Debug, Clone, Copy)]
struct WorkspaceAccess {
    key: Uuid,
    user_memory_allowed: bool,
}

impl WorkspaceAccess {
    /// Reads (get, stat, download, preview) of a path inside `/memory/user`.
    fn ensure_read(&self, path: &str) -> Result<(), (StatusCode, String)> {
        if !self.user_memory_allowed && is_user_memory_path(path) {
            return Err(user_memory_forbidden());
        }
        Ok(())
    }

    /// Mutations also cover ancestors: deleting or moving `/memory` would
    /// carry the private subtree with it.
    fn ensure_mutation(&self, path: &str) -> Result<(), (StatusCode, String)> {
        if !self.user_memory_allowed && is_user_memory_path_or_ancestor(path) {
            return Err(user_memory_forbidden());
        }
        Ok(())
    }

    fn redact(&self, files: Vec<FileInfo>) -> Vec<FileInfo> {
        if self.user_memory_allowed {
            files
        } else {
            redact_user_memory_files(files, |file| &file.path)
        }
    }
}

fn user_memory_forbidden() -> (StatusCode, String) {
    (
        StatusCode::FORBIDDEN,
        "User memory is private to the session owner".to_string(),
    )
}

async fn workspace_access(
    state: &AppState,
    org: &ResolvedOrg,
    row: &WorkspaceRow,
) -> Result<WorkspaceAccess, (StatusCode, String)> {
    let caller = Caller::from(org);
    let user_memory_allowed =
        user_memory_allowed_for_workspace(&state.db, org.org_id, row.id, &caller)
            .await
            .map_err(internal_error)?;
    Ok(WorkspaceAccess {
        key: row.id,
        user_memory_allowed,
    })
}

async fn resolve_workspace(
    state: &AppState,
    org: &ResolvedOrg,
    workspace_id: &str,
    policy: &Policy,
    operation: &str,
) -> Result<WorkspaceRow, (StatusCode, String)> {
    let caller = Caller::from(org);
    policy
        .evaluate_with(state.auth.permission_resolver.as_ref(), &caller)
        .map_err(anyhow::Error::from)
        .map_policy_or_internal(operation)
        .map_err(|(status, body)| {
            let err = body.0;
            (status, err.detail.unwrap_or(err.title))
        })?;
    let id: WorkspaceId = workspace_id
        .parse()
        .map_err(|_| (StatusCode::NOT_FOUND, "Workspace not found".to_string()))?;
    let row = state
        .db
        .get_workspace(org.org_id, id)
        .await
        .map_err(internal_error)?
        .ok_or((StatusCode::NOT_FOUND, "Workspace not found".to_string()))?;
    Ok(row)
}

async fn resolve_for_read(
    state: &AppState,
    org: &ResolvedOrg,
    workspace_id: &str,
    operation: &str,
) -> Result<WorkspaceAccess, (StatusCode, String)> {
    let row = resolve_workspace(state, org, workspace_id, &WORKSPACE_VIEW, operation).await?;
    workspace_access(state, org, &row).await
}

async fn resolve_for_write(
    state: &AppState,
    org: &ResolvedOrg,
    workspace_id: &str,
    operation: &str,
) -> Result<WorkspaceAccess, (StatusCode, String)> {
    let row = resolve_workspace(state, org, workspace_id, &WORKSPACE_MANAGE, operation).await?;
    if row.status != "active" {
        return Err((
            StatusCode::FORBIDDEN,
            format!("Workspace is {} and cannot be modified", row.status),
        ));
    }
    workspace_access(state, org, &row).await
}

fn internal_error<Kind>(e: impl WithCauses<Kind>) -> (StatusCode, String) {
    tracing::error!(error = %e.with_causes(), "workspace_files: internal error");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        crate::middleware::internal_error_message(),
    )
}

fn service_error<E: std::fmt::Display>(e: E) -> (StatusCode, String) {
    let msg = e.to_string();
    let lower = msg.to_lowercase();
    if lower.contains("not found") {
        (StatusCode::NOT_FOUND, msg)
    } else if lower.contains("already exists") {
        (StatusCode::CONFLICT, msg)
    } else if lower.contains("readonly") || lower.contains("read-only") {
        (StatusCode::FORBIDDEN, msg)
    } else if lower.contains("invalid") || lower.contains("not empty") {
        (StatusCode::BAD_REQUEST, msg)
    } else if lower.contains("download it instead") {
        // FileTooLargeToLoad: the JSON surface cannot carry it; the raw
        // download endpoint streams it.
        (StatusCode::UNPROCESSABLE_ENTITY, msg)
    } else {
        tracing::error!(error = %msg, "workspace_files: service error");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            crate::middleware::internal_error_message(),
        )
    }
}

/// GET /v1/platform/workspaces/{workspace_id}/fs - Workspace root listing
#[utoipa::path(
    get,
    path = "/v1/platform/workspaces/{workspace_id}/fs",
    params(
        ("workspace_id" = String, Path, description = "Workspace ID (wsp_<32-hex>)"),
        ("recursive" = Option<bool>, Query, description = "List recursively"),
    ),
    responses(
        (status = 200, description = "Directory listing", body = ListResponse<FileInfo>),
        (status = 404, description = "Workspace not found"),
        (status = 500, description = "Internal server error"),
    ),
    tag = "workspace-filesystem"
)]
pub async fn get_root(
    org: ResolvedOrg,
    State(state): State<AppState>,
    Path(workspace_id): Path<String>,
    Query(query): Query<GetQuery>,
) -> Result<Json<ListResponse<FileInfo>>, (StatusCode, String)> {
    let access = resolve_for_read(
        &state,
        &org,
        &workspace_id,
        "authorize list workspace files",
    )
    .await?;
    let files = if query.recursive {
        state.file_service.list_all(access.key).await
    } else {
        state.file_service.list_directory(access.key, "/").await
    }
    .map_err(service_error)?;
    Ok(Json(ListResponse::new(access.redact(files))))
}

/// GET /v1/platform/workspaces/{workspace_id}/fs/{path} - Read file or list directory
#[utoipa::path(
    get,
    path = "/v1/platform/workspaces/{workspace_id}/fs/{path}",
    params(
        ("workspace_id" = String, Path, description = "Workspace ID (wsp_<32-hex>)"),
        ("path" = String, Path, description = "File or directory path. Wildcard route: nested paths are literal `/`-separated segments, not a single URL-encoded value."),
        ("recursive" = Option<bool>, Query, description = "List recursively"),
    ),
    responses(
        (status = 200, description = "File content or directory listing", body = GetResponse),
        (status = 404, description = "Not found"),
        (status = 500, description = "Internal server error"),
    ),
    tag = "workspace-filesystem"
)]
pub async fn get_path(
    org: ResolvedOrg,
    State(state): State<AppState>,
    Path((workspace_id, path)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<GetQuery>,
) -> Result<Response, (StatusCode, String)> {
    let access =
        resolve_for_read(&state, &org, &workspace_id, "authorize read workspace file").await?;
    let path = normalize_path(&path);
    access.ensure_read(&path)?;
    let stat = state
        .file_service
        .stat(access.key, &path)
        .await
        .map_err(service_error)?
        .ok_or((StatusCode::NOT_FOUND, "Not found".to_string()))?;
    if stat.is_directory {
        let files = if query.recursive {
            state.file_service.list_all(access.key).await
        } else {
            state.file_service.list_directory(access.key, &path).await
        }
        .map_err(service_error)?;
        Ok(Json(GetResponse::Listing(ListResponse::new(
            access.redact(files),
        )))
        .into_response())
    } else {
        if wants_raw_file(&headers) {
            return stream_file_response(&state.file_service, access.key, &path, &headers, false)
                .await;
        }
        let file = state
            .file_service
            .read_file(access.key, &path)
            .await
            .map_err(service_error)?
            .ok_or((StatusCode::NOT_FOUND, "Not found".to_string()))?;
        Ok(Json(GetResponse::File(file)).into_response())
    }
}

pub async fn create_root(_org: ResolvedOrg) -> (StatusCode, String) {
    (
        StatusCode::BAD_REQUEST,
        "Cannot create at root path, specify a path".to_string(),
    )
}

/// POST /v1/platform/workspaces/{workspace_id}/fs/{path} - Create file or directory
#[utoipa::path(
    post,
    path = "/v1/platform/workspaces/{workspace_id}/fs/{path}",
    params(
        ("workspace_id" = String, Path, description = "Workspace ID (wsp_<32-hex>)"),
        ("path" = String, Path, description = "File or directory path"),
    ),
    request_body = CreateFileRequest,
    responses(
        (status = 201, description = "Created", body = SessionFile),
        (status = 400, description = "Invalid request"),
        (status = 409, description = "Already exists"),
        (status = 500, description = "Internal server error"),
    ),
    tag = "workspace-filesystem"
)]
pub async fn create_path(
    org: ResolvedOrg,
    State(state): State<AppState>,
    Path((workspace_id, path)): Path<(String, String)>,
    Json(req): Json<CreateFileRequest>,
) -> Result<(StatusCode, Json<SessionFile>), (StatusCode, String)> {
    let access = resolve_for_write(
        &state,
        &org,
        &workspace_id,
        "authorize create workspace file",
    )
    .await?;
    let path = normalize_path(&path);
    access.ensure_mutation(&path)?;
    if is_reserved_path(&path) {
        return Err((
            StatusCode::BAD_REQUEST,
            "The top-level folder '_' is reserved for file actions".to_string(),
        ));
    }

    let file = if req.is_directory.unwrap_or(false) {
        let dir = state
            .file_service
            .create_directory(access.key, CreateDirectoryInput { path })
            .await
            .map_err(service_error)?;
        SessionFile {
            id: dir.id,
            session_id: dir.session_id,
            path: dir.path,
            name: dir.name,
            content: None,
            encoding: "text".to_string(),
            is_directory: true,
            is_readonly: dir.is_readonly,
            size_bytes: 0,
            created_at: dir.created_at,
            updated_at: dir.updated_at,
        }
    } else {
        state
            .file_service
            .create_file(
                access.key,
                CreateFileInput {
                    path,
                    content: req.content,
                    encoding: req.encoding,
                    is_readonly: req.is_readonly,
                },
            )
            .await
            .map_err(service_error)?
    };
    Ok((StatusCode::CREATED, Json(file)))
}

/// PUT /v1/platform/workspaces/{workspace_id}/fs/{path} - Update file content
#[utoipa::path(
    put,
    path = "/v1/platform/workspaces/{workspace_id}/fs/{path}",
    params(
        ("workspace_id" = String, Path, description = "Workspace ID (wsp_<32-hex>)"),
        ("path" = String, Path, description = "File path"),
    ),
    request_body = UpdateFileRequest,
    responses(
        (status = 200, description = "Updated", body = SessionFile),
        (status = 400, description = "Invalid request"),
        (status = 404, description = "Not found"),
        (status = 500, description = "Internal server error"),
    ),
    tag = "workspace-filesystem"
)]
pub async fn update_path(
    org: ResolvedOrg,
    State(state): State<AppState>,
    Path((workspace_id, path)): Path<(String, String)>,
    Json(req): Json<UpdateFileRequest>,
) -> Result<Json<SessionFile>, (StatusCode, String)> {
    let access = resolve_for_write(
        &state,
        &org,
        &workspace_id,
        "authorize update workspace file",
    )
    .await?;
    let path = normalize_path(&path);
    access.ensure_mutation(&path)?;
    if is_reserved_path(&path) {
        return Err((
            StatusCode::BAD_REQUEST,
            "The top-level folder '_' is reserved for file actions".to_string(),
        ));
    }
    let file = state
        .file_service
        .update_file(
            access.key,
            &path,
            UpdateFileInput {
                content: req.content,
                encoding: req.encoding,
                is_readonly: req.is_readonly,
            },
        )
        .await
        .map_err(service_error)?
        .ok_or((StatusCode::NOT_FOUND, "Not found".to_string()))?;
    Ok(Json(file))
}

pub async fn delete_root(_org: ResolvedOrg) -> (StatusCode, String) {
    (
        StatusCode::BAD_REQUEST,
        "Cannot delete root directory".to_string(),
    )
}

/// DELETE /v1/platform/workspaces/{workspace_id}/fs/{path} - Delete file or directory
#[utoipa::path(
    delete,
    path = "/v1/platform/workspaces/{workspace_id}/fs/{path}",
    params(
        ("workspace_id" = String, Path, description = "Workspace ID (wsp_<32-hex>)"),
        ("path" = String, Path, description = "File or directory path"),
        ("recursive" = Option<bool>, Query, description = "Delete recursively"),
    ),
    responses(
        (status = 200, description = "Deleted", body = DeleteResponse),
        (status = 400, description = "Invalid request"),
        (status = 403, description = "Cannot delete readonly content"),
        (status = 500, description = "Internal server error"),
    ),
    tag = "workspace-filesystem"
)]
pub async fn delete_path(
    org: ResolvedOrg,
    State(state): State<AppState>,
    Path((workspace_id, path)): Path<(String, String)>,
    Query(query): Query<DeleteQuery>,
) -> Result<Json<DeleteResponse>, (StatusCode, String)> {
    let access = resolve_for_write(
        &state,
        &org,
        &workspace_id,
        "authorize delete workspace file",
    )
    .await?;
    let path = normalize_path(&path);
    access.ensure_mutation(&path)?;
    let deleted = state
        .file_service
        .delete(access.key, &path, query.recursive)
        .await
        .map_err(service_error)?;
    Ok(Json(DeleteResponse { deleted }))
}

/// POST /v1/platform/workspaces/{workspace_id}/fs/_/stat - File metadata
#[utoipa::path(
    post,
    path = "/v1/platform/workspaces/{workspace_id}/fs/_/stat",
    params(
        ("workspace_id" = String, Path, description = "Workspace ID (wsp_<32-hex>)"),
    ),
    request_body = StatRequest,
    responses(
        (status = 200, description = "File metadata", body = FileStat),
        (status = 404, description = "Not found"),
        (status = 500, description = "Internal server error"),
    ),
    tag = "workspace-filesystem"
)]
pub async fn stat_file(
    org: ResolvedOrg,
    State(state): State<AppState>,
    Path(workspace_id): Path<String>,
    Json(req): Json<StatRequest>,
) -> Result<Json<FileStat>, (StatusCode, String)> {
    let access =
        resolve_for_read(&state, &org, &workspace_id, "authorize stat workspace file").await?;
    let path = normalize_path(&req.path);
    access.ensure_read(&path)?;
    let stat = state
        .file_service
        .stat(access.key, &path)
        .await
        .map_err(service_error)?
        .ok_or((StatusCode::NOT_FOUND, "Not found".to_string()))?;
    Ok(Json(stat))
}

/// POST /v1/platform/workspaces/{workspace_id}/fs/_/grep - Search files
#[utoipa::path(
    post,
    path = "/v1/platform/workspaces/{workspace_id}/fs/_/grep",
    params(
        ("workspace_id" = String, Path, description = "Workspace ID (wsp_<32-hex>)"),
    ),
    request_body = GrepRequest,
    responses(
        (status = 200, description = "Search results", body = ListResponse<GrepResult>),
        (status = 400, description = "Invalid regex pattern"),
        (status = 500, description = "Internal server error"),
    ),
    tag = "workspace-filesystem"
)]
pub async fn grep_files(
    org: ResolvedOrg,
    State(state): State<AppState>,
    Path(workspace_id): Path<String>,
    Json(req): Json<GrepRequest>,
) -> Result<Json<ListResponse<GrepResult>>, (StatusCode, String)> {
    let access = resolve_for_read(
        &state,
        &org,
        &workspace_id,
        "authorize grep workspace files",
    )
    .await?;
    let results = state
        .file_service
        .grep(access.key, workspace_grep_input(req))
        .await
        .map_err(service_error)?;
    let results = redact_user_memory_files(results, |result| &result.path);
    Ok(Json(ListResponse::new(results)))
}

fn workspace_grep_input(req: GrepRequest) -> GrepInput {
    GrepInput {
        pattern: req.pattern,
        path_pattern: req.path_pattern,
        // This workspace-scoped endpoint cannot establish session ownership.
        // Keep private user memory out of matching, reads, and scan accounting.
        excluded_path_prefix: Some(USER_MEMORY_MOUNT_PATH.to_string()),
    }
}

/// POST /v1/platform/workspaces/{workspace_id}/fs/_/move - Move/rename a file or directory
#[utoipa::path(
    post,
    path = "/v1/platform/workspaces/{workspace_id}/fs/_/move",
    params(
        ("workspace_id" = String, Path, description = "Workspace ID (wsp_<32-hex>)"),
    ),
    request_body = MoveFileRequest,
    responses(
        (status = 200, description = "Moved", body = SessionFile),
        (status = 400, description = "Invalid request"),
        (status = 404, description = "Source not found"),
        (status = 409, description = "Destination exists"),
        (status = 500, description = "Internal server error"),
    ),
    tag = "workspace-filesystem"
)]
pub async fn move_file(
    org: ResolvedOrg,
    State(state): State<AppState>,
    Path(workspace_id): Path<String>,
    Json(req): Json<MoveFileRequest>,
) -> Result<Json<SessionFile>, (StatusCode, String)> {
    let access =
        resolve_for_write(&state, &org, &workspace_id, "authorize move workspace file").await?;
    access.ensure_mutation(&req.src_path)?;
    access.ensure_mutation(&req.dst_path)?;
    let file = state
        .file_service
        .move_file(
            access.key,
            MoveFileInput {
                src_path: req.src_path,
                dst_path: req.dst_path,
            },
        )
        .await
        .map_err(service_error)?
        .ok_or((StatusCode::NOT_FOUND, "Source not found".to_string()))?;
    Ok(Json(file))
}

/// POST /v1/platform/workspaces/{workspace_id}/fs/_/copy - Copy a file
#[utoipa::path(
    post,
    path = "/v1/platform/workspaces/{workspace_id}/fs/_/copy",
    params(
        ("workspace_id" = String, Path, description = "Workspace ID (wsp_<32-hex>)"),
    ),
    request_body = CopyFileRequest,
    responses(
        (status = 201, description = "Copied", body = SessionFile),
        (status = 400, description = "Invalid request or cannot copy directories"),
        (status = 404, description = "Source not found"),
        (status = 409, description = "Destination exists"),
        (status = 500, description = "Internal server error"),
    ),
    tag = "workspace-filesystem"
)]
pub async fn copy_file(
    org: ResolvedOrg,
    State(state): State<AppState>,
    Path(workspace_id): Path<String>,
    Json(req): Json<CopyFileRequest>,
) -> Result<(StatusCode, Json<SessionFile>), (StatusCode, String)> {
    let access =
        resolve_for_write(&state, &org, &workspace_id, "authorize copy workspace file").await?;
    access.ensure_mutation(&req.src_path)?;
    access.ensure_mutation(&req.dst_path)?;
    let file = state
        .file_service
        .copy_file(
            access.key,
            CopyFileInput {
                src_path: req.src_path,
                dst_path: req.dst_path,
            },
        )
        .await
        .map_err(service_error)?
        .ok_or((StatusCode::NOT_FOUND, "Source not found".to_string()))?;
    Ok((StatusCode::CREATED, Json(file)))
}

/// GET /v1/platform/workspaces/{workspace_id}/fs/_/download/{path} - Download raw file bytes
#[utoipa::path(
    get,
    path = "/v1/platform/workspaces/{workspace_id}/fs/_/download/{path}",
    params(
        ("workspace_id" = String, Path, description = "Workspace ID (wsp_<32-hex>)"),
        ("path" = String, Path, description = "File path. Wildcard route: nested paths are literal `/`-separated segments, not a single URL-encoded value."),
    ),
    responses(
        (status = 200, description = "Raw file bytes", content_type = "application/octet-stream"),
        (status = 206, description = "The byte range named by the `Range` header", content_type = "application/octet-stream"),
        (status = 400, description = "Path points to a directory"),
        (status = 416, description = "The `Range` header lies outside the file"),
        (status = 404, description = "File not found"),
        (status = 500, description = "Internal server error"),
    ),
    tag = "workspace-filesystem"
)]
pub async fn download_path(
    org: ResolvedOrg,
    State(state): State<AppState>,
    Path((workspace_id, path)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, (StatusCode, String)> {
    let access = resolve_for_read(
        &state,
        &org,
        &workspace_id,
        "authorize download workspace file",
    )
    .await?;
    let path = normalize_path(&path);
    access.ensure_read(&path)?;
    let stat = state
        .file_service
        .stat(access.key, &path)
        .await
        .map_err(service_error)?
        .ok_or((StatusCode::NOT_FOUND, "Not found".to_string()))?;
    if stat.is_directory {
        return Err((
            StatusCode::BAD_REQUEST,
            "Cannot download a directory".to_string(),
        ));
    }
    stream_file_response(&state.file_service, access.key, &path, &headers, true).await
}

/// PUT /v1/platform/workspaces/{workspace_id}/fs/_/upload/{path} - Upload raw file bytes
///
/// Creates or replaces the file with the request body, streamed to storage,
/// so files larger than the JSON API carries (recordings, media) can be
/// uploaded. Parent directories are created as needed.
#[utoipa::path(
    put,
    path = "/v1/platform/workspaces/{workspace_id}/fs/_/upload/{path}",
    params(
        ("workspace_id" = String, Path, description = "Workspace ID (wsp_<32-hex>)"),
        ("path" = String, Path, description = "File path. Wildcard route: nested paths are literal `/`-separated segments, not a single URL-encoded value."),
    ),
    request_body(content = Vec<u8>, content_type = "application/octet-stream", description = "Raw file bytes"),
    responses(
        (status = 200, description = "File written", body = FileInfo),
        (status = 400, description = "Invalid path, or the path is a directory or a mounted folder"),
        (status = 403, description = "File or workspace is read-only"),
        (status = 413, description = "File or session storage limit exceeded"),
    ),
    tag = "workspace-filesystem"
)]
pub async fn upload_path(
    org: ResolvedOrg,
    State(state): State<AppState>,
    Path((workspace_id, path)): Path<(String, String)>,
    headers: HeaderMap,
    body: axum::body::Body,
) -> Result<Json<FileInfo>, (StatusCode, String)> {
    use futures::TryStreamExt;

    let access = resolve_for_write(
        &state,
        &org,
        &workspace_id,
        "authorize upload workspace file",
    )
    .await?;
    let path = normalize_path(&path);
    access.ensure_mutation(&path)?;
    if is_reserved_path(&path) {
        return Err((
            StatusCode::BAD_REQUEST,
            "The top-level folder '_' is reserved for file actions".to_string(),
        ));
    }
    let declared_bytes = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    let stream = body
        .into_data_stream()
        .map_err(|error| anyhow::anyhow!("upload body failed: {error}"))
        .boxed();
    state
        .file_service
        .write_file_stream(access.key, &path, stream, declared_bytes, None)
        .await
        .map(Json)
        .map_err(upload_error)
}

fn upload_error(error: anyhow::Error) -> (StatusCode, String) {
    let lower = error.to_string().to_lowercase();
    if error
        .downcast_ref::<crate::storage::blob_store::BlobTooLarge>()
        .is_some()
        || lower.contains("quota exceeded")
        || lower.contains("too large")
    {
        (StatusCode::PAYLOAD_TOO_LARGE, error.to_string())
    } else if lower.contains("cannot upload into")
        || lower.contains("cannot update directory")
        || lower.contains("cannot write a directory")
    {
        (StatusCode::BAD_REQUEST, error.to_string())
    } else {
        service_error(error)
    }
}

/// GET /v1/platform/workspaces/{workspace_id}/fs/_/preview/{path} - Sandboxed HTML render
///
/// Serves an HTML file as a `text/html` document carrying a strict `sandbox`
/// CSP (TM-WEB-010) so the file viewer can render it — with JavaScript — inside
/// an iframe without exposing everruns cookies, storage, the parent DOM, or
/// top-frame navigation. Only `.html`/`.htm` files are eligible; everything else
/// returns 415 (use the download endpoint instead).
#[utoipa::path(
    get,
    path = "/v1/platform/workspaces/{workspace_id}/fs/_/preview/{path}",
    params(
        ("workspace_id" = String, Path, description = "Workspace ID (wsp_<32-hex>)"),
        ("path" = String, Path, description = "HTML file path. Wildcard route: nested paths are literal `/`-separated segments, not a single URL-encoded value."),
    ),
    responses(
        (status = 200, description = "Sandboxed HTML document", content_type = "text/html"),
        (status = 400, description = "Path points to a directory"),
        (status = 404, description = "File not found"),
        (status = 415, description = "File is not an HTML document"),
        (status = 500, description = "Internal server error"),
    ),
    tag = "workspace-filesystem"
)]
pub async fn preview_path(
    org: ResolvedOrg,
    State(state): State<AppState>,
    Path((workspace_id, path)): Path<(String, String)>,
) -> Result<Response, (StatusCode, String)> {
    let access = resolve_for_read(
        &state,
        &org,
        &workspace_id,
        "authorize preview workspace file",
    )
    .await?;
    let path = normalize_path(&path);
    access.ensure_read(&path)?;
    if !is_html_preview_path(&path) {
        return Err((
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Only HTML files can be previewed".to_string(),
        ));
    }
    let stat = state
        .file_service
        .stat(access.key, &path)
        .await
        .map_err(service_error)?
        .ok_or((StatusCode::NOT_FOUND, "Not found".to_string()))?;
    if stat.is_directory {
        return Err((
            StatusCode::BAD_REQUEST,
            "Cannot preview a directory".to_string(),
        ));
    }
    let file = state
        .file_service
        .read_file(access.key, &path)
        .await
        .map_err(service_error)?
        .ok_or((StatusCode::NOT_FOUND, "Not found".to_string()))?;
    sandboxed_html_response(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_grep_redacts_private_memory_results() {
        let results = vec![
            GrepResult {
                path: "/memory/user/secret.md".to_string(),
                matches: Vec::new(),
            },
            GrepResult {
                path: "/workspace/public.md".to_string(),
                matches: Vec::new(),
            },
        ];

        let results = redact_user_memory_files(results, |result| &result.path);

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].path, "/workspace/public.md");
    }

    #[test]
    fn workspace_grep_excludes_private_memory_before_scanning() {
        let input = workspace_grep_input(GrepRequest {
            pattern: "secret".to_string(),
            path_pattern: None,
        });

        assert_eq!(
            input.excluded_path_prefix.as_deref(),
            Some(USER_MEMORY_MOUNT_PATH)
        );
    }
}

#[cfg(test)]
mod private_memory_tests;
