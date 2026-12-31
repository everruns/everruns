// Client ID Metadata Documents (CIMD) on the MCP authorization server.
//
// Spec: knowledge/integrations/mcp.md, "Client ID Metadata Documents".
//
// Decisions:
// - Any HTTPS client URL may act as a client, like DCR, which lets anyone
//   register: CIMD proves control of a URL, not trustworthiness. The consent
//   page shows the document's host as the verified identity next to the
//   self-declared name, which is what tells Claude apart from a lookalike.
// - The fetch is the core SSRF-safe pinned client: HTTPS only, public
//   addresses only (checked after DNS, pinned for the connection), no
//   redirects, 5 kB cap, 5 s timeout. THREAT[TM-MCP-018].
// - The document is cached as the client's `oauth_clients` row (source
//   `metadata_document`), so codes, grants and refresh tokens keep keying on
//   `client_id`. Authorization re-fetches a row older than DOCUMENT_TTL; the
//   token endpoint uses the row the consent was given under and never fetches
//   the document (it may fetch the client's JWKS for `private_key_jwt`).
// - A document can never take over a dynamically registered client: DCR ids
//   are `mcp_client_<hex>`, never URLs, and the upsert refuses a non-CIMD row.
// - Logos are fetched once per logo URL (128 kB cap, raster images or SVG by
//   magic bytes) and stored as a `data:` URL, so consent and settings pages
//   never load third-party images (CSP `img-src 'self' data:`), and the
//   client never learns who looked at its logo.

use everruns_contracts::error_causes::WithCauses as _;
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use chrono::{Duration, Utc};
use everruns_core::channel_auth::{ChannelAuthVerifier, JwkSet};
use everruns_core::mcp::oauth::{
    ClientMetadataAuthMethod, ClientMetadataDocument, MAX_CLIENT_METADATA_DOCUMENT_BYTES,
    validate_client_metadata_url,
};

use crate::channels::poppy::client::{Audience, Client, check_assertion};
use crate::storage::{
    OAuthClientDisplay, OAuthClientRow, StorageBackend, UpsertOAuthMetadataClientRow,
};

/// Re-fetch a cached document older than this on the next authorization.
const DOCUMENT_TTL: Duration = Duration::hours(1);
/// Largest logo kept.
const MAX_LOGO_BYTES: usize = 128 * 1024;
/// `client_assertion_type` for RFC 7523 JWT client authentication.
pub(super) const JWT_BEARER_ASSERTION: &str =
    "urn:ietf:params:oauth:client-assertion-type:jwt-bearer";

/// What a fetch returned.
pub struct FetchedResource {
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

/// Fetches public resources clients publish about themselves: metadata
/// documents, JWKS and logos. Swappable so tests need no network.
#[async_trait]
pub trait ClientDocumentFetcher: Send + Sync {
    /// GET `url` (HTTPS, public address, no redirects), at most `max_bytes`.
    async fn fetch(
        &self,
        url: &str,
        max_bytes: usize,
        accept: &str,
    ) -> anyhow::Result<FetchedResource>;
}

/// The production fetcher: the core SSRF-safe pinned client.
#[derive(Clone, Default)]
pub struct SafeClientDocumentFetcher(ChannelAuthVerifier);

#[async_trait]
impl ClientDocumentFetcher for SafeClientDocumentFetcher {
    async fn fetch(
        &self,
        url: &str,
        max_bytes: usize,
        accept: &str,
    ) -> anyhow::Result<FetchedResource> {
        let (content_type, body) = self
            .0
            .public_bytes(url, max_bytes, accept)
            .await
            .map_err(|e| anyhow::anyhow!("fetch failed: {e:?}"))?;
        Ok(FetchedResource { content_type, body })
    }
}

/// Why a metadata-document client could not be resolved.
#[derive(Debug)]
pub(super) enum ResolveError {
    /// The document could not be fetched or is not a valid client document.
    InvalidDocument(String),
    /// Storage failed.
    Storage,
}

/// Whether `client_id` is a Client ID Metadata Document URL.
pub(super) fn is_metadata_url(client_id: &str) -> bool {
    validate_client_metadata_url(client_id).is_ok()
}

/// The client row for an authorization request: registered clients from the
/// database, metadata-document clients from their (re-)fetched document.
pub(super) async fn resolve_for_authorize(
    db: &Arc<StorageBackend>,
    fetcher: &Arc<dyn ClientDocumentFetcher>,
    client_id: &str,
) -> Result<Option<OAuthClientRow>, ResolveError> {
    let cached = db
        .get_oauth_client_by_client_id(client_id)
        .await
        .map_err(|e| {
            tracing::error!(error = %e.with_causes(), "Failed to look up OAuth client");
            ResolveError::Storage
        })?;
    if !is_metadata_url(client_id) {
        return Ok(cached);
    }
    if let Some(row) = &cached
        && (!row.is_metadata_document()
            || row
                .metadata_fetched_at
                .is_some_and(|at| Utc::now() - at < DOCUMENT_TTL))
    {
        let row = row.clone();
        spawn_logo_fetch(db.clone(), fetcher.clone(), &row);
        return Ok(Some(row));
    }
    let document = fetch_document(fetcher.as_ref(), client_id).await?;
    let auth_method = document
        .auth_method()
        .map_err(|e| ResolveError::InvalidDocument(e.to_string()))?;
    let row = db
        .upsert_oauth_metadata_client(UpsertOAuthMetadataClientRow {
            client_id: client_id.to_string(),
            client_name: document.display_name(),
            redirect_uris: serde_json::to_value(&document.redirect_uris)
                .unwrap_or_else(|_| serde_json::json!([])),
            display: OAuthClientDisplay {
                client_uri: document.client_uri.clone(),
                logo_uri: document.logo_uri.clone(),
                tos_uri: document.tos_uri.clone(),
                policy_uri: document.policy_uri.clone(),
            },
            token_endpoint_auth_method: auth_method.as_str().to_string(),
            jwks_uri: document.jwks_uri.clone(),
            jwks: document.jwks.clone(),
        })
        .await
        .map_err(|e| {
            tracing::error!(error = %e.with_causes(), "Failed to cache OAuth client metadata document");
            ResolveError::Storage
        })?;
    if let Some(row) = &row {
        spawn_logo_fetch(db.clone(), fetcher.clone(), row);
    }
    Ok(row)
}

async fn fetch_document(
    fetcher: &dyn ClientDocumentFetcher,
    client_id: &str,
) -> Result<ClientMetadataDocument, ResolveError> {
    let fetched = fetcher
        .fetch(
            client_id,
            MAX_CLIENT_METADATA_DOCUMENT_BYTES,
            "application/json",
        )
        .await
        .map_err(|e| {
            tracing::warn!(client_id, error = %e.with_causes(), "MCP OAuth: client metadata document unavailable");
            ResolveError::InvalidDocument("client metadata document could not be fetched".into())
        })?;
    let value: serde_json::Value = serde_json::from_slice(&fetched.body).map_err(|_| {
        ResolveError::InvalidDocument("client metadata document is not JSON".into())
    })?;
    ClientMetadataDocument::parse(client_id, &value).map_err(|e| {
        tracing::warn!(client_id, error = %e.with_causes(), "MCP OAuth: invalid client metadata document");
        ResolveError::InvalidDocument(e.to_string())
    })
}

/// Fetch and cache the client's logo in the background when it has a logo
/// URL and no cached image for it. Failures leave the client without a logo.
pub(super) fn spawn_logo_fetch(
    db: Arc<StorageBackend>,
    fetcher: Arc<dyn ClientDocumentFetcher>,
    row: &OAuthClientRow,
) {
    let (Some(logo_uri), None) = (row.logo_uri.clone(), row.logo_data_url.as_ref()) else {
        return;
    };
    let client_id = row.client_id.clone();
    tokio::spawn(async move {
        match fetch_logo(fetcher.as_ref(), &logo_uri).await {
            Some(data_url) => {
                if let Err(e) = db
                    .set_oauth_client_logo(&client_id, &logo_uri, &data_url)
                    .await
                {
                    tracing::warn!(error = %e.with_causes(), "MCP OAuth: failed to cache client logo");
                }
            }
            None => tracing::debug!(client_id, "MCP OAuth: client logo unavailable"),
        }
    });
}

/// The logo at `logo_uri` as a `data:` URL, when it is a supported image.
pub(super) async fn fetch_logo(
    fetcher: &dyn ClientDocumentFetcher,
    logo_uri: &str,
) -> Option<String> {
    let fetched = fetcher
        .fetch(logo_uri, MAX_LOGO_BYTES, "image/*")
        .await
        .ok()?;
    let mime = image_mime(&fetched.body, fetched.content_type.as_deref())?;
    Some(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&fetched.body)
    ))
}

/// The image type, decided by the bytes, never by the declared type alone.
fn image_mime(body: &[u8], content_type: Option<&str>) -> Option<&'static str> {
    if body.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if body.starts_with(b"\xFF\xD8\xFF") {
        return Some("image/jpeg");
    }
    if body.starts_with(b"GIF87a") || body.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if body.len() > 12 && &body[..4] == b"RIFF" && &body[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if body.starts_with(&[0, 0, 1, 0]) {
        return Some("image/x-icon");
    }
    // SVG inside <img> cannot run script or load resources, so it is safe to
    // show; require both the declared type and an SVG root.
    let declared_svg = content_type.is_some_and(|ct| ct.starts_with("image/svg+xml"));
    let text = std::str::from_utf8(body).ok()?.trim_start();
    if declared_svg
        && (text.starts_with("<svg") || text.starts_with("<?xml"))
        && text.contains("<svg")
    {
        return Some("image/svg+xml");
    }
    None
}

/// Check a `private_key_jwt` client assertion (RFC 7523 §2.2) for a
/// metadata-document client: signed by a key from its JWKS, `iss` and `sub`
/// the `client_id`, `aud` the token endpoint or issuer, short-lived, and its
/// `jti` used once. Returns the `jti` for the caller's replay check.
pub(super) async fn verify_client_assertion(
    fetcher: &dyn ClientDocumentFetcher,
    client: &OAuthClientRow,
    assertion: &str,
    audiences: &[&str],
) -> Result<String, &'static str> {
    let jwks = match (&client.jwks, &client.jwks_uri) {
        (Some(keys), _) => serde_json::from_value::<JwkSet>(keys.clone())
            .map_err(|_| "client keys are unusable")?,
        (None, Some(uri)) => {
            let fetched = fetcher
                .fetch(uri, 64 * 1024, "application/json")
                .await
                .map_err(|_| "client keys could not be fetched")?;
            serde_json::from_slice::<JwkSet>(&fetched.body)
                .map_err(|_| "client keys are unusable")?
        }
        (None, None) => return Err("client has no keys"),
    };
    let client = Client {
        client_id: client.client_id.clone(),
        name: None,
        jwks,
    };
    let checked = check_assertion(
        assertion,
        &client,
        Audience::AnyOf(audiences),
        Utc::now().timestamp(),
    )
    .map_err(|_| "invalid client assertion")?;
    if checked.subject != client.client_id {
        return Err("client assertion subject must be the client_id");
    }
    Ok(checked.jti)
}

/// The method a client row authenticates with at the token endpoint.
pub(super) fn auth_method(client: &OAuthClientRow) -> Option<ClientMetadataAuthMethod> {
    match client.token_endpoint_auth_method.as_str() {
        "none" => Some(ClientMetadataAuthMethod::None),
        "private_key_jwt" => Some(ClientMetadataAuthMethod::PrivateKeyJwt),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_are_recognized_by_their_bytes() {
        assert_eq!(
            image_mime(b"\x89PNG\r\n\x1a\nrest", None),
            Some("image/png")
        );
        assert_eq!(
            image_mime(b"\xFF\xD8\xFF\xE0", Some("text/html")),
            Some("image/jpeg")
        );
        assert_eq!(image_mime(b"GIF89a....", None), Some("image/gif"));
        assert_eq!(
            image_mime(b"RIFF\0\0\0\0WEBPVP8 ", None),
            Some("image/webp")
        );
        assert_eq!(
            image_mime(
                b"<svg xmlns='http://www.w3.org/2000/svg'/>",
                Some("image/svg+xml")
            ),
            Some("image/svg+xml")
        );
        // An SVG must be declared as one; HTML is never an image.
        assert_eq!(image_mime(b"<svg/>", Some("text/html")), None);
        assert_eq!(image_mime(b"<html><script>", Some("image/png")), None);
    }

    #[test]
    fn only_document_urls_are_metadata_clients() {
        assert!(is_metadata_url(
            "https://claude.ai/oauth/mcp-oauth-client-metadata"
        ));
        assert!(!is_metadata_url("mcp_client_abc"));
        assert!(!is_metadata_url("http://claude.ai/oauth/client.json"));
        assert!(!is_metadata_url("https://claude.ai/"));
    }
}
