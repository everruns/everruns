//! The channel host: request in, response out.
//!
//! Decisions:
//! - The host never owns sessions. A host implements [`ChannelSessionPort`]
//!   (create, send, events) over whatever runs its agents: the Framework's
//!   engine, serve's host, the server's services. Same shape as the voice
//!   loop's `VoiceSessionPort`.
//! - The request is answered as soon as the message is accepted; replies are
//!   delivered by a task per turn. Platforms time out slow acknowledgements and
//!   then retry, which is why the duplicate check comes first.
//! - Events are subscribed before the message is sent, so the first deltas of
//!   a fast turn are never missed. A message that steers a running turn gets
//!   no delivery of its own: the running turn's delivery carries the answer.
//! - A pending delivery is saved before awaiting turn assignment and cleared
//!   when it ends or its input steers an existing delivery; [`ChannelHost::recover`] replays the rest after a restart.
//!   It is held under a lease the running delivery renews, so processes
//!   sharing a store recover each delivery once.
//! - Channels are built in or resolved per call. A host whose channels are
//!   rows plugs in a [`ChannelResolver`], or resolves and authorizes the
//!   request itself and passes the [`ResolvedChannel`]. The channel's
//!   [`ChannelScope`] carries the host's tenant data to its port.
//! - Platform intake hooks live on the driver (`admit`, `backfill`,
//!   `decided`) and in [`Inbound`] (control events, decisions), so a platform
//!   with a relevance policy, thread history or approval buttons needs no
//!   intake of its own.
//! - Streaming channels (AG-UI, A2A, voice) answer in the request itself, so
//!   they have no driver: they share the binding store and the session port
//!   through [`ChannelHost::conversation`] and [`ChannelHost::stream_turn`],
//!   and encode the turn's events in their own protocol.

mod admission;
mod delivery_task;
mod recovery;

use std::any::Any;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use serde_json::{Value, json};
use tracing::{debug, warn};

use super::attachments::{AttachmentIntake, AttachmentPolicy, AttachmentStore, ReceivedAttachment};
use super::delivery_telemetry::DeliveryObserver;
use super::{
    CHANNEL_MESSAGE_KEY, ChannelDeliveryAdapter, ChannelDriver, ChannelError, ChannelRequest,
    ChannelResponse, ChannelStore, ControlAction, DeliveryEvent, DeliveryOptions, DeliveryStep,
    DeliveryTarget, Inbound, InboundAttachment, InboundChannelEvent, InboundControl,
    InboundDecision, InboundMessage, InboundReaction, InboundRoute, LinkedMessage,
    MemoryChannelStore, PendingDelivery, PendingDeliveryHandoff, SessionBinding, TurnDelivery,
    build_session_routing_tag,
};
use everruns_contracts::runtime::egress::EgressService;
use everruns_contracts::runtime::events::TOOL_CALL_REQUESTED;
use everruns_contracts::runtime::message::ContentPart;
use everruns_contracts::runtime::message_retriever::InputMessage;
use everruns_contracts::typed_id::SessionId;

/// How often open streams are flushed. Measured against Slack (EVE-974):
/// appends take about 300ms, so a shorter interval only queues calls.
pub const DEFAULT_FLUSH_INTERVAL: Duration = Duration::from_millis(500);

/// A stream of one session's events.
pub type ChannelEventStream = BoxStream<'static, DeliveryEvent>;

/// Host data a channel carries for its host's port: the server's tenant,
/// owner and agent for a channel row. Core never reads it.
#[derive(Clone, Default)]
pub struct ChannelScope(Option<Arc<dyn Any + Send + Sync>>);

impl ChannelScope {
    pub fn new<T: Any + Send + Sync>(value: T) -> Self {
        Self(Some(Arc::new(value)))
    }

    /// The scope as the host's type, when it is one.
    pub fn get<T: Any>(&self) -> Option<&T> {
        self.0.as_deref()?.downcast_ref()
    }
}

impl std::fmt::Debug for ChannelScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() {
            "ChannelScope(..)"
        } else {
            "ChannelScope(None)"
        })
    }
}

/// One channel: a name, the agent behind it, how sessions bind, how replies go.
#[derive(Debug, Clone)]
pub struct ChannelConfig {
    /// Stable and unique within the store: bindings and pending deliveries
    /// are kept under it. A host whose channels are rows uses the row's id.
    pub name: String,
    pub agent: Option<String>,
    pub binding: SessionBinding,
    pub delivery: DeliveryOptions,
    pub scope: ChannelScope,
}

impl ChannelConfig {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            agent: None,
            binding: SessionBinding::Thread,
            delivery: DeliveryOptions::default(),
            scope: ChannelScope::default(),
        }
    }
}

/// How a channel answers.
#[derive(Clone)]
pub enum ChannelKind {
    /// A request is acknowledged and replies go out through the driver.
    Messaging(Arc<dyn ChannelDriver>),
    /// The request carries the answer (`ag-ui`, `a2a`, `api`, ...); the kind
    /// is recorded on the channel's sessions.
    Streaming(String),
}

/// How one turn's replies go when that depends on the turn: Slack streams
/// into its assistant pane but not into a channel thread, links the session,
/// and binds approval cards to the person the turn answers.
#[async_trait]
pub trait TurnDeliveryPlanner: Send + Sync {
    /// The adapter and options for a turn of `session_id` delivered to
    /// `target`. `options` are the channel's.
    async fn plan(
        &self,
        session_id: &str,
        target: &DeliveryTarget,
        options: DeliveryOptions,
    ) -> (Arc<dyn ChannelDeliveryAdapter>, DeliveryOptions);
}

/// A channel the host can run: its configuration and how it answers.
#[derive(Clone)]
pub struct ResolvedChannel {
    pub config: ChannelConfig,
    pub kind: ChannelKind,
    /// Plans each turn's delivery of a messaging channel. Without one, the
    /// driver delivers with the channel's options.
    pub planner: Option<Arc<dyn TurnDeliveryPlanner>>,
}

impl ResolvedChannel {
    pub fn messaging(config: ChannelConfig, driver: Arc<dyn ChannelDriver>) -> Self {
        Self {
            config,
            kind: ChannelKind::Messaging(driver),
            planner: None,
        }
    }

    pub fn streaming(config: ChannelConfig, kind: impl Into<String>) -> Self {
        Self {
            config,
            kind: ChannelKind::Streaming(kind.into()),
            planner: None,
        }
    }

    /// Plan each turn's delivery with `planner`.
    pub fn with_planner(mut self, planner: Arc<dyn TurnDeliveryPlanner>) -> Self {
        self.planner = Some(planner);
        self
    }

    pub fn name(&self) -> &str {
        &self.config.name
    }

    /// The platform or streaming kind, recorded on the channel's sessions.
    pub fn platform(&self) -> &str {
        match &self.kind {
            ChannelKind::Messaging(driver) => driver.platform(),
            ChannelKind::Streaming(kind) => kind,
        }
    }

    /// The driver of a messaging channel.
    pub fn driver(&self) -> Option<&Arc<dyn ChannelDriver>> {
        match &self.kind {
            ChannelKind::Messaging(driver) => Some(driver),
            ChannelKind::Streaming(_) => None,
        }
    }

    // A channel of the other kind answers like a missing one: messaging and
    // streaming channels do not share routes.
    fn require_driver(&self) -> Result<Arc<dyn ChannelDriver>, ChannelError> {
        self.driver()
            .cloned()
            .ok_or_else(|| ChannelError::NotFound(format!("channel {}", self.name())))
    }

    fn require_streaming(&self) -> Result<(), ChannelError> {
        match self.kind {
            ChannelKind::Streaming(_) => Ok(()),
            ChannelKind::Messaging(_) => {
                Err(ChannelError::NotFound(format!("channel {}", self.name())))
            }
        }
    }
}

/// Finds channels the host was not built with, such as rows in a database.
#[async_trait]
pub trait ChannelResolver: Send + Sync {
    /// The channel named `name`. `Ok(None)` when it is gone for good (its
    /// pending deliveries are dropped); an error when it cannot be read now
    /// (they are kept for a later recovery).
    async fn resolve(&self, name: &str) -> Result<Option<ResolvedChannel>, ChannelError>;
}

/// A channel by name, or one the caller already resolved (a host that
/// authorized the request against the channel's row).
#[derive(Clone, Copy)]
pub enum ChannelRef<'a> {
    Name(&'a str),
    Resolved(&'a ResolvedChannel),
}

impl<'a> From<&'a str> for ChannelRef<'a> {
    fn from(name: &'a str) -> Self {
        Self::Name(name)
    }
}

impl<'a> From<&'a String> for ChannelRef<'a> {
    fn from(name: &'a String) -> Self {
        Self::Name(name)
    }
}

impl<'a> From<&'a ResolvedChannel> for ChannelRef<'a> {
    fn from(channel: &'a ResolvedChannel) -> Self {
        Self::Resolved(channel)
    }
}

/// What the host asks for when a conversation needs a new session.
#[derive(Debug, Clone)]
pub struct NewChannelSession {
    pub channel: ChannelConfig,
    /// The binding key the session will be found by; `None` for a one-off.
    pub binding_key: Option<String>,
    pub title: String,
    /// `{"channel": ..., "kind": ..., "binding_key": ...}`, for the host to
    /// keep with the session.
    pub metadata: Value,
}

/// What sending a message did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendOutcome {
    /// Input committed before its executor assigned a turn.
    Pending { input_message_id: String },
    /// A turn started for this input message.
    Started { input_message_id: String },
    /// The message steered the turn already running.
    Steered,
}

/// Authoritative delivery progress after input admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendResolution {
    /// Input still awaits preparation or turn assignment.
    Pending,
    /// The input belongs to this turn; legacy ports may omit its identity.
    Assigned {
        turn_id: Option<String>,
        steered: bool,
    },
    /// Preparation rejected this input without starting a turn.
    Rejected,
    /// Host intervention is required; retain the pending delivery.
    Suspended,
}

/// The session side of channels, implemented by each host. Every call names
/// the channel, so a host that lost its in-memory sessions (a restart) can
/// reopen one with the channel's agent, and a host with tenants reads them
/// from the channel's scope.
/// Stores a channel's files through its session port.
struct PortStore<'a> {
    port: &'a dyn ChannelSessionPort,
    channel: &'a ChannelConfig,
    session_id: Option<&'a str>,
}

#[async_trait]
impl AttachmentStore for PortStore<'_> {
    async fn store(&self, attachment: ReceivedAttachment) -> Result<ContentPart, ChannelError> {
        self.port
            .store_attachment(self.channel, self.session_id, attachment)
            .await
    }
}

#[async_trait]
pub trait ChannelSessionPort: Send + Sync {
    /// Create a session for a channel's agent. Returns its id.
    async fn create_session(&self, request: NewChannelSession) -> Result<String, ChannelError>;

    /// Send a message: start a turn when the session is idle, steer otherwise.
    /// The sender is the message's external actor.
    async fn send(
        &self,
        channel: &ChannelConfig,
        session_id: &str,
        message: InputMessage,
    ) -> Result<SendOutcome, ChannelError>;

    /// Resolve a committed input without activating execution. The default
    /// preserves ports whose `send` already made the start/steer decision.
    async fn resolve_send(
        &self,
        _channel: &ChannelConfig,
        _session_id: &str,
        _input_message_id: &str,
    ) -> Result<SendResolution, ChannelError> {
        Ok(SendResolution::Assigned {
            turn_id: None,
            steered: false,
        })
    }

    /// The session's events: live from now when `after` is `None`, else the
    /// durable events after that sequence followed by live ones.
    async fn events(
        &self,
        channel: &ChannelConfig,
        session_id: &str,
        after: Option<i64>,
    ) -> Result<ChannelEventStream, ChannelError>;

    /// [`events`](Self::events) for reply delivery: only the event types a
    /// [`TurnDelivery`] reads ([`DELIVERY_EVENT_TYPES`](super::DELIVERY_EVENT_TYPES)) need to come back.
    /// A port backed by stored history overrides this so a replay never loads
    /// the session's diagnostic events: one long turn's `llm.generation`
    /// rows reached 400 MB in production (2026-12-01) and every server that
    /// recovered its delivery ran out of memory. The default reads everything.
    async fn delivery_events(
        &self,
        channel: &ChannelConfig,
        session_id: &str,
        after: Option<i64>,
    ) -> Result<ChannelEventStream, ChannelError> {
        self.events(channel, session_id, after).await
    }

    /// The last sequence before the first stored event of the turn
    /// `input_message_id` started, where recovering its delivery can begin
    /// instead of the session's start. `None` when unknown (no stored event
    /// of that turn yet, or a port without stored history).
    async fn turn_resume_after(
        &self,
        _channel: &ChannelConfig,
        _session_id: &str,
        _input_message_id: &str,
    ) -> Result<Option<i64>, ChannelError> {
        Ok(None)
    }

    /// Drop a session the host created and never used: it lost the race to
    /// bind its conversation. The default keeps it.
    async fn discard_session(
        &self,
        _channel: &ChannelConfig,
        _session_id: &str,
    ) -> Result<(), ChannelError> {
        Ok(())
    }

    /// Add earlier messages of the conversation to a new session as history,
    /// without starting a turn. The default drops them.
    async fn seed(
        &self,
        _channel: &ChannelConfig,
        _session_id: &str,
        _history: Vec<InputMessage>,
    ) -> Result<(), ChannelError> {
        Ok(())
    }

    /// Store a file a message brought (see [`ReceivedAttachment`]) for
    /// `session_id`, when the caller knows the session, and return the
    /// content part that refers to it. An error becomes a note in the
    /// message instead; a `BadRequest` reason is shown to the model, so it
    /// says what was wrong with the file and nothing more. The default keeps
    /// images inline and declines other files.
    async fn store_attachment(
        &self,
        _channel: &ChannelConfig,
        _session_id: Option<&str>,
        attachment: ReceivedAttachment,
    ) -> Result<ContentPart, ChannelError> {
        use base64::Engine as _;
        if attachment.media_type.starts_with("image/") {
            return Ok(ContentPart::Image(
                everruns_contracts::runtime::message::ImageContentPart::from_base64(
                    base64::engine::general_purpose::STANDARD.encode(&attachment.data),
                    attachment.media_type,
                ),
            ));
        }
        Err(ChannelError::BadRequest("this host keeps no files".into()))
    }

    /// The egress a channel's attachment downloads go through: the host's,
    /// which a host with tenants scopes to the channel's, so the downloads
    /// are attributed. The default leaves it as it is.
    fn attachment_egress(
        &self,
        _channel: &ChannelConfig,
        egress: Arc<dyn EgressService>,
    ) -> Arc<dyn EgressService> {
        egress
    }

    /// Apply a platform's control event to a session. The default ignores it.
    async fn control(
        &self,
        _channel: &ChannelConfig,
        _session_id: &str,
        _action: &ControlAction,
    ) -> Result<(), ChannelError> {
        Ok(())
    }

    /// Store a reaction a person made on the platform on a linked message.
    /// The default ignores it.
    async fn react(
        &self,
        _channel: &ChannelConfig,
        _message: &LinkedMessage,
        _reaction: &InboundReaction,
    ) -> Result<(), ChannelError> {
        Ok(())
    }

    /// Apply an approval answered on the platform, after checking that the
    /// session belongs to the channel and that the decider may decide.
    /// Returns what resuming did: a turn that continues reports `Started`.
    async fn decide(
        &self,
        _channel: &ChannelConfig,
        _decision: &InboundDecision,
    ) -> Result<SendOutcome, ChannelError> {
        Err(ChannelError::BadRequest(
            "this host does not take decisions from channels".into(),
        ))
    }
}

/// The session behind one conversation of a streaming channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    pub session_id: String,
    /// Whether this call created the session, so the caller can seed history
    /// a client sent with its first request.
    pub created: bool,
}

/// One turn of a streaming channel: what sending did, and the events to answer
/// with.
pub struct StreamTurn {
    pub outcome: SendOutcome,
    /// The turn's events, ending after its terminal event or the event that
    /// parks it on a person or the client. For a message that steered a
    /// running turn, the running turn's events.
    pub events: ChannelEventStream,
}

/// How long a process holds a pending delivery before another may take it
/// over. Renewed while the delivery runs.
pub const DEFAULT_DELIVERY_LEASE: Duration = Duration::from_secs(120);

struct Inner {
    port: Arc<dyn ChannelSessionPort>,
    store: Arc<dyn ChannelStore>,
    channels: HashMap<String, ResolvedChannel>,
    resolver: Option<Arc<dyn ChannelResolver>>,
    flush_interval: Duration,
    /// This process, as a holder of delivery leases.
    holder: String,
    lease: Duration,
    egress: Option<Arc<dyn EgressService>>,
    attachments: AttachmentPolicy,
    delivery_observer: Option<Arc<dyn DeliveryObserver>>,
}

/// Runs channels against one host's sessions. Cheap to clone.
#[derive(Clone)]
pub struct ChannelHost {
    inner: Arc<Inner>,
}

/// Builds a [`ChannelHost`].
pub struct ChannelHostBuilder {
    port: Arc<dyn ChannelSessionPort>,
    store: Option<Arc<dyn ChannelStore>>,
    channels: HashMap<String, ResolvedChannel>,
    resolver: Option<Arc<dyn ChannelResolver>>,
    flush_interval: Duration,
    lease: Duration,
    egress: Option<Arc<dyn EgressService>>,
    attachments: AttachmentPolicy,
    delivery_observer: Option<Arc<dyn DeliveryObserver>>,
}

impl ChannelHostBuilder {
    /// Download files messages link to (a Slack file) through this egress
    /// service. Without one, such files become notes.
    pub fn egress(mut self, egress: Arc<dyn EgressService>) -> Self {
        self.egress = Some(egress);
        self
    }

    /// What the host takes from one message. Defaults to
    /// [`AttachmentPolicy::default`].
    pub fn attachment_policy(mut self, policy: AttachmentPolicy) -> Self {
        self.attachments = policy;
        self
    }

    /// Persist bindings and pending deliveries here. Defaults to memory.
    pub fn store(mut self, store: Arc<dyn ChannelStore>) -> Self {
        self.store = Some(store);
        self
    }

    /// Add a channel. A later channel with the same name replaces it.
    pub fn channel(self, config: ChannelConfig, driver: Arc<dyn ChannelDriver>) -> Self {
        self.resolved(ResolvedChannel::messaging(config, driver))
    }

    /// Add a streaming channel of `kind` (`ag-ui`, `a2a`, `voice`, ...). A
    /// later one with the same name replaces it.
    pub fn stream_channel(self, config: ChannelConfig, kind: impl Into<String>) -> Self {
        self.resolved(ResolvedChannel::streaming(config, kind))
    }

    /// Add a channel of either kind. A later one with the same name replaces
    /// it.
    pub fn resolved(mut self, channel: ResolvedChannel) -> Self {
        self.channels.insert(channel.config.name.clone(), channel);
        self
    }

    /// Look up channels the host was not built with here, after the ones it
    /// was.
    pub fn resolver(mut self, resolver: Arc<dyn ChannelResolver>) -> Self {
        self.resolver = Some(resolver);
        self
    }

    /// Observe delivery outcomes without changing the channel's send path.
    pub fn delivery_observer(mut self, observer: Arc<dyn DeliveryObserver>) -> Self {
        self.delivery_observer = Some(observer);
        self
    }

    /// How often open streams are flushed.
    pub fn flush_interval(mut self, interval: Duration) -> Self {
        self.flush_interval = interval;
        self
    }

    /// How long a pending delivery is held before another process may
    /// recover it.
    pub fn delivery_lease(mut self, lease: Duration) -> Self {
        self.lease = lease;
        self
    }

    pub fn build(self) -> ChannelHost {
        ChannelHost {
            inner: Arc::new(Inner {
                port: self.port,
                store: self
                    .store
                    .unwrap_or_else(|| Arc::new(MemoryChannelStore::new())),
                channels: self.channels,
                resolver: self.resolver,
                flush_interval: self.flush_interval,
                holder: uuid::Uuid::now_v7().to_string(),
                lease: self.lease,
                egress: self.egress,
                attachments: self.attachments,
                delivery_observer: self.delivery_observer,
            }),
        }
    }
}

impl ChannelHost {
    pub fn builder(port: Arc<dyn ChannelSessionPort>) -> ChannelHostBuilder {
        ChannelHostBuilder {
            port,
            store: None,
            channels: HashMap::new(),
            resolver: None,
            flush_interval: DEFAULT_FLUSH_INTERVAL,
            lease: DEFAULT_DELIVERY_LEASE,
            egress: None,
            attachments: AttachmentPolicy::default(),
            delivery_observer: None,
        }
    }

    /// Names of the messaging channels the host was built with, sorted.
    pub fn channel_names(&self) -> Vec<String> {
        self.names(|channel| channel.driver().is_some())
    }

    /// Names of the streaming channels the host was built with, sorted.
    pub fn stream_channel_names(&self) -> Vec<String> {
        self.names(|channel| channel.driver().is_none())
    }

    fn names(&self, keep: impl Fn(&ResolvedChannel) -> bool) -> Vec<String> {
        let mut names: Vec<String> = self
            .inner
            .channels
            .values()
            .filter(|channel| keep(channel))
            .map(|channel| channel.config.name.clone())
            .collect();
        names.sort();
        names
    }

    /// A built-in channel's configuration.
    pub fn config(&self, channel: &str) -> Option<&ChannelConfig> {
        self.inner.channels.get(channel).map(|entry| &entry.config)
    }

    /// A built-in messaging channel's driver.
    pub fn driver(&self, channel: &str) -> Option<Arc<dyn ChannelDriver>> {
        self.inner.channels.get(channel)?.driver().cloned()
    }

    /// The channel named `name`: a built-in one, else the resolver's.
    pub async fn resolve(&self, name: &str) -> Result<ResolvedChannel, ChannelError> {
        if let Some(channel) = self.inner.channels.get(name) {
            return Ok(channel.clone());
        }
        let found = match &self.inner.resolver {
            Some(resolver) => resolver.resolve(name).await?,
            None => None,
        };
        found.ok_or_else(|| ChannelError::NotFound(format!("channel {name}")))
    }

    async fn channel(&self, channel: ChannelRef<'_>) -> Result<ResolvedChannel, ChannelError> {
        match channel {
            ChannelRef::Name(name) => self.resolve(name).await,
            ChannelRef::Resolved(channel) => Ok(channel.clone()),
        }
    }

    /// Answer one request. Errors become responses: a channel request comes
    /// from outside and always gets an HTTP answer.
    pub async fn handle<'a>(
        &self,
        channel: impl Into<ChannelRef<'a>>,
        request: &ChannelRequest,
    ) -> ChannelResponse {
        let channel = channel.into();
        match self.try_handle(channel, request).await {
            Ok(response) => response,
            Err(error) => {
                let name = match channel {
                    ChannelRef::Name(name) => name,
                    ChannelRef::Resolved(channel) => channel.name(),
                };
                if error.status() >= 500 {
                    warn!(channel = name, %error, "channel request failed");
                } else {
                    debug!(channel = name, %error, "channel request refused");
                }
                error.to_response()
            }
        }
    }

    /// [`handle`](Self::handle), with the error kept.
    pub async fn try_handle<'a>(
        &self,
        channel: impl Into<ChannelRef<'a>>,
        request: &ChannelRequest,
    ) -> Result<ChannelResponse, ChannelError> {
        let channel = self.channel(channel.into()).await?;
        let driver = channel.require_driver()?;
        let egress = self
            .inner
            .egress
            .clone()
            .map(|egress| self.inner.port.attachment_egress(&channel.config, egress));
        match driver.receive_with_egress(request, egress).await? {
            Inbound::Respond(response) => Ok(response),
            Inbound::Ignore => Ok(ChannelResponse::ignored()),
            Inbound::Message(message) => self.accept(&channel, &driver, *message).await,
            Inbound::Control(control) => self.control(&channel, &driver, *control).await,
            Inbound::Decision(decision) => self.decide(&channel, &driver, *decision).await,
            Inbound::Reaction(reaction) => self.react(&channel, *reaction).await,
        }
    }

    /// Start a conversation from this side: a new session whose replies go to
    /// `target`. Used by schedules and other proactive posts. Returns the
    /// session id.
    pub async fn start<'a>(
        &self,
        channel: impl Into<ChannelRef<'a>>,
        target: DeliveryTarget,
        text: &str,
    ) -> Result<String, ChannelError> {
        let channel = self.channel(channel.into()).await?;
        let driver = channel.require_driver()?;
        let session_id = self
            .inner
            .port
            .create_session(NewChannelSession {
                channel: channel.config.clone(),
                binding_key: None,
                title: title_for(text),
                metadata: json!({ "channel": channel.name(), "kind": channel.platform() }),
            })
            .await?;
        let message = InputMessage::user(text).with_metadata("channel", json!(channel.name()));
        self.send_and_deliver(&channel, &driver, &session_id, message, target)
            .await?;
        Ok(session_id)
    }

    /// Send `message` on an existing session of `channel` and deliver that
    /// turn's replies to `target`. For a host that picked the session itself
    /// (a scheduled run, an operator's post). A message that steers a running
    /// turn gets no delivery of its own.
    pub async fn send<'a>(
        &self,
        channel: impl Into<ChannelRef<'a>>,
        session_id: &str,
        message: InputMessage,
        target: DeliveryTarget,
    ) -> Result<SendOutcome, ChannelError> {
        let channel = self.channel(channel.into()).await?;
        let driver = channel.require_driver()?;
        let message = with_channel(message, channel.name());
        self.send_and_deliver(&channel, &driver, session_id, message, target)
            .await
    }

    /// Send `message` in conversation `key` of messaging channel `channel`
    /// and deliver that turn's replies to `target`: the session a platform
    /// message under the same key would land in, created and bound on first
    /// use. For a schedule that speaks in an existing conversation (a Slack
    /// DM) rather than opening a new one, as [`start`](Self::start) does.
    pub async fn send_in_conversation<'a>(
        &self,
        channel: impl Into<ChannelRef<'a>>,
        key: &str,
        message: InputMessage,
        target: DeliveryTarget,
    ) -> Result<(Conversation, SendOutcome), ChannelError> {
        let channel = self.channel(channel.into()).await?;
        let driver = channel.require_driver()?;
        let title = message
            .content
            .iter()
            .find_map(|part| part.as_text())
            .unwrap_or_default();
        let conversation = self.prepare_conversation(&channel, key, title).await?;
        let message = with_channel(message, channel.name());
        let outcome = self
            .send_and_deliver(&channel, &driver, &conversation.session_id, message, target)
            .await?;
        Ok((conversation, outcome))
    }

    /// Create and bind a messaging conversation without admitting an input.
    /// Durable producers commit preparation before sending to another journal.
    pub async fn prepare_conversation<'a>(
        &self,
        channel: impl Into<ChannelRef<'a>>,
        key: &str,
        title: &str,
    ) -> Result<Conversation, ChannelError> {
        let channel = self.channel(channel.into()).await?;
        channel.require_driver()?;
        let conversation = match self.inner.store.session_for(channel.name(), key).await? {
            Some(session_id) => Conversation {
                session_id,
                created: false,
            },
            None => {
                let created = self
                    .inner
                    .port
                    .create_session(NewChannelSession {
                        channel: channel.config.clone(),
                        binding_key: Some(key.to_string()),
                        title: title_for(title),
                        metadata: json!({
                            "channel": channel.name(),
                            "kind": channel.platform(),
                            "binding_key": key,
                        }),
                    })
                    .await?;
                self.bind_created(&channel, key, created).await?
            }
        };
        Ok(conversation)
    }

    /// The session behind conversation `key` of streaming channel `channel`,
    /// created and bound on first use. `title` names a new session.
    pub async fn conversation<'a>(
        &self,
        channel: impl Into<ChannelRef<'a>>,
        key: &str,
        title: &str,
    ) -> Result<Conversation, ChannelError> {
        let channel = self.channel(channel.into()).await?;
        channel.require_streaming()?;
        if let Some(session_id) = self.inner.store.session_for(channel.name(), key).await? {
            return Ok(Conversation {
                session_id,
                created: false,
            });
        }
        let created = self
            .inner
            .port
            .create_session(NewChannelSession {
                channel: channel.config.clone(),
                binding_key: Some(key.to_string()),
                title: title_for(title),
                metadata: json!({
                    "channel": channel.name(),
                    "kind": channel.platform(),
                    "binding_key": key,
                }),
            })
            .await?;
        self.bind_created(&channel, key, created).await
    }

    /// Content parts for files a streaming channel received with a message
    /// (AG-UI media parts, A2A file parts), through the same intake messaging
    /// channels use: each stored as an attachment or replaced by a note. The
    /// caller adds them to the message it sends.
    /// `policy` replaces the host's for this message when the surface needs a
    /// stricter one (Public Chat's anonymous visitors).
    pub async fn attachment_parts<'a>(
        &self,
        channel: impl Into<ChannelRef<'a>>,
        session_id: Option<&str>,
        attachments: &[InboundAttachment],
        policy: Option<AttachmentPolicy>,
    ) -> Result<Vec<ContentPart>, ChannelError> {
        if attachments.is_empty() {
            return Ok(Vec::new());
        }
        let channel = self.channel(channel.into()).await?;
        Ok(self
            .intake(
                &channel.config,
                session_id,
                attachments,
                policy,
                channel.driver().and_then(|d| d.attachment_resolver()),
            )
            .await)
    }

    /// `attachments` through the intake, stored by the port for `channel`,
    /// under `policy` or the host's.
    async fn intake(
        &self,
        channel: &ChannelConfig,
        session_id: Option<&str>,
        attachments: &[InboundAttachment],
        policy: Option<AttachmentPolicy>,
        resolver: Option<&dyn super::ChannelAttachmentResolver>,
    ) -> Vec<ContentPart> {
        let store = PortStore {
            port: self.inner.port.as_ref(),
            channel,
            session_id,
        };
        AttachmentIntake {
            store: &store,
            egress: self
                .inner
                .egress
                .clone()
                .map(|egress| self.inner.port.attachment_egress(channel, egress)),
            policy: policy.unwrap_or(self.inner.attachments),
            source: &channel.name,
        }
        .parts_with_resolver(attachments, resolver)
        .await
    }

    /// A new session of streaming channel `channel` that no conversation key
    /// finds again: a one-off exchange, or one the caller continues by the
    /// session id it hands out (an A2A context). `title` names it.
    pub async fn open<'a>(
        &self,
        channel: impl Into<ChannelRef<'a>>,
        title: &str,
    ) -> Result<String, ChannelError> {
        let channel = self.channel(channel.into()).await?;
        channel.require_streaming()?;
        self.inner
            .port
            .create_session(NewChannelSession {
                channel: channel.config.clone(),
                binding_key: None,
                title: title_for(title),
                metadata: json!({ "channel": channel.name(), "kind": channel.platform() }),
            })
            .await
    }

    /// The session already bound to conversation `key` of streaming channel
    /// `channel`, if any.
    pub async fn find_conversation<'a>(
        &self,
        channel: impl Into<ChannelRef<'a>>,
        key: &str,
    ) -> Result<Option<String>, ChannelError> {
        let channel = self.channel(channel.into()).await?;
        channel.require_streaming()?;
        self.inner.store.session_for(channel.name(), key).await
    }

    /// Send `message` on a session of streaming channel `channel` and return
    /// the turn's events. Subscribes before sending, so a fast turn's first
    /// deltas are not missed.
    pub async fn stream_turn<'a>(
        &self,
        channel: impl Into<ChannelRef<'a>>,
        session_id: &str,
        message: InputMessage,
    ) -> Result<StreamTurn, ChannelError> {
        let channel = self.channel(channel.into()).await?;
        channel.require_streaming()?;
        let message = with_channel(message, channel.name());
        let events = self
            .inner
            .port
            .events(&channel.config, session_id, None)
            .await?;
        let outcome = self
            .inner
            .port
            .send(&channel.config, session_id, message)
            .await?;
        let events = match &outcome {
            SendOutcome::Pending { input_message_id } => admission::assigned_events(
                self.inner.port.clone(),
                channel.config.clone(),
                session_id.to_string(),
                input_message_id.clone(),
                events,
            ),
            SendOutcome::Started { input_message_id } => {
                turn_events(events, Some(input_message_id.clone()))
            }
            SendOutcome::Steered => turn_events(events, None),
        };
        Ok(StreamTurn { outcome, events })
    }

    /// The events of whichever turn runs next on a session of streaming
    /// channel `channel`, without sending: for a caller that answered a
    /// question or an approval and resumes the parked turn, or that waits on
    /// a turn parked on someone else. `after` is the last durable sequence the
    /// caller saw, so nothing written since is missed; `None` follows from
    /// now. Ends like [`stream_turn`](Self::stream_turn).
    pub async fn follow<'a>(
        &self,
        channel: impl Into<ChannelRef<'a>>,
        session_id: &str,
        after: Option<i64>,
    ) -> Result<ChannelEventStream, ChannelError> {
        let channel = self.channel(channel.into()).await?;
        channel.require_streaming()?;
        let events = self
            .inner
            .port
            .events(&channel.config, session_id, after)
            .await?;
        Ok(turn_events(events, None))
    }

    async fn accept(
        &self,
        channel: &ResolvedChannel,
        driver: &Arc<dyn ChannelDriver>,
        message: InboundMessage,
    ) -> Result<ChannelResponse, ChannelError> {
        let name = channel.name();
        let route = message.route();
        let binding = driver.binding(&route, channel.config.binding);
        let key = binding_key(channel.platform(), binding, &route);
        let bound = match &key {
            Some(key) => self.inner.store.session_for(name, key).await?,
            None => None,
        };
        if !driver.admit(&message, bound.as_deref()).await? {
            debug!(channel = %name, "channel: the driver declined a message");
            return Ok(ChannelResponse::ignored());
        }
        // The key is spent only by a delivery that is admitted. A platform can
        // send one message as several deliveries under one key that a policy
        // treats differently (a Slack channel mention arrives as `message` and
        // `app_mention`); recording the declined one first would drop the one
        // that would have been answered as a retry.
        let dedup_key = &message.event.dedup_key;
        if !dedup_key.is_empty() && !self.inner.store.first_sighting(name, dedup_key).await? {
            debug!(channel = %name, %dedup_key, "channel: dropped a platform retry");
            return Ok(ChannelResponse::ok(
                json!({ "ok": true, "duplicate": true }),
            ));
        }
        let (session_id, created) = match bound {
            Some(session_id) => (session_id, false),
            None => {
                let created = self.create(channel, key.clone(), &message.event).await?;
                let session_id = match &key {
                    Some(key) => self.bind_created(channel, key, created).await?,
                    None => Conversation {
                        session_id: created,
                        created: true,
                    },
                };
                if session_id.created {
                    self.backfill(channel, driver, &session_id.session_id, &message)
                        .await;
                }
                (session_id.session_id, session_id.created)
            }
        };

        let input = self
            .input_message(
                &channel.config,
                &session_id,
                &message.event,
                driver.as_ref(),
            )
            .await;
        let message_key = message
            .event
            .message_metadata
            .get(CHANNEL_MESSAGE_KEY)
            .and_then(Value::as_str)
            .map(str::to_string);
        let reply_to = message.reply_to.clone();
        let outcome = self
            .send_and_deliver(channel, driver, &session_id, input, message.reply_to)
            .await?;
        if let SendOutcome::Started { input_message_id }
        | SendOutcome::Pending { input_message_id } = &outcome
        {
            let linked = LinkedMessage {
                session_id: session_id.clone(),
                message_id: input_message_id.clone(),
            };
            // Recorded at ingress so the agent's posts find where to answer
            // without searching the session's history (2026-12-15).
            if let Err(error) = self
                .inner
                .store
                .record_input_target(name, &linked, message_key.as_deref(), &reply_to)
                .await
            {
                warn!(%session_id, %error, "channel: could not record an input's reply target");
            }
            if let Some(key) = message_key
                && let Err(error) = self.inner.store.link_message(name, &key, &linked).await
            {
                warn!(%session_id, %error, "channel: could not link an inbound message");
            }
        }
        let mut response = ChannelResponse::accepted(&session_id);
        response.body["created"] = json!(created);
        Ok(response)
    }

    /// Bind a session this host just created; when an earlier writer won the
    /// key, discard ours and use theirs.
    async fn bind_created(
        &self,
        channel: &ResolvedChannel,
        key: &str,
        created: String,
    ) -> Result<Conversation, ChannelError> {
        let bound = self.inner.store.bind(channel.name(), key, &created).await?;
        if bound == created {
            return Ok(Conversation {
                session_id: created,
                created: true,
            });
        }
        if let Err(error) = self
            .inner
            .port
            .discard_session(&channel.config, &created)
            .await
        {
            warn!(session_id = %created, %error, "channel: could not discard a session that lost its binding");
        }
        Ok(Conversation {
            session_id: bound,
            created: false,
        })
    }

    /// A platform message as session input: its text, then its attachments,
    /// each stored or replaced by a note.
    async fn input_message(
        &self,
        channel: &ChannelConfig,
        session_id: &str,
        event: &InboundChannelEvent,
        driver: &dyn ChannelDriver,
    ) -> InputMessage {
        let mut message = input_text(&channel.name, event);
        message.content.extend(
            self.intake(
                channel,
                Some(session_id),
                &event.attachments,
                None,
                driver.attachment_resolver(),
            )
            .await,
        );
        message
    }

    /// Seed a new session with the conversation's earlier messages. Best
    /// effort: a session without history still answers.
    async fn backfill(
        &self,
        channel: &ResolvedChannel,
        driver: &Arc<dyn ChannelDriver>,
        session_id: &str,
        message: &InboundMessage,
    ) {
        let context = delivery_task::delivery_context(
            &self.inner,
            &channel.config,
            driver.as_ref(),
            &message.reply_to,
        );
        let history = match driver.backfill_with_context(message, &context).await {
            Ok(history) if history.is_empty() => return,
            Ok(history) => history,
            Err(error) => {
                warn!(%session_id, %error, "channel: could not read a thread's history");
                return;
            }
        };
        let mut messages = Vec::with_capacity(history.len());
        for event in &history {
            messages.push(
                self.input_message(&channel.config, session_id, event, driver.as_ref())
                    .await,
            );
        }
        let history = messages;
        if let Err(error) = self
            .inner
            .port
            .seed(&channel.config, session_id, history)
            .await
        {
            warn!(%session_id, %error, "channel: could not seed a thread's history");
        }
    }

    async fn control(
        &self,
        channel: &ResolvedChannel,
        driver: &Arc<dyn ChannelDriver>,
        control: InboundControl,
    ) -> Result<ChannelResponse, ChannelError> {
        let binding = driver.binding(&control.route, channel.config.binding);
        let Some(key) = binding_key(driver.platform(), binding, &control.route) else {
            return Ok(ChannelResponse::ignored());
        };
        let Some(session_id) = self.inner.store.session_for(channel.name(), &key).await? else {
            return Ok(ChannelResponse::ignored());
        };
        self.inner
            .port
            .control(&channel.config, &session_id, &control.action)
            .await?;
        Ok(ChannelResponse::accepted(&session_id))
    }

    /// A reaction on a platform message the host linked. Messages it never
    /// saw, and hosts that keep no links, ignore it.
    async fn react(
        &self,
        channel: &ResolvedChannel,
        reaction: InboundReaction,
    ) -> Result<ChannelResponse, ChannelError> {
        let Some(message) = self
            .inner
            .store
            .linked_message(channel.name(), &reaction.message_key)
            .await?
        else {
            return Ok(ChannelResponse::ignored());
        };
        self.inner
            .port
            .react(&channel.config, &message, &reaction)
            .await?;
        Ok(ChannelResponse::accepted(&message.session_id))
    }

    async fn decide(
        &self,
        channel: &ResolvedChannel,
        driver: &Arc<dyn ChannelDriver>,
        decision: InboundDecision,
    ) -> Result<ChannelResponse, ChannelError> {
        // Subscribe first, as for a message: the resumed turn may be fast.
        let events = self
            .inner
            .port
            .events(&channel.config, &decision.session_id, None)
            .await?;
        let outcome = self.inner.port.decide(&channel.config, &decision).await?;
        driver
            .decided(
                &decision,
                &delivery_task::delivery_context(
                    &self.inner,
                    &channel.config,
                    driver.as_ref(),
                    &decision.reply_to,
                ),
            )
            .await;
        if let SendOutcome::Started { input_message_id }
        | SendOutcome::Pending { input_message_id } = outcome
        {
            self.spawn_delivery(
                channel.clone(),
                driver.clone(),
                decision.session_id.clone(),
                input_message_id,
                decision.reply_to.clone(),
                events,
                false,
            )
            .await?;
        }
        Ok(ChannelResponse::accepted(&decision.session_id))
    }

    async fn create(
        &self,
        channel: &ResolvedChannel,
        key: Option<String>,
        event: &InboundChannelEvent,
    ) -> Result<String, ChannelError> {
        self.inner
            .port
            .create_session(NewChannelSession {
                channel: channel.config.clone(),
                title: title_for(&event.text),
                metadata: json!({
                    "channel": channel.name(),
                    "kind": channel.platform(),
                    "binding_key": key,
                }),
                binding_key: key,
            })
            .await
    }

    async fn send_and_deliver(
        &self,
        channel: &ResolvedChannel,
        driver: &Arc<dyn ChannelDriver>,
        session_id: &str,
        message: InputMessage,
        target: DeliveryTarget,
    ) -> Result<SendOutcome, ChannelError> {
        // Subscribe first: a fast turn's first deltas land before `send`
        // returns.
        let events = self
            .inner
            .port
            .delivery_events(
                &channel.config,
                session_id,
                driver.durable_intake().then_some(0),
            )
            .await?;
        let outcome = self
            .inner
            .port
            .send(&channel.config, session_id, message)
            .await?;
        if let SendOutcome::Started { input_message_id } | SendOutcome::Pending { input_message_id } =
            &outcome
            && channel.config.delivery.replies
        {
            self.spawn_delivery(
                channel.clone(),
                driver.clone(),
                session_id.to_string(),
                input_message_id.clone(),
                target,
                events,
                false,
            )
            .await?;
        }
        Ok(outcome)
    }

    #[allow(clippy::too_many_arguments)]
    async fn spawn_delivery(
        &self,
        channel: ResolvedChannel,
        driver: Arc<dyn ChannelDriver>,
        session_id: String,
        input_message_id: String,
        mut target: DeliveryTarget,
        events: ChannelEventStream,
        pending_saved: bool,
    ) -> Result<(), ChannelError> {
        if !pending_saved {
            if driver.requires_checkpoint() {
                target
                    .extra
                    .insert(recovery::CHECKPOINT_PROTOCOL.into(), "1".into());
            }
            // A transactional store can commit the producer's receipt and
            // recovery row together. A stale retry must not recreate delivery
            // after the first task completed and removed its pending row.
            let handoff = self
                .inner
                .store
                .handoff_pending(
                    &PendingDelivery {
                        channel: channel.config.name.clone(),
                        session_id: session_id.clone(),
                        input_message_id: input_message_id.clone(),
                        target: target.clone(),
                        after_sequence: 0,
                    },
                    &self.inner.holder,
                    self.inner.lease,
                )
                .await?;
            if handoff == PendingDeliveryHandoff::AlreadyHandedOff {
                return Ok(());
            }
        }
        let inner = self.inner.clone();
        self.inner.store.spawn_delivery(Box::pin(async move {
            delivery_task::run_delivery(
                inner,
                Delivery {
                    channel,
                    driver,
                    session_id,
                    input_message_id,
                    target,
                },
                events,
            )
            .await;
        }));
        Ok(())
    }
}

/// One turn's delivery: where it comes from and where it goes.
struct Delivery {
    channel: ResolvedChannel,
    driver: Arc<dyn ChannelDriver>,
    session_id: String,
    input_message_id: String,
    target: DeliveryTarget,
}

/// `message`, tagged with the channel it came through unless it already is.
fn with_channel(message: InputMessage, channel: &str) -> InputMessage {
    match &message.metadata {
        Some(metadata) if metadata.contains_key("channel") => message,
        _ => message.with_metadata("channel", json!(channel)),
    }
}

/// One turn's events out of a session's stream: events of other turns are
/// dropped, events without a turn (ephemeral deltas) kept, and the stream ends
/// after the turn's terminal event or after the event that parks it on a
/// person or the client (`tool.call_requested`): a streaming caller answers
/// that in a later request. `turn` is `None` for a steered message: the
/// stream then follows whichever turn is running to its end.
fn turn_events(events: ChannelEventStream, turn: Option<String>) -> ChannelEventStream {
    futures::stream::unfold(Some((events, turn)), |state| async move {
        let (mut events, turn) = state?;
        loop {
            let event = events.next().await?;
            let ours = match (&turn, &event.input_message_id) {
                (Some(turn), Some(id)) => turn == id,
                _ => true,
            };
            if !ours {
                continue;
            }
            let next = if event.is_terminal() || event.event_type == TOOL_CALL_REQUESTED {
                None
            } else {
                Some((events, turn))
            };
            return Some((event, next));
        }
    })
    .boxed()
}

/// The key a message's session is found by, or `None` for a new session per
/// message.
fn binding_key(kind: &str, binding: SessionBinding, route: &InboundRoute) -> Option<String> {
    match binding {
        SessionBinding::Ephemeral => None,
        SessionBinding::Shared => Some(format!("{kind}:shared")),
        binding => {
            let mut metadata = route.routing_metadata.clone();
            if let Some(thread) = &route.thread_ref {
                metadata
                    .entry("thread_ref".into())
                    .or_insert_with(|| thread.clone());
            }
            metadata
                .entry("channel_id".into())
                .or_insert_with(|| route.reply_to.channel_id.clone());
            metadata
                .entry("user_id".into())
                .or_insert_with(|| route.actor.actor_id.clone());
            // A thread binding without a thread (a DM, a platform without
            // threads) falls back to the conversation.
            let binding =
                if binding == SessionBinding::Thread && !metadata.contains_key("thread_ref") {
                    SessionBinding::Conversation
                } else {
                    binding
                };
            build_session_routing_tag(kind, &binding, &metadata)
        }
    }
}

/// A platform message's text and metadata, without its attachments.
fn input_text(channel: &str, event: &InboundChannelEvent) -> InputMessage {
    let mut message = InputMessage::user(event.text.clone());
    for (key, value) in &event.message_metadata {
        message = message.with_metadata(key.clone(), value.clone());
    }
    message
        .with_metadata("channel", json!(channel))
        .with_external_actor(event.actor.clone())
}

fn title_for(text: &str) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    let title: String = line.chars().take(80).collect();
    if title.is_empty() {
        "Channel conversation".to_string()
    } else {
        title
    }
}

#[cfg(test)]
#[path = "host_tests.rs"]
mod tests;
