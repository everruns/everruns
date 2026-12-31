//! What a person grants a connected AI client: access level (`mcp` = read and
//! run, `mcp:read` = read only) and organizations, chosen on the consent page
//! (knowledge/integrations/mcp-connected-clients.md, "Permissions").
//!
//! Decisions:
//! - A client that asks for `mcp:read` gets read only; the person can lower a
//!   request, never raise it.
//! - The choice lives on the grant row. Tokens do not carry it: `/mcp` reads
//!   the grant on every request (through the grant guard's cache), so Manage
//!   and admin changes reach tokens already issued.
//! - An organization whose admins refuse the client is shown, unchecked and
//!   disabled, with the reason, so the person knows why it will not work
//!   there. Selecting it anyway is refused.
//! - The instance policy refuses a client before consent with its own page.
//!   No form is rendered, so there is nothing to approve.

use super::consent_page::escape_html;
use super::*;
use crate::auth::mcp_client_policy::org_refusal_text;
use crate::storage::{
    OAUTH_GRANT_ACCESS_READ_AND_RUN, OAUTH_GRANT_ACCESS_READ_ONLY, OAuthGrantRow,
};
use everruns_contracts::error_causes::LogFault as _;

/// The read-only scope.
pub(super) const SCOPE_READ: &str = "mcp:read";

/// True when the requested scope asks for read only: `mcp:read` without `mcp`.
pub(super) fn scope_requests_read_only(scope: &str) -> bool {
    let mut values = scope.split_whitespace();
    values.clone().any(|value| value == SCOPE_READ) && !values.any(|value| value == "mcp")
}

/// The scope a token response reports for a grant.
pub(super) fn scope_for(grant: &OAuthGrantRow) -> String {
    if grant.access == OAUTH_GRANT_ACCESS_READ_ONLY {
        SCOPE_READ.to_string()
    } else {
        default_scope()
    }
}

/// One of the person's organizations on the consent page.
pub(super) struct ConsentOrg {
    pub public_id: String,
    pub name: String,
    /// Why the organization refuses this client, if it does.
    pub refusal: Option<&'static str>,
}

/// The choices the consent page offers for the workspace `/mcp` resource.
pub(super) struct ConsentChoices {
    pub requested_read_only: bool,
    pub orgs: Vec<ConsentOrg>,
}

/// Build the choices: the person's organizations, each with the
/// organization's verdict on this client.
pub(super) async fn consent_choices(
    state: &McpOAuthState,
    user: &AuthUser,
    client: &OAuthClientRow,
    scope: &str,
) -> Result<ConsentChoices, AuthError> {
    let org_ids: Vec<i64> = user.organizations.iter().map(|org| org.org_id).collect();
    let refusals = state
        .db
        .mcp_client_org_refusals(user.id, &client.client_id, &client.source, &org_ids)
        .await
        .map_err(|error| {
            tracing::error!(error = %error.with_causes(), "MCP client org policy lookup failed");
            AuthError::internal("Failed to start authorization")
        })?;
    let orgs = user
        .organizations
        .iter()
        .map(|org| ConsentOrg {
            public_id: org.public_id.clone(),
            name: org.name.clone(),
            refusal: refusals
                .iter()
                .find(|refusal| refusal.org_id == org.org_id)
                .map(|refusal| org_refusal_text(&refusal.reason)),
        })
        .collect();
    Ok(ConsentChoices {
        requested_read_only: scope_requests_read_only(scope),
        orgs,
    })
}

/// The access and organizations section of the consent form.
pub(super) fn render_choices(choices: &ConsentChoices) -> String {
    let read_and_run = if choices.requested_read_only {
        // Asked for read only: the person may not raise it.
        String::new()
    } else {
        r#"<label class="opt"><input type="radio" name="access" value="read_and_run" checked><span><b>Read and run</b><span class="d">Read and change data, run agents and send messages. Runs can incur costs.</span></span></label>"#.to_string()
    };
    let read_only_checked = if choices.requested_read_only {
        " checked"
    } else {
        ""
    };
    let requested = if choices.requested_read_only {
        r#"<p class="hint">The client asked for read-only access.</p>"#
    } else {
        ""
    };
    let orgs = choices
        .orgs
        .iter()
        .map(|org| match org.refusal {
            Some(reason) => format!(
                r#"<label class="org off"><input type="checkbox" disabled><span>{name} <span class="tag">Blocked</span><span class="why">{reason}</span></span></label>"#,
                name = escape_html(&org.name),
            ),
            None => format!(
                r#"<label class="org"><input type="checkbox" name="org" value="{id}" checked><span>{name}</span></label>"#,
                id = escape_html(&org.public_id),
                name = escape_html(&org.name),
            ),
        })
        .collect::<String>();
    format!(
        r#"<h2>Access</h2>
      {requested}
      <div class="choice">
        {read_and_run}
        <label class="opt"><input type="radio" name="access" value="read_only"{read_only_checked}><span><b>Read only</b><span class="d">List and read agents, sessions, files and history. Cannot change anything, run agents or send messages.</span></span></label>
      </div>
      <h2>Organizations</h2>
      <div class="choice">
        <label class="opt"><input type="radio" name="org_scope" value="all" checked><span><b>All my organizations</b><span class="d">Including organizations you join later, unless their admins block this client.</span></span></label>
        <label class="opt"><input type="radio" name="org_scope" value="selected"><span><b>Selected organizations</b><span class="orgs">{orgs}</span></span></label>
      </div>"#
    )
}

/// Styles for [`render_choices`] and the refusal page, appended to the
/// consent page's stylesheet.
pub(super) const CHOICE_STYLES: &str = r#"
.choice { display: grid; gap: 8px; margin: 0 0 24px; }
.opt { display: flex; gap: 12px; padding: 12px 14px; border: 1px solid #e5e5e5; background: #fff; cursor: pointer; }
.opt:has(input:checked) { border-color: #0a1636; background: #f4f6fb; }
.opt input { margin-top: 3px; accent-color: #0a1636; }
.opt b { display: block; font-weight: 650; font-size: 14px; margin-bottom: 2px; }
.opt .d { display: block; color: #555; font-size: 13px; line-height: 1.4; }
.orgs { display: grid; gap: 6px; margin-top: 8px; }
.org { display: flex; gap: 10px; align-items: flex-start; font-size: 14px; }
.org input { accent-color: #0a1636; margin-top: 3px; }
.org.off { color: #888; }
.org .why { display: block; color: #8a3b12; font-size: 12.5px; }
.tag { font-size: 11px; font-weight: 650; text-transform: uppercase; padding: 1px 6px; border: 1px solid #d4a43a; color: #4f3700; background: rgba(212, 164, 58, 0.12); margin-left: 6px; }
.hint { margin: -4px 0 10px; color: #555; font-size: 13px; }
.reason { margin: 0 0 24px; padding: 14px 16px; border-left: 3px solid #b42318; background: #fdf3f2; font-size: 14px; line-height: 1.5; }
"#;

/// What the person chose: access and allowed organizations (`None` = all).
pub(super) struct ConsentDecision {
    pub access: &'static str,
    pub allowed_org_ids: Option<Vec<i64>>,
}

/// Read the person's choice from the consent form. A missing choice (an older
/// page still open during a deploy) means today's default: read and run, all
/// organizations, unless the client asked for read only.
pub(super) async fn decide(
    state: &McpOAuthState,
    user: &AuthUser,
    client_id: &str,
    scope: &str,
    form: &OAuthAuthorizeConfirmForm,
) -> Result<ConsentDecision, AuthError> {
    let access = if scope_requests_read_only(scope) || form.access.as_deref() == Some("read_only") {
        OAUTH_GRANT_ACCESS_READ_ONLY
    } else {
        OAUTH_GRANT_ACCESS_READ_AND_RUN
    };
    if form.org_scope.as_deref() != Some("selected") {
        return Ok(ConsentDecision {
            access,
            allowed_org_ids: None,
        });
    }
    let mut allowed = Vec::new();
    for public_id in &form.org {
        let org = user
            .organizations
            .iter()
            .find(|org| &org.public_id == public_id)
            .ok_or_else(|| AuthError::bad_request("Unknown organization"))?;
        if !allowed.contains(&org.org_id) {
            allowed.push(org.org_id);
        }
    }
    if allowed.is_empty() {
        return Err(AuthError::bad_request(
            "Choose at least one organization, or All my organizations",
        ));
    }
    let client = state
        .db
        .get_oauth_client_by_client_id(client_id)
        .await
        .log_fault("get oauth client by client id")
        .map_err(|_| AuthError::internal("Failed to record authorization"))?
        .ok_or_else(|| AuthError::unauthorized("Invalid client_id"))?;
    let refused = state
        .db
        .mcp_client_org_refusals(user.id, client_id, &client.source, &allowed)
        .await
        .log_fault("mcp client org refusals")
        .map_err(|_| AuthError::internal("Failed to record authorization"))?;
    if !refused.is_empty() {
        return Err(AuthError::bad_request(
            "An organization you selected does not accept this client",
        ));
    }
    Ok(ConsentDecision {
        access,
        allowed_org_ids: Some(allowed),
    })
}

/// The page shown instead of consent when the instance policy refuses the
/// client. Its only action returns the person to the client with
/// `access_denied`.
pub(super) fn render_client_refused_page(
    query: &OAuthAuthorizeQuery,
    client: &OAuthClientRow,
    reason: &str,
    issuer: &str,
    base_style: &str,
) -> String {
    let back_url = build_oauth_redirect_url(
        &query.redirect_uri,
        &[
            ("error", "access_denied"),
            ("error_description", "client not allowed on this server"),
            ("state", &query.state),
            ("iss", issuer),
        ],
    )
    .unwrap_or_else(|_| "#".to_string());
    let (logo, identity, _) = super::consent_page::render_client_identity(client);
    let redirect_host = url::Url::parse(&query.redirect_uri)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_default();
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Client not allowed</title>
  <style>{base_style}{CHOICE_STYLES}.header {{ border-top-color: #b42318; }}</style>
</head>
<body>
  <main class="shell">
    <section class="header">
      <p class="eyebrow">Everruns MCP OAuth</p>
      <div class="client-head">{logo}<h1>This client can't connect</h1></div>
      <p class="client"><strong>{name}</strong> asked to use Everruns.</p>
      {identity}
    </section>
    <section class="content">
      <p class="reason">{reason} Ask your administrator to approve it, or use a client that publishes a metadata document.</p>
      <div class="summary">
        <div class="field"><span class="field-label">Client ID</span><span class="field-value">{client_id}</span></div>
        <div class="field"><span class="field-label">Redirect host</span><span class="field-value">{redirect_host}</span></div>
      </div>
      <div class="actions"><a class="cancel" href="{back_url}">Back to the client</a></div>
    </section>
  </main>
</body>
</html>"#,
        name = escape_html(&client.client_name),
        reason = escape_html(reason),
        client_id = escape_html(&client.client_id),
        redirect_host = escape_html(&redirect_host),
        back_url = escape_html(&back_url),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choices(requested_read_only: bool) -> ConsentChoices {
        ConsentChoices {
            requested_read_only,
            orgs: vec![
                ConsentOrg {
                    public_id: "org_a".into(),
                    name: "<Acme>".into(),
                    refusal: None,
                },
                ConsentOrg {
                    public_id: "org_b".into(),
                    name: "Beta".into(),
                    refusal: Some("Blocked by an admin"),
                },
            ],
        }
    }

    #[test]
    fn read_only_is_requested_only_by_mcp_read_alone() {
        assert!(scope_requests_read_only("mcp:read"));
        assert!(!scope_requests_read_only("mcp"));
        assert!(!scope_requests_read_only("mcp mcp:read"));
        assert!(!scope_requests_read_only(""));
    }

    #[test]
    fn a_full_request_offers_both_accesses_and_refused_orgs_are_disabled() {
        let html = render_choices(&choices(false));
        assert!(html.contains(r#"value="read_and_run" checked"#));
        assert!(html.contains(r#"value="read_only">"#));
        assert!(html.contains("&lt;Acme&gt;"));
        assert!(html.contains(r#"name="org" value="org_a" checked"#));
        // A refused organization cannot be ticked and says why.
        assert!(!html.contains(r#"value="org_b""#));
        assert!(html.contains("Blocked by an admin"));
    }

    #[test]
    fn a_read_only_request_cannot_be_raised() {
        let html = render_choices(&choices(true));
        assert!(!html.contains("read_and_run"));
        assert!(html.contains(r#"value="read_only" checked"#));
        assert!(html.contains("asked for read-only access"));
    }
}
