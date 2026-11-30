//! Bind codes and refresh families to one resource. The existing persisted
//! scope is the authorization context: legacy `mcp` means the workspace;
//! `mcp@<canonical URL>` means one publication. The public scope stays `mcp`.
//! A refresh never replaces this stored context with a client supplied value.
use super::OAuthErrorResponse;

pub(crate) fn publication_path(resource: &str, issuer: &str) -> Option<(String, String)> {
    let suffix = resource.strip_prefix(&format!("{}/mcp/", issuer.trim_end_matches('/')))?;
    let (kind, id) = suffix.split_once('/')?;
    match kind {
        "applications" => {
            id.parse::<everruns_contracts::typed_id::ApplicationId>()
                .ok()?;
        }
        "work-chats" => {
            if !id.starts_with("appchan_")
                || id.len() != 40
                || !id[8..]
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            {
                return None;
            }
        }
        _ => return None,
    }
    Some((kind.into(), id.into()))
}

pub(super) fn validate(issuer: &str, resource: Option<&str>) -> Result<(), &'static str> {
    let root = format!("{}/mcp", issuer.trim_end_matches('/'));
    if resource.is_none_or(|r| r == root || publication_path(r, issuer).is_some()) {
        Ok(())
    } else {
        Err("Invalid MCP resource")
    }
}
pub(super) fn stored_scope(resource: Option<&str>, root: &str) -> String {
    resource
        .filter(|r| *r != root)
        .map(|r| format!("mcp@{r}"))
        .unwrap_or_else(|| "mcp".into())
}
pub(super) fn audience(scope: &str, root: &str) -> String {
    scope.strip_prefix("mcp@").unwrap_or(root).to_string()
}
pub(super) fn check_token_resource(
    issuer: &str,
    requested: Option<&str>,
    scope: &str,
) -> Result<(), OAuthErrorResponse> {
    let root = format!("{}/mcp", issuer.trim_end_matches('/'));
    let original = audience(scope, &root);
    if (scope != "mcp" && !scope.starts_with("mcp@"))
        || validate(issuer, Some(&original)).is_err()
        || requested.is_some_and(|r| r != original)
    {
        return Err(OAuthErrorResponse {
            error: "invalid_target".into(),
            error_description: Some("Resource differs from the original authorization".into()),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resource_is_canonical_and_cannot_escape_publication_or_issuer() {
        let issuer = "https://example.com";
        let app =
            "https://example.com/mcp/applications/application_0123456789abcdef0123456789abcdef";
        assert!(validate(issuer, Some(app)).is_ok());
        for invalid in [
            format!("{app}/../other"),
            format!("{app}?org=other"),
            app.replace("example.com", "attacker.com"),
            "https://example.com/mcp/work-chats/anything".into(),
        ] {
            assert!(validate(issuer, Some(&invalid)).is_err(), "{invalid}");
        }
        let scope = stored_scope(Some(app), "https://example.com/mcp");
        assert!(check_token_resource(issuer, None, &scope).is_ok());
        assert!(check_token_resource(issuer, Some(app), &scope).is_ok());
        assert!(check_token_resource(issuer, Some("https://example.com/mcp"), &scope).is_err());
        assert!(check_token_resource(issuer, Some(app), "mcp").is_err());
    }
}
