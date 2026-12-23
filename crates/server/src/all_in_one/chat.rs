//! Hosted chat pages and Applications in the all-in-one mode: the
//! `everruns-chat-ui` browser host (`apps/chat-ui`), run beside the console.
//!
//! Decisions:
//! - Off unless `CHAT_DOMAIN` is set: it needs a wildcard domain, HTTPS and an
//!   identity provider, which nobody has by default. Half a configuration
//!   turns only the chat pages off, with a warning that names what is missing,
//!   never the rest of the server.
//! - THREAT[TM-WEB-022]: its own process with only the variables it needs. It serves the public on
//!   its own hostnames, so it must not inherit the encryption key, the admin
//!   password or the server's database account.
//! - Its own database login, limited to `hosted_chat_credentials`. The mode
//!   makes one in the bundled PostgreSQL; with an external `DATABASE_URL` the
//!   operator provisions it and sets `CHAT_DATABASE_URL`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use sqlx::Connection as _;

/// The bundled PostgreSQL's login for the chat host.
const ROLE: &str = "everruns_chat_host";
/// What the operator must give.
const REQUIRED: [&str; 3] = [
    "CHAT_OIDC_ISSUER",
    "CHAT_OIDC_CLIENT_ID",
    "CHAT_OIDC_CLIENT_SECRET",
];
/// Passed on when set: the operator's options and what Node.js needs to run
/// and to reach the identity provider.
const PASSED: [&str; 13] = [
    "CHAT_LOGIN_LIMIT_PER_10_MINUTES",
    "PATH",
    "HOME",
    "TZ",
    "NODE_EXTRA_CA_CERTS",
    "NODE_USE_ENV_PROXY",
    "SSL_CERT_FILE",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "NO_PROXY",
    "https_proxy",
    "http_proxy",
    "no_proxy",
];

/// The chat host's settings, ready to start.
#[derive(Debug)]
pub(super) struct Chat {
    pub domain: String,
    pub port: u16,
    env: Vec<(String, String)>,
    /// Set when the mode makes the login itself: its password.
    role_password: Option<String>,
}

/// The database the chat host's login belongs to.
pub(super) enum Database<'a> {
    /// The bundled one, on this port: the mode makes the login.
    Bundled { port: u16, password: &'a str },
    /// The operator's: they set `CHAT_DATABASE_URL`.
    External,
}

impl Chat {
    /// `Ok(None)` when no chat domain is set, `Err` with every missing or
    /// wrong setting otherwise.
    pub fn from_env(
        lookup: impl Fn(&str) -> Option<String>,
        database: Database<'_>,
        session_key: impl FnOnce() -> Result<String>,
        port: u16,
    ) -> Result<Option<Self>> {
        let Some(domain) = lookup("CHAT_DOMAIN") else {
            return Ok(None);
        };
        let domain = domain.trim().to_ascii_lowercase();
        anyhow::ensure!(
            domain.split('.').all(|label| {
                !label.is_empty()
                    && label
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            }),
            "CHAT_DOMAIN is not a domain name"
        );
        let mut missing: Vec<&str> = REQUIRED
            .into_iter()
            .filter(|name| lookup(name).is_none())
            .collect();
        let (database_url, role_password) = match (lookup("CHAT_DATABASE_URL"), database) {
            (Some(url), _) => (url, None),
            (None, Database::Bundled { port, password }) => (
                format!("postgres://{ROLE}:{password}@127.0.0.1:{port}/everruns"),
                Some(password.to_owned()),
            ),
            (None, Database::External) => {
                missing.push("CHAT_DATABASE_URL");
                (String::new(), None)
            }
        };
        anyhow::ensure!(missing.is_empty(), "missing {}", missing.join(", "));
        let session_key = match lookup("CHAT_SESSION_KEY") {
            Some(key) => key,
            None => session_key()?,
        };
        let mut env = vec![
            ("CHAT_DOMAIN".to_owned(), domain.clone()),
            ("CHAT_DATABASE_URL".to_owned(), database_url),
            ("CHAT_SESSION_KEY".to_owned(), session_key),
        ];
        for name in REQUIRED.into_iter().chain(PASSED) {
            if let Some(value) = lookup(name) {
                env.push((name.to_owned(), value));
            }
        }
        Ok(Some(Self {
            domain,
            port,
            env,
            role_password,
        }))
    }

    /// Make or refresh the login in the bundled database. The server is up, so
    /// its migrations have made the table.
    pub async fn provision(&self, admin_url: &str) -> Result<()> {
        let Some(password) = &self.role_password else {
            return Ok(());
        };
        let mut db = sqlx::PgConnection::connect(admin_url)
            .await
            .context("connect to make the chat login")?;
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = $1)")
                .bind(ROLE)
                .fetch_one(&mut db)
                .await?;
        let verb = if exists { "ALTER" } else { "CREATE" };
        // `password` is a generated URL-safe token (`secrets::token`), so it
        // needs no quoting; role statements take no bind parameters.
        for statement in [
            format!(
                "{verb} ROLE {ROLE} LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE \
                 NOREPLICATION NOBYPASSRLS CONNECTION LIMIT 10 PASSWORD '{password}'"
            ),
            format!("ALTER ROLE {ROLE} SET statement_timeout = '15s'"),
            format!("GRANT USAGE ON SCHEMA public TO {ROLE}"),
            format!(
                "GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE hosted_chat_credentials TO {ROLE}"
            ),
        ] {
            sqlx::query(sqlx::AssertSqlSafe(statement))
                .execute(&mut db)
                .await?;
        }
        db.close().await?;
        Ok(())
    }

    /// The child's whole environment: nothing is inherited.
    pub fn child_env(&self, api: &str) -> Vec<(String, String)> {
        let mut env = self.env.clone();
        env.extend([
            ("CHAT_API_URL".to_owned(), api.to_owned()),
            ("NODE_ENV".to_owned(), "production".to_owned()),
            ("PORT".to_owned(), self.port.to_string()),
            ("HOSTNAME".to_owned(), "127.0.0.1".to_owned()),
        ]);
        env
    }
}

/// The chat host's directory: the one given, else `chat/` beside the binary.
/// Its standalone build keeps the server under the app's own path.
pub(super) fn dir(given: Option<&Path>) -> Option<PathBuf> {
    let root = match given {
        Some(dir) => dir.to_path_buf(),
        None => std::env::current_exe().ok()?.parent()?.join("chat"),
    };
    let app = root.join("apps/chat-ui");
    app.join("server.js").is_file().then_some(app)
}

/// Whether `host` (a Host header) is one of the chat hostnames.
pub(super) fn is_chat_host(host: &str, domain: &str) -> bool {
    let name = host.rsplit_once(':').map_or(host, |(name, _)| name);
    name.len() > domain.len() + 1
        && name.is_char_boundary(name.len() - domain.len())
        && name[name.len() - domain.len()..].eq_ignore_ascii_case(domain)
        && name.as_bytes()[name.len() - domain.len() - 1] == b'.'
}
