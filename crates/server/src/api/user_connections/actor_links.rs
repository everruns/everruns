// Self-service linking: the signed-in person joins their Slack or GitHub
// account to their own identity in this organization.
// Decision: proof is ownership, never a matching email and never an admin's
// word. GitHub: the person signs in to GitHub after starting the link (the
// shared GitHub sign-in writes their connection). Slack: the person sends a
// one-time code to an agent in a direct message; the Slack ingress records the
// verified sender (channels/slack/events/inbound.rs). Both proofs expire.
// Then the person confirms on a screen that shows what moves.

use super::*;
use crate::storage::runtime_identity::links::{
    LinkOutcome, LinkPreview, LinkProofKey, LinkRefusal, link_code_hash,
};

/// Which kind of account to start linking.
#[derive(Debug, Deserialize, ToSchema)]
pub struct StartActorLinkRequest {
    /// `github` or `slack`.
    #[schema(example = "slack")]
    pub provider: String,
}

/// A link in progress: how to prove the account and, once proved, what it joins.
#[derive(Debug, Serialize, ToSchema)]
pub struct ActorLinkRequestResponse {
    /// Link request id.
    #[schema(example = "01938a6e-7c1a-7d2e-9a4b-3f5c2d1e0b9a")]
    pub id: uuid::Uuid,
    /// `github` or `slack`.
    #[schema(example = "slack")]
    pub provider: String,
    /// `pending`, `proved`, `linked` or `cancelled`.
    #[schema(example = "pending")]
    pub status: String,
    /// When an unproved request stops working.
    #[schema(example = "2026-12-10T16:30:00Z")]
    pub expires_at: DateTime<Utc>,
    /// Slack: the code to send to an agent in a direct message.
    #[schema(example = "K7QM-3XPA")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// GitHub: the API path (under the API base URL) that signs the browser in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authorize_url: Option<String>,
    /// Who was proved, once proved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<LinkedAccount>,
    /// What linking would join, once proved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<LinkPreview>,
}

/// The external account a link request proved.
#[derive(Debug, Serialize, ToSchema)]
pub struct LinkedAccount {
    /// Slack team id, or the GitHub host.
    #[schema(example = "T01ABCDEF")]
    pub realm: String,
    /// The account id within the realm.
    #[schema(example = "U02GHIJKL")]
    pub subject: String,
    /// Name the provider shows for the account.
    #[schema(example = "dana")]
    pub display_name: Option<String>,
}

/// Result of confirming a link.
#[derive(Debug, Serialize, ToSchema)]
pub struct ConfirmActorLinkResponse {
    /// The account binding now pointing at you.
    #[schema(example = "01938a6e-7c1a-7d2e-9a4b-3f5c2d1e0b9b")]
    pub binding_id: uuid::Uuid,
    /// The external account's own actor, archived and joined to you.
    pub merged_actor_id: Option<ActorId>,
    /// True when the account was already yours.
    #[schema(example = false)]
    pub already_linked: bool,
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/platform/user/links",
            get(list_my_linked_accounts).post(start_account_link),
        )
        .route(
            "/v1/platform/user/links/requests/{id}",
            get(get_account_link),
        )
        .route(
            "/v1/platform/user/links/requests/{id}/confirm",
            post(confirm_account_link),
        )
        .route(
            "/v1/platform/user/links/{binding_id}/unlink",
            post(unlink_my_account),
        )
}

fn error(status: StatusCode, message: &str) -> (StatusCode, String) {
    (status, message.to_string())
}

const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// Eight characters from an alphabet without look-alikes, shown as `ABCD-EFGH`.
fn new_link_code() -> String {
    let mut rng = rand::rng();
    let chars: String = (0..8)
        .map(|_| CODE_ALPHABET[rng.random_range(0..CODE_ALPHABET.len())] as char)
        .collect();
    format!("{}-{}", &chars[..4], &chars[4..])
}

/// The GitHub host a sign-in proves an account on, as GitHub senders are
/// recorded (`agent_triggers/github.rs`, realm = host).
fn github_realm(state: &AppState) -> String {
    state
        .auth_config
        .github_connection
        .as_ref()
        .and_then(|c| url::Url::parse(&c.endpoints.web_url).ok())
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .unwrap_or_else(|| "github.com".into())
}

#[utoipa::path(operation_id = "list_my_linked_accounts", summary = "List the accounts linked to you", description = "External accounts (Slack, GitHub) that agents in this organization know as you.", get, path = "/v1/platform/user/links", responses((status = 200, description = "Success", body = serde_json::Value), (status = 401, description = "Authentication required")), tag = "actors")]
pub async fn list_my_linked_accounts(
    State(state): State<AppState>,
    auth: ConnectionUser,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let rows = state
        .db
        .list_actor_bindings(auth.org_id, ActorId::from_uuid(auth.id))
        .await
        .map_err(|e| sanitized_internal_error("Linked accounts", &e))?;
    Ok(Json(serde_json::json!({ "data": rows })))
}

#[utoipa::path(operation_id = "start_account_link", summary = "Start linking an account", description = "Begin proving you own a Slack or GitHub account. Slack returns a code to send to an agent in a direct message; GitHub returns a sign-in URL.", post, path = "/v1/platform/user/links", request_body = StartActorLinkRequest, responses((status = 200, description = "Success", body = ActorLinkRequestResponse), (status = 400, description = "Unknown provider"), (status = 401, description = "Authentication required")), tag = "actors")]
pub async fn start_account_link(
    State(state): State<AppState>,
    auth: ConnectionUser,
    Json(req): Json<StartActorLinkRequest>,
) -> Result<Json<ActorLinkRequestResponse>, (StatusCode, String)> {
    let (code, hash) = match req.provider.as_str() {
        "slack" => {
            let code = new_link_code();
            let hash = link_code_hash(&code);
            (Some(code), Some(hash))
        }
        "github" => {
            if state.auth_config.github_connection.is_none() {
                return Err(error(
                    StatusCode::BAD_REQUEST,
                    "GitHub sign-in is not configured on this server",
                ));
            }
            (None, None)
        }
        _ => return Err(error(StatusCode::BAD_REQUEST, "Unknown provider")),
    };
    let row = state
        .db
        .create_actor_link_request(
            auth.org_id,
            auth.management_user_id,
            ActorId::from_uuid(auth.id),
            &req.provider,
            hash,
        )
        .await
        .map_err(|e| sanitized_internal_error("Linking", &e))?;
    let authorize_url = (row.provider == "github").then(|| {
        let return_to = format!("/settings/user-profile/link/{}", row.id);
        format!(
            "/v1/platform/user/connections/github/authorize?return_to={}",
            urlencoding::encode(&return_to)
        )
    });
    Ok(Json(ActorLinkRequestResponse {
        id: row.id,
        provider: row.provider,
        status: row.status,
        expires_at: row.expires_at,
        code,
        authorize_url,
        account: None,
        preview: None,
    }))
}

#[utoipa::path(operation_id = "get_account_link", summary = "Read a link in progress", description = "Its status and, once you proved the account, what linking would join.", get, path = "/v1/platform/user/links/requests/{id}", params(("id" = uuid::Uuid, Path)), responses((status = 200, description = "Success", body = ActorLinkRequestResponse), (status = 404, description = "Not found")), tag = "actors")]
pub async fn get_account_link(
    State(state): State<AppState>,
    auth: ConnectionUser,
    Path(id): Path<uuid::Uuid>,
) -> Result<Json<ActorLinkRequestResponse>, (StatusCode, String)> {
    let not_found = || error(StatusCode::NOT_FOUND, "Link not found");
    let mut row = state
        .db
        .get_actor_link_request(auth.org_id, auth.management_user_id, id)
        .await
        .map_err(|e| sanitized_internal_error("Linking", &e))?
        .ok_or_else(not_found)?;
    // GitHub proves itself when the person comes back from signing in.
    if row.provider == "github" && row.status == "pending" && row.expires_at > Utc::now() {
        let signed_in = state
            .db
            .github_sign_in_since(row.actor_id, row.created_at)
            .await
            .map_err(|e| sanitized_internal_error("Linking", &e))?;
        if let Some((subject, login)) = signed_in {
            let realm = github_realm(&state);
            let name = login.unwrap_or_else(|| subject.clone());
            if let Some(proved) = state
                .db
                .prove_actor_link_request(
                    auth.org_id,
                    LinkProofKey::Id(row.id),
                    "github",
                    &realm,
                    &subject,
                    &name,
                )
                .await
                .map_err(|e| sanitized_internal_error("Linking", &e))?
            {
                row = proved;
            }
        }
    }
    let account = match (&row.realm, &row.subject) {
        (Some(realm), Some(subject)) => Some(LinkedAccount {
            realm: realm.clone(),
            subject: subject.clone(),
            display_name: row.display_name.clone(),
        }),
        _ => None,
    };
    let preview = match (&row.status[..], &account) {
        ("proved", Some(a)) => Some(
            state
                .db
                .actor_link_preview(auth.org_id, &row.provider, &a.realm, &a.subject)
                .await
                .map_err(|e| sanitized_internal_error("Linking", &e))?,
        ),
        _ => None,
    };
    Ok(Json(ActorLinkRequestResponse {
        id: row.id,
        provider: row.provider,
        status: row.status,
        expires_at: row.expires_at,
        code: None,
        authorize_url: None,
        account,
        preview,
    }))
}

#[utoipa::path(operation_id = "confirm_account_link", summary = "Link a proved account", description = "Join the proved account to you. Its sessions and roles become yours; its connections stay behind; its own identity is archived, not deleted.", post, path = "/v1/platform/user/links/requests/{id}/confirm", params(("id" = uuid::Uuid, Path)), responses((status = 200, description = "Success", body = ConfirmActorLinkResponse), (status = 404, description = "Not found"), (status = 409, description = "Cannot link")), tag = "actors")]
pub async fn confirm_account_link(
    State(state): State<AppState>,
    auth: ConnectionUser,
    Path(id): Path<uuid::Uuid>,
) -> Result<Json<ConfirmActorLinkResponse>, (StatusCode, String)> {
    let outcome = state
        .db
        .confirm_actor_link(auth.org_id, auth.management_user_id, id)
        .await
        .map_err(|e| sanitized_internal_error("Linking", &e))?;
    match outcome {
        LinkOutcome::Linked {
            binding_id,
            merged_actor_id,
        } => Ok(Json(ConfirmActorLinkResponse {
            binding_id,
            merged_actor_id,
            already_linked: false,
        })),
        LinkOutcome::AlreadyLinked { binding_id } => Ok(Json(ConfirmActorLinkResponse {
            binding_id,
            merged_actor_id: None,
            already_linked: true,
        })),
        LinkOutcome::Refused(reason) => Err(match reason {
            LinkRefusal::NotFound => error(StatusCode::NOT_FOUND, "Link not found"),
            LinkRefusal::NotProved => error(
                StatusCode::CONFLICT,
                "This account is not proved yet; finish signing in first",
            ),
            LinkRefusal::Expired => error(
                StatusCode::CONFLICT,
                "This proof expired; start linking again",
            ),
            LinkRefusal::Revoked => error(
                StatusCode::CONFLICT,
                "An admin blocked this account in the organization",
            ),
            LinkRefusal::AnotherPerson => error(
                StatusCode::CONFLICT,
                "This account belongs to another console user",
            ),
        }),
    }
}

#[utoipa::path(operation_id = "unlink_my_account", summary = "Unlink one of your accounts", description = "The account starts over as a separate person. Everything already joined stays with you.", post, path = "/v1/platform/user/links/{binding_id}/unlink", params(("binding_id" = uuid::Uuid, Path)), responses((status = 204, description = "Unlinked"), (status = 404, description = "Not a linked account of yours")), tag = "actors")]
pub async fn unlink_my_account(
    State(state): State<AppState>,
    auth: ConnectionUser,
    Path(binding): Path<uuid::Uuid>,
) -> Result<StatusCode, (StatusCode, String)> {
    match state
        .db
        .unlink_actor_binding(auth.org_id, ActorId::from_uuid(auth.id), binding)
        .await
        .map_err(|e| sanitized_internal_error("Linking", &e))?
    {
        Some(_) => Ok(StatusCode::NO_CONTENT),
        None => Err(error(
            StatusCode::NOT_FOUND,
            "Not a linked account of yours",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_codes_read_well_and_hash_the_way_people_type_them() {
        let code = new_link_code();
        assert_eq!(code.len(), 9);
        assert_eq!(&code[4..5], "-");
        assert!(
            code.chars()
                .filter(|c| *c != '-')
                .all(|c| CODE_ALPHABET.contains(&(c as u8)))
        );
        let typed = code.to_ascii_lowercase().replace('-', " ");
        assert_eq!(link_code_hash(&typed), link_code_hash(&code));
        assert_ne!(link_code_hash("ABCD-EFGH"), link_code_hash("ABCD-EFGJ"));
    }
}
