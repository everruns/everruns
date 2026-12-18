// Identity Assertion JWT Authorization Grant (ID-JAG) at /oauth/token.
//
// Spec: knowledge/integrations/mcp-connected-clients.md, "Enterprise sign-in
// (ID-JAG)"; draft-ietf-oauth-identity-assertion-authz-grant and the MCP
// enterprise-managed authorization extension.
//
// A client signs its user in at the company identity provider, gets an ID-JAG
// for Everruns from it (RFC 8693 token exchange at the provider), and sends it
// here as an RFC 7523 `jwt-bearer` grant. The grant is the organization's
// consent: no consent page, no refresh token (the client asks the provider
// again).
//
// Decisions:
// - Only an organization admin decides which providers are trusted
//   (`org_identity_providers`); the access is limited to that organization
//   and to the provider's `max_access`, and the instance and organization
//   client policies still apply.
// - The client must authenticate (client secret, or `private_key_jwt` for a
//   metadata-document client): a public client could replay an assertion it
//   did not ask for. `client_id` in the assertion must be that client.
// - Keys come from the provider's `jwks_uri`, or its OpenID configuration,
//   fetched through the same SSRF-safe client as client documents. Not cached:
//   one exchange per access token lifetime is cheap, and a rotated key works at
//   once.
// - A subject maps to a member by link, else by email among current members
//   (then linked). Nobody joins an organization through a provider.
// - `jti` is used once per issuer.

use super::{
    McpOAuthState, OAuthErrorResponse, OAuthTokenRequest, OAuthTokenResponse, audit,
    authenticate_client, cimd, grants, permissions,
};
use crate::auth::mcp_client_policy;
use crate::storage::{
    OAUTH_GRANT_ACCESS_READ_AND_RUN, OAUTH_GRANT_ACCESS_READ_ONLY, OrgIdentityProviderRow,
};
use axum::Json;
use everruns_core::channel_auth::JwkSet;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;

/// `grant_type` of an RFC 7523 JWT bearer grant.
pub(super) const GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";
/// The grant profile advertised in server metadata.
pub(super) const GRANT_PROFILE: &str = "urn:ietf:params:oauth:grant-profile:id-jag";
/// The `typ` header an ID-JAG carries.
const TYP: &str = "oauth-id-jag+jwt";
/// Clock skew allowed on `exp`, `iat` and `nbf`.
const LEEWAY_SECS: u64 = 60;
/// Largest discovery document or key set fetched.
const MAX_DOCUMENT_BYTES: usize = 64 * 1024;

fn invalid_grant(description: &str) -> OAuthErrorResponse {
    OAuthErrorResponse {
        error: "invalid_grant".to_string(),
        error_description: Some(description.to_string()),
    }
}

fn server_error() -> OAuthErrorResponse {
    OAuthErrorResponse {
        error: "server_error".to_string(),
        error_description: None,
    }
}

/// The claims the server reads from a verified ID-JAG.
#[derive(Debug, Deserialize)]
struct IdJagClaims {
    sub: String,
    client_id: String,
    jti: String,
    #[serde(default)]
    resource: Option<serde_json::Value>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    email: Option<String>,
}

/// Unverified `iss` and `tenant`, to find the provider whose keys verify it.
#[derive(Debug, Deserialize)]
struct Routing {
    iss: String,
    #[serde(default)]
    tenant: Option<String>,
}

fn routing(assertion: &str) -> Option<Routing> {
    use base64::Engine;
    let payload = assertion.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The access a request may get: what the client asks for (`scope` on the
/// request, else in the assertion), at most the provider's ceiling.
pub(super) fn access_for(requested_scope: Option<&str>, max_access: &str) -> &'static str {
    let read_only = requested_scope.is_some_and(permissions::scope_requests_read_only);
    if read_only || max_access == OAUTH_GRANT_ACCESS_READ_ONLY {
        OAUTH_GRANT_ACCESS_READ_ONLY
    } else {
        OAUTH_GRANT_ACCESS_READ_AND_RUN
    }
}

fn valid_scope(scope: &str) -> bool {
    scope
        .split_whitespace()
        .all(|value| value == "mcp" || value == permissions::SCOPE_READ)
}

async fn fetch_json(state: &McpOAuthState, url: &str) -> Result<serde_json::Value, ()> {
    let fetched = state
        .client_documents
        .fetch(url, MAX_DOCUMENT_BYTES, "application/json")
        .await
        .map_err(|e| tracing::warn!(%url, error = %e, "ID-JAG: provider document fetch failed"))?;
    serde_json::from_slice(&fetched.body).map_err(|_| ())
}

/// The provider's signing keys.
async fn provider_keys(
    state: &McpOAuthState,
    provider: &OrgIdentityProviderRow,
) -> Result<JwkSet, OAuthErrorResponse> {
    let unavailable = || invalid_grant("The identity provider's keys could not be fetched");
    let jwks_uri = match &provider.jwks_uri {
        Some(uri) => uri.clone(),
        None => {
            let issuer = provider.issuer.trim_end_matches('/');
            let config = fetch_json(state, &format!("{issuer}/.well-known/openid-configuration"))
                .await
                .map_err(|_| unavailable())?;
            config
                .get("jwks_uri")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .ok_or_else(unavailable)?
        }
    };
    let keys = fetch_json(state, &jwks_uri)
        .await
        .map_err(|_| unavailable())?;
    serde_json::from_value(keys).map_err(|_| unavailable())
}

/// Verify the signature, `typ`, `iss`, `aud` (exactly this server), lifetime
/// and required claims.
fn verify(
    assertion: &str,
    keys: &JwkSet,
    provider: &OrgIdentityProviderRow,
    audience: &str,
) -> Result<IdJagClaims, OAuthErrorResponse> {
    let header = decode_header(assertion).map_err(|_| invalid_grant("Malformed assertion"))?;
    if !header
        .typ
        .as_deref()
        .is_some_and(|typ| typ.eq_ignore_ascii_case(TYP))
    {
        return Err(invalid_grant("Assertion typ must be oauth-id-jag+jwt"));
    }
    if !matches!(
        header.alg,
        Algorithm::RS256
            | Algorithm::RS384
            | Algorithm::RS512
            | Algorithm::PS256
            | Algorithm::PS384
            | Algorithm::PS512
            | Algorithm::ES256
            | Algorithm::ES384
            | Algorithm::EdDSA
    ) {
        return Err(invalid_grant("Unsupported assertion algorithm"));
    }
    let jwk = match header.kid.as_deref() {
        Some(kid) => keys
            .keys
            .iter()
            .find(|k| k.common.key_id.as_deref() == Some(kid)),
        None if keys.keys.len() == 1 => keys.keys.first(),
        None => None,
    }
    .ok_or_else(|| invalid_grant("No identity provider key matches the assertion"))?;
    let key = DecodingKey::from_jwk(jwk).map_err(|_| invalid_grant("Unusable provider key"))?;
    let mut validation = Validation::new(header.alg);
    validation.leeway = LEEWAY_SECS;
    validation.set_issuer(&[provider.issuer.as_str()]);
    validation.set_audience(&[audience]);
    validation.set_required_spec_claims(&["exp", "iat", "iss", "aud", "sub"]);
    let data = decode::<serde_json::Value>(assertion, &key, &validation)
        .map_err(|_| invalid_grant("Invalid assertion"))?;
    // The draft requires a single audience, this authorization server.
    if let Some(aud) = data.claims.get("aud").and_then(|a| a.as_array())
        && aud.len() != 1
    {
        return Err(invalid_grant("Assertion must name only this server"));
    }
    let iat = data.claims.get("iat").and_then(|v| v.as_i64()).unwrap_or(0);
    if iat > chrono::Utc::now().timestamp() + LEEWAY_SECS as i64 {
        return Err(invalid_grant("Assertion issued in the future"));
    }
    serde_json::from_value(data.claims)
        .map_err(|_| invalid_grant("Assertion lacks client_id, sub or jti"))
}

/// Make sure a metadata-document client the server has not seen yet is
/// known before authenticating it.
async fn resolve_client(state: &McpOAuthState, req: &OAuthTokenRequest) {
    if let Some(client_id) = req.client_id.as_deref()
        && cimd::is_metadata_url(client_id)
    {
        let _ = cimd::resolve_for_authorize(&state.db, &state.client_documents, client_id).await;
    }
}

pub(super) async fn handle(
    state: &McpOAuthState,
    req: &OAuthTokenRequest,
    ip: Option<String>,
) -> Result<Json<OAuthTokenResponse>, OAuthErrorResponse> {
    let assertion = req.assertion.as_deref().ok_or_else(|| OAuthErrorResponse {
        error: "invalid_request".to_string(),
        error_description: Some("assertion is required".to_string()),
    })?;
    if let Some(scope) = req.scope.as_deref()
        && !valid_scope(scope)
    {
        return Err(OAuthErrorResponse {
            error: "invalid_scope".to_string(),
            error_description: Some("Use mcp (read and run) or mcp:read (read only)".to_string()),
        });
    }

    resolve_client(state, req).await;
    let client = authenticate_client(state, req).await?;
    let authenticated = if client.is_metadata_document() {
        cimd::auth_method(&client)
            == Some(everruns_core::mcp::oauth::ClientMetadataAuthMethod::PrivateKeyJwt)
    } else {
        req.client_secret.is_some()
    };
    if !authenticated {
        return Err(super::invalid_client(
            "An identity assertion needs an authenticated client (client secret or private_key_jwt)",
        ));
    }
    if let Some(reason) = mcp_client_policy::instance().refusal(&client) {
        return Err(OAuthErrorResponse {
            error: "access_denied".to_string(),
            error_description: Some(reason.to_string()),
        });
    }

    let routing = routing(assertion).ok_or_else(|| invalid_grant("Malformed assertion"))?;
    let provider = state
        .db
        .find_identity_provider_for_assertion(&routing.iss, routing.tenant.as_deref())
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "ID-JAG: provider lookup failed");
            server_error()
        })?
        .ok_or_else(|| invalid_grant("No organization trusts this identity provider"))?;

    let keys = provider_keys(state, &provider).await?;
    let issuer = state.issuer_url.trim_end_matches('/').to_string();
    let claims = verify(assertion, &keys, &provider, &issuer)?;

    if claims.client_id != client.client_id {
        return Err(invalid_grant("Assertion was issued to another client"));
    }
    let mcp_resource = state.mcp_resource();
    let resource_ok = match &claims.resource {
        None => true,
        Some(serde_json::Value::String(r)) => *r == mcp_resource,
        Some(serde_json::Value::Array(list)) => list.iter().all(|r| *r == *mcp_resource),
        Some(_) => false,
    };
    if !resource_ok || req.resource.as_deref().is_some_and(|r| r != mcp_resource) {
        return Err(invalid_grant("Assertion is for another resource"));
    }
    if !state
        .client_assertion_replay
        .try_record(&format!("id-jag:{}", provider.issuer), &claims.jti)
        .await
    {
        return Err(invalid_grant("Assertion was already used"));
    }

    let user_id = state
        .db
        .match_identity_provider_subject(&provider, &claims.sub, claims.email.as_deref())
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "ID-JAG: subject match failed");
            server_error()
        })?
        .ok_or_else(|| invalid_grant("No member of the organization matches this identity"))?;

    let refusals = state
        .db
        .mcp_client_org_refusals(
            user_id,
            &client.client_id,
            &client.source,
            &[provider.org_id],
        )
        .await
        .map_err(|_| server_error())?;
    if let Some(refusal) = refusals.first() {
        return Err(OAuthErrorResponse {
            error: "access_denied".to_string(),
            error_description: Some(
                mcp_client_policy::org_refusal_text(&refusal.reason).to_string(),
            ),
        });
    }

    let requested = req.scope.as_deref().or(claims.scope.as_deref());
    let access = access_for(requested, &provider.max_access);
    let grant = state
        .db
        .upsert_identity_provider_grant(&client.client_id, user_id, &provider, access)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "ID-JAG: grant upsert failed");
            server_error()
        })?;
    let user = state
        .db
        .get_user(user_id)
        .await
        .map_err(|_| server_error())?
        .ok_or_else(server_error)?;
    let access_token = grants::mint_access_token(state, &user, &grant, &mcp_resource)?;

    audit::emit(
        state.db.clone(),
        provider.org_id,
        Some(user_id),
        "auth.mcp_oauth.token",
        ip,
        serde_json::json!({
            "client_id": client.client_id,
            "grant_type": GRANT_TYPE,
            "identity_provider_id": provider.id.to_string(),
        }),
    );

    Ok(Json(OAuthTokenResponse {
        access_token,
        token_type: "Bearer".to_string(),
        scope: permissions::scope_for(&grant),
        expires_in: state.jwt_service.access_token_lifetime_secs(),
        refresh_token: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_is_the_lower_of_request_and_provider() {
        assert_eq!(access_for(None, "read_and_run"), "read_and_run");
        assert_eq!(access_for(Some("mcp"), "read_and_run"), "read_and_run");
        assert_eq!(access_for(Some("mcp:read"), "read_and_run"), "read_only");
        assert_eq!(access_for(Some("mcp"), "read_only"), "read_only");
        assert_eq!(access_for(None, "read_only"), "read_only");
    }

    #[test]
    fn only_mcp_scopes_are_accepted() {
        assert!(valid_scope("mcp"));
        assert!(valid_scope("mcp:read"));
        assert!(valid_scope("mcp mcp:read"));
        assert!(!valid_scope("openid mcp"));
    }
}
