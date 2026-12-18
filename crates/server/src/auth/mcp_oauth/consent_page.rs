//! The consent page an MCP client's sign-in lands on: who is asking (name,
//! logo, verified host or self-declared label, links), which account is signed
//! in, and what access is granted. Split out of `mod.rs` (file-size guard).

use super::*;

/// "Not you?" row under "Signed in as". Hidden when account switching is
/// impossible (e.g. single-identity setups), since the link just returns here.
pub(super) fn switch_account_row(user_name: &str, switch_url: Option<&str>) -> String {
    match switch_url {
        Some(url) => format!(
            "<div class=\"switch-account\">Not {user_name}? <a href=\"{url}\">Switch account</a></div>",
            user_name = escape_html(user_name),
            url = escape_html(url),
        ),
        None => String::new(),
    }
}

/// Identity, logo and links of the client, for the consent page header.
pub(super) fn render_client_identity(client: &OAuthClientRow) -> (String, String, String) {
    let logo = client
        .logo_data_url
        .as_deref()
        .filter(|url| url.starts_with("data:image/"))
        .map(|url| {
            format!(
                r#"<img class="client-logo" src="{}" alt="" width="56" height="56">"#,
                escape_html(url)
            )
        })
        .unwrap_or_else(|| {
            let initial = client
                .client_name
                .chars()
                .find(|c| c.is_alphanumeric())
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_else(|| "?".to_string());
            format!(
                r#"<span class="client-logo client-initial" aria-hidden="true">{}</span>"#,
                escape_html(&initial)
            )
        });
    let identity = if client.is_metadata_document() {
        let host = url::Url::parse(&client.client_id)
            .ok()
            .and_then(|url| url.host_str().map(str::to_string))
            .unwrap_or_default();
        format!(
            r#"<p class="client-verified">Identified by its metadata document at <strong>{host}</strong>. The name and logo come from that document.</p>"#,
            host = escape_html(&host)
        )
    } else {
        r#"<p class="client-verified">Registered itself with this server. Its name and logo are self-declared and not verified.</p>"#.to_string()
    };
    let links = [
        ("Website", client.client_uri.as_deref()),
        ("Terms", client.tos_uri.as_deref()),
        ("Privacy", client.policy_uri.as_deref()),
    ]
    .into_iter()
    .filter_map(|(label, uri)| {
        uri.map(|uri| {
            format!(
                r#"<a href="{}" target="_blank" rel="noopener noreferrer">{label}</a>"#,
                escape_html(uri)
            )
        })
    })
    .collect::<Vec<_>>()
    .join(" · ");
    let links = if links.is_empty() {
        String::new()
    } else {
        format!(r#"<p class="client-links">{links}</p>"#)
    };
    (logo, identity, links)
}

#[cfg(test)]
pub(super) fn render_authorize_confirm_page(
    query: &OAuthAuthorizeQuery,
    client: &OAuthClientRow,
    user: &AuthUser,
    csrf_token: &str,
    issuer: &str,
    switch_url: Option<&str>,
) -> String {
    render_authorize_confirm_page_with(query, client, user, csrf_token, issuer, switch_url, None)
}

/// The consent page. `choices` adds the access and organization choices
/// (the workspace `/mcp` resource); `None` keeps the fixed text used for a
/// published experience.
pub(super) fn render_authorize_confirm_page_with(
    query: &OAuthAuthorizeQuery,
    client: &OAuthClientRow,
    user: &AuthUser,
    csrf_token: &str,
    issuer: &str,
    switch_url: Option<&str>,
    choices: Option<&super::permissions::ConsentChoices>,
) -> String {
    let normalized_scope = if choices.is_some_and(|c| c.requested_read_only) {
        super::permissions::SCOPE_READ.to_string()
    } else {
        default_scope()
    };
    let redirect_host = url::Url::parse(&query.redirect_uri)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_default();
    let redirect_notice = if is_loopback_http_uri(&query.redirect_uri) {
        "This callback goes to software on your device. Localhost does not verify the application or its publisher."
    } else {
        "This is the selected registered callback host. It does not verify the client name or its publisher."
    };
    // RFC 9207 applies to error responses too — a client that validates `iss`
    // must be able to validate the denial it acts on.
    let cancel_url = build_oauth_redirect_url(
        &query.redirect_uri,
        &[
            ("error", "access_denied"),
            ("state", &query.state),
            ("iss", issuer),
        ],
    )
    .unwrap_or_else(|_| "#".to_string());
    let scope_chips = render_scope_chips(&normalized_scope);
    let client_name = client.client_name.as_str();
    let (client_logo, client_verified, client_links) = render_client_identity(client);

    let stylesheet = CONSENT_STYLES;
    let choices_html = choices
        .map(super::permissions::render_choices)
        .unwrap_or_default();
    let use_copy = if choices.is_some() {
        "Act with the access and in the organizations you choose below. Organization admins can block clients in their organization."
    } else {
        "Read and change data, run agents, and send messages across all organizations you can access. Runs can incur costs. This is not read-only access."
    };

    format!(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Authorize MCP Client</title>
  <style>{style}{choice_style}</style>
</head>
<body>
  <main class="shell">
    <section class="header">
      <p class="eyebrow">Everruns MCP OAuth</p>
      <div class="client-head">
        {client_logo}
        <h1>Authorize this MCP client?</h1>
      </div>
      <p class="client"><strong>{client_name}</strong> (self-declared name) is requesting access to Everruns as <strong>{user_name}</strong>.</p>
      {client_verified}
      {client_links}
    </section>
    <section class="content">
      <div class="summary" aria-label="Authorization details">
        <div class="field">
          <span class="field-label">Client ID</span>
          <span class="field-value">{client_id}</span>
        </div>
        <div class="field">
          <span class="field-label">Signed in as</span>
          <span class="field-value">{user_name} &lt;{user_email}&gt;</span>
          {switch_account_row}
        </div>
        <div class="field">
          <span class="field-label">Selected redirect host</span>
          <span class="field-value">{redirect_host}</span>
        </div>
        <div class="field">
          <span class="field-label">Redirect URI</span>
          <span class="field-value">{redirect_uri}</span>
        </div>
        <div class="field">
          <span class="field-label">Requested scope</span>
          <span class="field-value scope-row">{scope_chips}</span>
        </div>
      </div>

      <h2>Approving allows this client to</h2>
      <ul class="grant-list">
        <li>
          <span class="grant-title">Use Everruns MCP</span>
          <span class="grant-copy">{use_copy}</span>
        </li>
        <li>
          <span class="grant-title">Act as your signed-in user</span>
          <span class="grant-copy">Requests are authorized as {user_name} using your access to each organization you are a member of.</span>
        </li>
        <li>
          <span class="grant-title">Keep a connection token</span>
          <span class="grant-copy">The client receives an access token and refresh token. It does not receive your Everruns password.</span>
        </li>
      </ul>

      <form method="post" action="/oauth/authorize">
        {choices_html}
        <p class="notice">{redirect_notice} Only approve software you trust. You can change or revoke access in Settings > My AI clients. Revocation can take about 30 seconds.</p>
        <input type="hidden" name="client_id" value="{client_id}">
        <input type="hidden" name="redirect_uri" value="{redirect_uri}">
        <input type="hidden" name="response_type" value="{response_type}">
        <input type="hidden" name="code_challenge" value="{code_challenge}">
        <input type="hidden" name="code_challenge_method" value="{code_challenge_method}">
        <input type="hidden" name="state" value="{state}">
        <input type="hidden" name="scope" value="{scope}">
        <input type="hidden" name="csrf_token" value="{csrf_token}">
        <input type="hidden" name="resource" value="{resource}">
        <div class="actions">
          <button type="submit">Authorize client</button>
          <a class="cancel" href="{cancel_url}">Cancel</a>
        </div>
      </form>
    </section>
  </main>
</body>
</html>"#,
        style = stylesheet,
        choice_style = if choices.is_some() {
            super::permissions::CHOICE_STYLES
        } else {
            ""
        },
        choices_html = choices_html,
        use_copy = use_copy,
        client_name = escape_html(client_name),
        client_logo = client_logo,
        client_verified = client_verified,
        client_links = client_links,
        client_id = escape_html(&query.client_id),
        user_name = escape_html(&user.name),
        user_email = escape_html(&user.email),
        switch_account_row = switch_account_row(&user.name, switch_url),
        redirect_uri = escape_html(&query.redirect_uri),
        redirect_host = escape_html(&redirect_host),
        redirect_notice = redirect_notice,
        resource = escape_html(query.resource.as_deref().unwrap_or("")),
        scope_chips = scope_chips,
        response_type = escape_html(&query.response_type),
        code_challenge = escape_html(&query.code_challenge),
        code_challenge_method = escape_html(&query.code_challenge_method),
        state = escape_html(&query.state),
        scope = escape_html(&normalized_scope),
        csrf_token = escape_html(csrf_token),
        cancel_url = escape_html(&cancel_url),
    )
}

/// The consent page's base stylesheet, shared with the refusal page.
pub(super) const CONSENT_STYLES: &str = r#"
:root {
  color-scheme: light;
  font-family: Geist, ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
  color: #0a0a0a;
  background: #f5f5f5;
}
* { box-sizing: border-box; }
body {
  margin: 0;
  min-height: 100vh;
  display: grid;
  place-items: center;
  padding: 32px 16px;
}
.shell {
  width: min(100%, 720px);
  background: #ffffff;
  border: 1px solid #d9d9d9;
  box-shadow: 0 24px 80px rgba(10, 10, 10, 0.12);
}
.header {
  padding: 32px 36px 24px;
  border-top: 4px solid #d4a43a;
  border-bottom: 1px solid #e5e5e5;
}
.eyebrow {
  margin: 0 0 12px;
  color: #666666;
  font-size: 13px;
  font-weight: 600;
  letter-spacing: 0;
  text-transform: uppercase;
}
h1 {
  margin: 0;
  font-size: 30px;
  line-height: 1.15;
  font-weight: 650;
  letter-spacing: 0;
}
.client-head {
  display: flex;
  align-items: center;
  gap: 16px;
  margin-bottom: 14px;
}
.client-logo {
  flex: none;
  width: 56px;
  height: 56px;
  border: 1px solid #e5e5e5;
  object-fit: contain;
  background: #ffffff;
}
.client-initial {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  background: #0a1636;
  color: #ffffff;
  font-size: 24px;
  font-weight: 650;
}
.client-verified, .client-links {
  margin: 8px 0 0;
  color: #666666;
  font-size: 13px;
  line-height: 1.45;
}
.client-links a { color: #0a1636; }
.client {
  margin-top: 14px;
  color: #404040;
  font-size: 15px;
  line-height: 1.5;
}
.content { padding: 28px 36px 32px; }
.summary {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 12px;
  margin-bottom: 28px;
}
.field {
  min-width: 0;
  padding: 14px 16px;
  border: 1px solid #e5e5e5;
  background: #fafafa;
}
.field-label {
  display: block;
  margin-bottom: 6px;
  color: #666666;
  font-size: 12px;
  font-weight: 650;
  text-transform: uppercase;
}
.field-value {
  display: block;
  overflow-wrap: anywhere;
  font-size: 14px;
  line-height: 1.4;
}
.switch-account {
  margin-top: 6px;
  font-size: 13px;
}
.scope-row {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}
.scope {
  display: inline-flex;
  align-items: center;
  min-height: 28px;
  padding: 3px 10px;
  border: 1px solid #d4a43a;
  background: rgba(212, 164, 58, 0.12);
  color: #4f3700;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 13px;
}
h2 {
  margin: 0 0 12px;
  font-size: 16px;
  font-weight: 650;
}
.grant-list {
  display: grid;
  gap: 10px;
  margin: 0 0 28px;
  padding: 0;
  list-style: none;
}
.grant-list li {
  padding: 14px 16px;
  border-left: 3px solid #d4a43a;
  background: #f8f8f8;
}
.grant-title {
  display: block;
  margin-bottom: 4px;
  font-weight: 650;
}
.grant-copy {
  display: block;
  color: #404040;
  font-size: 14px;
  line-height: 1.45;
}
.notice {
  margin: 0 0 28px;
  padding: 14px 16px;
  border: 1px solid #d9d9d9;
  color: #404040;
  font-size: 14px;
  line-height: 1.5;
}
.actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 12px;
}
button,
.cancel {
  min-height: 44px;
  padding: 0 18px;
  border: 1px solid #0a1636;
  font: inherit;
  font-size: 15px;
  font-weight: 650;
  text-decoration: none;
}
button {
  background: #0a1636;
  color: #ffffff;
  cursor: pointer;
}
.cancel {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: #0a1636;
  background: #ffffff;
}
@media (max-width: 640px) {
  body { padding: 0; place-items: stretch; }
  .shell { width: 100%; min-height: 100vh; border-width: 0; }
  .header, .content { padding-left: 20px; padding-right: 20px; }
  .summary { grid-template-columns: 1fr; }
  h1 { font-size: 25px; }
  button, .cancel { width: 100%; }
}
"#;

pub(super) fn render_scope_chips(scope: &str) -> String {
    scope
        .split_whitespace()
        .map(|scope| format!(r#"<span class="scope">{}</span>"#, escape_html(scope)))
        .collect::<Vec<_>>()
        .join("")
}

pub(super) fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
