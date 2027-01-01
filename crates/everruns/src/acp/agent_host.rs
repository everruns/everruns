//! [`AcpServer`]: a Framework [`Agent`] for every session a client opens.

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncWrite};

use super::host::{
    AcpHost, AcpSession, AgentInfo, HostError, HostFeatures, OpenError, OpenSession, SavedSession,
};
use crate::hosting::AgentBuild;
use crate::{Agent, Engine, ResumeError, Session, SessionId, Turn};

type BuildAgent = dyn Fn(&OpenSession) -> Result<Agent, HostError> + Send + Sync;

/// Serves a Framework [`Agent`] to an ACP client.
///
/// The function given to [`new`](Self::new) builds the agent of each session
/// from what the client opened: its folder, and the ways to ask the person.
/// The function returns quickly; do slow setup before serving.
///
/// ```
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use everruns::acp::AcpServer;
/// use everruns::{Agent, Model};
/// use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
///
/// let server = AcpServer::new("greeter", |_open| {
///     Agent::builder()
///         .instructions("Greet people.")
///         .model(Model::simulated("Hello."))
///         .build()
/// });
///
/// // `serve_stdio` in a real program; a pipe shows what a client sees.
/// let (client, agent) = tokio::io::duplex(1024);
/// let (reader, writer) = tokio::io::split(agent);
/// tokio::spawn(server.serve(reader, writer));
///
/// let (answers, mut requests) = tokio::io::split(client);
/// let initialize = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}"#;
/// requests.write_all(format!("{initialize}\n").as_bytes()).await?;
/// let answer = BufReader::new(answers).lines().next_line().await?.unwrap();
/// assert!(answer.contains(r#""name":"greeter""#));
/// # Ok(())
/// # }
/// ```
///
/// Turns the engine starts by itself between prompts, for example for a
/// finished helper agent, run but are not shown to the client. An application
/// that needs them implements [`AcpHost`].
pub struct AcpServer {
    info: AgentInfo,
    engine: Engine,
    build: Box<BuildAgent>,
    client_mcp_servers: bool,
    load_sessions: bool,
    opened: Mutex<HashMap<SessionId, Opened>>,
}

struct Opened {
    saved: SavedSession,
    /// Names of the client's MCP servers in the session.
    servers: Vec<String>,
}

impl std::fmt::Debug for AcpServer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AcpServer")
            .field("info", &self.info)
            .field("client_mcp_servers", &self.client_mcp_servers)
            .field("load_sessions", &self.load_sessions)
            .finish_non_exhaustive()
    }
}

impl AcpServer {
    /// Serve the agents `build` makes under the program name `name`.
    ///
    /// An error from `build` reaches the client, so keep secrets out of it.
    pub fn new<E>(
        name: impl Into<String>,
        build: impl Fn(&OpenSession) -> Result<Agent, E> + Send + Sync + 'static,
    ) -> Self
    where
        E: Into<HostError>,
    {
        Self {
            info: AgentInfo::new(name, "0.0.0"),
            engine: Engine::new(),
            build: Box::new(move |open| build(open).map_err(Into::into)),
            client_mcp_servers: true,
            load_sessions: false,
            opened: Mutex::new(HashMap::new()),
        }
    }

    /// The name shown to people. Defaults to the program name.
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.info = self.info.title(title);
        self
    }

    /// The program's version, usually `env!("CARGO_PKG_VERSION")`.
    pub fn version(mut self, version: impl Into<String>) -> Self {
        self.info.version = version.into();
        self
    }

    /// Run the sessions in this engine, for example one that keeps them:
    ///
    /// ```
    /// # #[cfg(feature = "local")]
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use everruns::acp::AcpServer;
    /// use everruns::hosting::SqliteHosting;
    /// use everruns::{Agent, Engine, Model};
    ///
    /// # let folder = tempfile::tempdir()?;
    /// # let path = folder.path().join("sessions.db");
    /// let engine = Engine::builder()
    ///     .hosting(SqliteHosting::open(path)?)
    ///     .build();
    /// let server = AcpServer::new("greeter", |_open| {
    ///     Agent::builder()
    ///         .instructions("Greet people.")
    ///         .model(Model::simulated("Hello."))
    ///         .build()
    /// })
    /// .engine(engine)
    /// .load_sessions(true);
    /// # let _ = server;
    /// # Ok(())
    /// # }
    /// # #[cfg(not(feature = "local"))]
    /// # fn main() {}
    /// ```
    pub fn engine(mut self, engine: Engine) -> Self {
        self.engine = engine;
        self
    }

    /// Whether the client may add its MCP servers to a session. On by
    /// default. A local server is a command the agent's process starts, so
    /// turn this off when the client is not trusted to run programs here.
    pub fn client_mcp_servers(mut self, enabled: bool) -> Self {
        self.client_mcp_servers = enabled;
        self
    }

    /// Offer clients to open earlier sessions again after a restart. Off by
    /// default: turn it on when the [`engine`](Self::engine) keeps them.
    pub fn load_sessions(mut self, enabled: bool) -> Self {
        self.load_sessions = enabled;
        self
    }

    /// Serve on stdin and stdout until the client closes stdin.
    ///
    /// Print logs to stderr: anything else on stdout breaks the protocol.
    pub async fn serve_stdio(self) -> Result<(), agent_client_protocol::Error> {
        self.serve(tokio::io::stdin(), tokio::io::stdout()).await
    }

    /// Serve on any pair of byte streams, one JSON message per line.
    pub async fn serve<R, W>(self, reader: R, writer: W) -> Result<(), agent_client_protocol::Error>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        super::host::serve(Arc::new(self), reader, writer).await
    }

    async fn create(&self, agent: Agent) -> Result<Session, OpenError> {
        if self.engine.permits_snapshot_creation() {
            return Ok(self.engine.create(agent));
        }
        let id = SessionId::new();
        self.register(id, agent)?;
        Ok(self.engine.create_registered(id, &build_of(id)).await?)
    }

    async fn reopen(&self, id: SessionId, agent: Agent) -> Result<Session, OpenError> {
        let missing = |error: ResumeError| match error {
            ResumeError::SessionNotFound { .. } => OpenError::NotFound,
            error => OpenError::Failed(error.into()),
        };
        if self.engine.permits_snapshot_creation() {
            self.engine.attach(id, agent).await.map_err(missing)?;
        } else if !self.engine.has_agent_build(&build_of(id)) {
            self.register(id, agent)?;
        }
        self.engine.resume(id).await.map_err(missing)
    }

    /// Durable hosting binds a session to a named build and looks that build
    /// up again after a restart. Each session has its own agent here, so each
    /// one has its own name.
    fn register(&self, id: SessionId, agent: Agent) -> Result<(), OpenError> {
        let factory = agent.environment_factory();
        self.engine.register_agent_with_environment(
            build_of(id),
            agent,
            None,
            format!("acp-workspace-{id}"),
            factory,
        )?;
        Ok(())
    }

    /// Give the session exactly the MCP servers the client named last.
    async fn sync_servers(&self, session: &Session, open: &OpenSession) -> Result<(), OpenError> {
        let mut servers = open.mcp_servers();
        if !self.client_mcp_servers && !servers.is_empty() {
            tracing::warn!("acp: ignoring the client's MCP servers");
            servers.clear();
        }
        let id = session.session_id();
        let names: Vec<_> = servers
            .iter()
            .map(|server| server.name().to_string())
            .collect();
        let earlier = self
            .opened
            .lock()
            .unwrap()
            .get(&id)
            .map(|opened| opened.servers.clone())
            .unwrap_or_default();
        for name in earlier.iter().filter(|name| !names.contains(name)) {
            session.remove_mcp_server(name).await?;
        }
        for server in servers {
            session.add_mcp_server(server).await?;
        }
        let saved = SavedSession {
            title: None,
            session_id: id,
            cwd: open.cwd().to_path_buf(),
            updated_at: Some(SystemTime::now()),
        };
        let opened = Opened {
            saved,
            servers: names,
        };
        self.opened.lock().unwrap().insert(id, opened);
        Ok(())
    }
}

fn build_of(id: SessionId) -> AgentBuild {
    AgentBuild::new("acp", id.to_string())
}

#[async_trait]
impl AcpHost for AcpServer {
    fn info(&self) -> AgentInfo {
        self.info.clone()
    }

    fn features(&self) -> HostFeatures {
        HostFeatures::new().load_sessions(self.load_sessions)
    }

    /// Sessions of this process. The engine has no list of the ones an
    /// earlier process kept.
    async fn list_sessions(&self, cwd: Option<&Path>) -> Vec<SavedSession> {
        let mut sessions: Vec<_> = self
            .opened
            .lock()
            .unwrap()
            .values()
            .map(|opened| &opened.saved)
            .filter(|session| session.cwd.is_absolute())
            .filter(|session| cwd.is_none_or(|cwd| cwd == session.cwd))
            .cloned()
            .collect();
        sessions.sort_by_key(|session| std::cmp::Reverse(session.updated_at));
        sessions
    }

    async fn open(&self, open: OpenSession) -> Result<Arc<dyn AcpSession>, OpenError> {
        let mut agent = (self.build)(&open).map_err(OpenError::Failed)?;
        if let Some(observer) = open.tool_observer() {
            agent = agent.observe_tool_calls(observer);
        }
        let session = match open.resume() {
            None => self.create(agent).await?,
            Some(id) => self.reopen(id, agent).await?,
        };
        self.sync_servers(&session, &open).await?;
        Ok(Arc::new(FrameworkSession {
            session,
            cwd: open.cwd().to_path_buf(),
        }))
    }
}

struct FrameworkSession {
    session: Session,
    cwd: PathBuf,
}

#[async_trait]
impl AcpSession for FrameworkSession {
    fn session(&self) -> &Session {
        &self.session
    }

    fn workspace_root(&self) -> Option<PathBuf> {
        Some(self.cwd.clone())
    }

    async fn turn_finished(&self, turn: &Turn) {
        if let Some(error) = turn.error.as_deref().filter(|_| !turn.success) {
            tracing::warn!(error = %error.with_causes(), "acp: the turn failed");
        }
    }
}
