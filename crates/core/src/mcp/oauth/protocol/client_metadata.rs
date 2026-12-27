//! Client ID Metadata Documents (CIMD, draft-ietf-oauth-client-id-metadata-document;
//! MCP authorization `2025-11-25` and later).
//!
//! A client identifies itself with an HTTPS URL as its `client_id`. The JSON
//! document at that URL carries what dynamic registration would have sent:
//! name, logo, links, redirect URIs and how it authenticates at the token
//! endpoint. One type serves both directions:
//!
//! - a host acting as an OAuth **client** builds one with
//!   [`ClientMetadataDocument::public_client`] and publishes it;
//! - an **authorization server** that fetched one checks it with
//!   [`ClientMetadataDocument::parse`] before trusting any field.
//!
//! Decisions:
//! - Identity is the exact `client_id` string. The document must repeat it
//!   byte for byte; nothing is normalized, so two spellings are two clients.
//! - Shared secrets are refused (`client_secret_*` methods, a `client_secret`
//!   field): anyone can read the document, so a secret in it is not a secret.
//!   Clients authenticate with `none` (PKCE only) or `private_key_jwt`.
//! - Display fields (`logo_uri`, `client_uri`, `tos_uri`, `policy_uri`) that
//!   are not HTTPS are dropped, not fatal: a bad logo URL should not lock a
//!   client out. `jwks_uri`, which carries trust, must be HTTPS or the
//!   document is rejected.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use super::{OAuthError, Result, validate_client_metadata_url};

/// Largest document an authorization server should accept. The draft suggests
/// about 5 kB; real documents (Claude, ChatGPT, Codex, VS Code) are under 1 kB.
pub const MAX_CLIENT_METADATA_DOCUMENT_BYTES: usize = 5 * 1024;

/// Longest `client_name` kept; longer names are cut, not refused.
const MAX_CLIENT_NAME_CHARS: usize = 255;

/// How a metadata-document client authenticates at the token endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientMetadataAuthMethod {
    /// Public client: PKCE alone (`none`).
    None,
    /// Signed JWT assertion (RFC 7523) with a key from `jwks_uri` or `jwks`.
    PrivateKeyJwt,
}

impl ClientMetadataAuthMethod {
    /// The registered OAuth name of the method.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::PrivateKeyJwt => "private_key_jwt",
        }
    }
}

/// A Client ID Metadata Document.
///
/// Field names and meaning follow RFC 7591 client metadata. Unknown fields are
/// ignored when parsing and never emitted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClientMetadataDocument {
    /// The URL the document is served at, exactly.
    pub client_id: String,
    /// Human-readable name. Self-declared: show it next to the `client_id` host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_name: Option<String>,
    /// Home page of the client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_uri: Option<String>,
    /// Logo image URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo_uri: Option<String>,
    /// Terms of service URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tos_uri: Option<String>,
    /// Privacy policy URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_uri: Option<String>,
    /// Contacts for the people responsible for the client.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contacts: Vec<String>,
    /// Redirect URIs an authorization request may use, compared exactly.
    #[serde(default)]
    pub redirect_uris: Vec<String>,
    /// Grant types the client uses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grant_types: Vec<String>,
    /// Response types the client uses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub response_types: Vec<String>,
    /// `none` or `private_key_jwt`. Absent means `none`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_endpoint_auth_method: Option<String>,
    /// `native` or `web`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_type: Option<String>,
    /// Scopes the client may ask for, space-delimited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// Where the client's public keys are, for `private_key_jwt`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jwks_uri: Option<String>,
    /// The client's public keys inline, for `private_key_jwt`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jwks: Option<Value>,
    /// Stable identifier of the client software.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub software_id: Option<String>,
    /// Version of the client software.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub software_version: Option<String>,
}

impl ClientMetadataDocument {
    /// A public client (PKCE, no client authentication) using the authorization
    /// code and refresh token grants. Publish it at `client_id`.
    pub fn public_client(
        client_id: impl Into<String>,
        client_name: impl Into<String>,
        redirect_uris: Vec<String>,
    ) -> Self {
        Self {
            client_id: client_id.into(),
            client_name: Some(client_name.into()),
            client_uri: None,
            logo_uri: None,
            tos_uri: None,
            policy_uri: None,
            contacts: Vec::new(),
            redirect_uris,
            grant_types: vec!["authorization_code".into(), "refresh_token".into()],
            response_types: vec!["code".into()],
            token_endpoint_auth_method: Some("none".into()),
            application_type: Some("web".into()),
            scope: None,
            jwks_uri: None,
            jwks: None,
            software_id: None,
            software_version: None,
        }
    }

    /// Check a document fetched from `client_id`.
    ///
    /// Fails when the URL is not a valid client identifier, the document does
    /// not name itself exactly, has no redirect URIs, uses a shared secret, or
    /// asks for `private_key_jwt` without exactly one HTTPS key source.
    /// Non-HTTPS display links are dropped and `client_name` is cleaned.
    pub fn parse(client_id: &str, document: &Value) -> Result<Self> {
        validate_client_metadata_url(client_id)?;
        let malformed = |message: &str| OAuthError::Malformed {
            what: "client metadata document",
            message: message.to_string(),
        };
        if !document.is_object() {
            return Err(malformed("not a JSON object"));
        }
        if document.get("client_secret").is_some()
            || document.get("client_secret_expires_at").is_some()
        {
            return Err(malformed("a public document cannot carry a client secret"));
        }
        let mut doc: Self = serde_json::from_value(document.clone())
            .map_err(|_| malformed("fields have the wrong types"))?;
        if doc.client_id != client_id {
            return Err(malformed("client_id does not match the document URL"));
        }
        if doc.redirect_uris.is_empty() {
            return Err(malformed("redirect_uris is empty"));
        }
        if doc.redirect_uris.iter().any(|uri| Url::parse(uri).is_err()) {
            return Err(malformed("a redirect URI is not an absolute URL"));
        }
        match doc.auth_method()? {
            ClientMetadataAuthMethod::None => {}
            ClientMetadataAuthMethod::PrivateKeyJwt => match (&doc.jwks_uri, &doc.jwks) {
                (Some(uri), None) if is_https(uri) => {}
                (None, Some(keys)) if keys.get("keys").is_some_and(Value::is_array) => {}
                _ => {
                    return Err(malformed(
                        "private_key_jwt needs exactly one of an HTTPS jwks_uri or jwks",
                    ));
                }
            },
        }
        if doc.jwks_uri.as_deref().is_some_and(|uri| !is_https(uri)) {
            return Err(malformed("jwks_uri must be HTTPS"));
        }
        if !doc.response_types.is_empty() && !doc.response_types.iter().any(|t| t == "code") {
            return Err(malformed("response_types does not include code"));
        }
        if !doc.grant_types.is_empty() && !doc.grant_types.iter().any(|t| t == "authorization_code")
        {
            return Err(malformed("grant_types does not include authorization_code"));
        }
        for link in [
            &mut doc.client_uri,
            &mut doc.logo_uri,
            &mut doc.tos_uri,
            &mut doc.policy_uri,
        ] {
            if link.as_deref().is_some_and(|uri| !is_https(uri)) {
                *link = None;
            }
        }
        doc.client_name = doc.client_name.as_deref().and_then(clean_name);
        Ok(doc)
    }

    /// The token endpoint authentication method the document declares.
    pub fn auth_method(&self) -> Result<ClientMetadataAuthMethod> {
        match self.token_endpoint_auth_method.as_deref() {
            None | Some("none") => Ok(ClientMetadataAuthMethod::None),
            Some("private_key_jwt") => Ok(ClientMetadataAuthMethod::PrivateKeyJwt),
            Some(_) => Err(OAuthError::Malformed {
                what: "client metadata document",
                message: "token_endpoint_auth_method must be none or private_key_jwt".into(),
            }),
        }
    }

    /// The name to show: `client_name`, or the `client_id` host when absent.
    pub fn display_name(&self) -> String {
        self.client_name.clone().unwrap_or_else(|| {
            Url::parse(&self.client_id)
                .ok()
                .and_then(|url| url.host_str().map(str::to_string))
                .unwrap_or_else(|| self.client_id.clone())
        })
    }
}

fn is_https(uri: &str) -> bool {
    Url::parse(uri).is_ok_and(|url| url.scheme() == "https" && url.host_str().is_some())
}

/// Trim, drop control characters and cap the length; `None` when empty.
fn clean_name(name: &str) -> Option<String> {
    let cleaned: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_CLIENT_NAME_CHARS)
        .collect();
    let cleaned = cleaned.trim();
    (!cleaned.is_empty()).then(|| cleaned.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "https://client.example.com/oauth/client.json";

    fn base() -> Value {
        json!({
            "client_id": ID,
            "client_name": "Example",
            "redirect_uris": ["https://client.example.com/callback"],
            "logo_uri": "https://client.example.com/logo.png",
            "client_uri": "https://client.example.com/",
            "token_endpoint_auth_method": "none",
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"]
        })
    }

    #[test]
    fn parses_a_public_client_with_display_fields() {
        let doc = ClientMetadataDocument::parse(ID, &base()).unwrap();
        assert_eq!(doc.display_name(), "Example");
        assert_eq!(
            doc.logo_uri.as_deref(),
            Some("https://client.example.com/logo.png")
        );
        assert_eq!(doc.auth_method().unwrap(), ClientMetadataAuthMethod::None);
    }

    #[test]
    fn real_world_documents_parse() {
        // Shapes published by Claude, ChatGPT and Codex in December 2026.
        for (id, doc) in [
            (
                "https://claude.ai/oauth/mcp-oauth-client-metadata",
                json!({"client_id":"https://claude.ai/oauth/mcp-oauth-client-metadata","client_name":"Claude","client_uri":"https://claude.ai","redirect_uris":["https://claude.ai/api/mcp/auth_callback"],"grant_types":["authorization_code","refresh_token","urn:ietf:params:oauth:grant-type:jwt-bearer"],"response_types":["code"],"token_endpoint_auth_method":"none"}),
            ),
            (
                "https://chatgpt.com/oauth/client.json",
                json!({"client_id":"https://chatgpt.com/oauth/client.json","client_uri":"https://chatgpt.com/","client_ip_ranges_uri":"https://openai.com/chatgpt-connectors-oauth.json","redirect_uris":["https://chatgpt.com/connector_platform_oauth_redirect"],"client_name":"ChatGPT","logo_uri":"https://persistent.oaistatic.com/sonic/misc/openai-logo.png","token_endpoint_auth_method":"private_key_jwt","token_endpoint_auth_methods_supported":["none","private_key_jwt"],"grant_types":["authorization_code","refresh_token","urn:ietf:params:oauth:grant-type:jwt-bearer"],"response_types":["code"],"token_endpoint_auth_signing_alg":"RS256","jwks_uri":"https://chatgpt.com/oauth/jwks.json"}),
            ),
            (
                "https://chatgpt.com/oauth/codex/client.json",
                json!({"client_id":"https://chatgpt.com/oauth/codex/client.json","client_uri":"https://chatgpt.com/codex","application_type":"native","redirect_uris":["http://127.0.0.1/callback","http://localhost/callback"],"token_endpoint_auth_method":"none","grant_types":["authorization_code","refresh_token"],"response_types":["code"],"client_name":"Codex","logo_uri":"https://persistent.oaistatic.com/sonic/misc/openai-logo.png"}),
            ),
        ] {
            let parsed = ClientMetadataDocument::parse(id, &doc).unwrap();
            assert_eq!(parsed.client_id, id);
        }
    }

    #[test]
    fn identity_must_match_exactly() {
        let mut doc = base();
        doc["client_id"] = json!("https://client.example.com/oauth/client.json?x=1");
        assert!(ClientMetadataDocument::parse(ID, &doc).is_err());
        assert!(
            ClientMetadataDocument::parse("http://client.example.com/c.json", &base()).is_err()
        );
        assert!(ClientMetadataDocument::parse("https://client.example.com/", &base()).is_err());
    }

    #[test]
    fn shared_secrets_are_refused() {
        let mut doc = base();
        doc["token_endpoint_auth_method"] = json!("client_secret_post");
        assert!(ClientMetadataDocument::parse(ID, &doc).is_err());
        let mut doc = base();
        doc["client_secret"] = json!("s3cret");
        assert!(ClientMetadataDocument::parse(ID, &doc).is_err());
    }

    #[test]
    fn private_key_jwt_needs_one_https_key_source() {
        let mut doc = base();
        doc["token_endpoint_auth_method"] = json!("private_key_jwt");
        assert!(ClientMetadataDocument::parse(ID, &doc).is_err());
        doc["jwks_uri"] = json!("http://client.example.com/jwks.json");
        assert!(ClientMetadataDocument::parse(ID, &doc).is_err());
        doc["jwks_uri"] = json!("https://client.example.com/jwks.json");
        assert!(ClientMetadataDocument::parse(ID, &doc).is_ok());
        doc["jwks"] = json!({"keys": []});
        assert!(ClientMetadataDocument::parse(ID, &doc).is_err());
    }

    #[test]
    fn redirects_and_grants_are_checked() {
        let mut doc = base();
        doc["redirect_uris"] = json!([]);
        assert!(ClientMetadataDocument::parse(ID, &doc).is_err());
        let mut doc = base();
        doc["grant_types"] = json!(["client_credentials"]);
        assert!(ClientMetadataDocument::parse(ID, &doc).is_err());
        let mut doc = base();
        doc["response_types"] = json!(["token"]);
        assert!(ClientMetadataDocument::parse(ID, &doc).is_err());
    }

    #[test]
    fn bad_display_links_are_dropped_and_name_cleaned() {
        let mut doc = base();
        doc["logo_uri"] = json!("javascript:alert(1)");
        doc["tos_uri"] = json!("http://client.example.com/tos");
        doc["client_name"] = json!("  Evil\u{0007}Name  ");
        let parsed = ClientMetadataDocument::parse(ID, &doc).unwrap();
        assert_eq!(parsed.logo_uri, None);
        assert_eq!(parsed.tos_uri, None);
        assert_eq!(parsed.client_name.as_deref(), Some("EvilName"));
        doc["client_name"] = json!("   ");
        let parsed = ClientMetadataDocument::parse(ID, &doc).unwrap();
        assert_eq!(parsed.display_name(), "client.example.com");
    }

    #[test]
    fn a_published_public_client_parses_back() {
        let doc = ClientMetadataDocument::public_client(
            ID,
            "Example",
            vec!["https://client.example.com/cb".into()],
        );
        let value = serde_json::to_value(&doc).unwrap();
        assert_eq!(ClientMetadataDocument::parse(ID, &value).unwrap(), doc);
    }
}
