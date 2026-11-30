//! Host-owned Discord Gateway lifecycle. One expiring PostgreSQL owner per
//! channel prevents competing identifies across replicas. Channelkit normalizes
//! authenticated dispatches; the shared host owns sessions, dedup and recovery.
use everruns_contracts::runtime::channel::{ChannelDriver, ChannelRequest};
use everruns_core::channel_runtime::ResolvedChannel;
use everruns_integrations::discord_channel::{Discord, DiscordConfig};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::Arc,
    time::Duration,
};
use tokio::{task::JoinHandle, time};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use crate::{
    background::supervised_task::TaskSupervisor,
    channels::host::ServerChannels,
    domains::agent_channels::ingress::{channel_liveness, row_to_ingress},
    storage::{EncryptionService, StorageBackend},
};

#[derive(Clone)]
struct State {
    db: Arc<StorageBackend>,
    encryption: Option<Arc<EncryptionService>>,
    channels: Arc<ServerChannels>,
    owner: Uuid,
}
pub(crate) fn spawn(
    supervisor: &mut TaskSupervisor,
    db: Arc<StorageBackend>,
    encryption: Option<Arc<EncryptionService>>,
    channels: Arc<ServerChannels>,
) {
    let state = State {
        db: Arc::new(db.for_background()),
        encryption,
        channels,
        owner: Uuid::new_v4(),
    };
    supervisor.track("discord_gateway", tokio::spawn(supervise(state)));
}
struct Running {
    fingerprint: u64,
    handle: JoinHandle<()>,
}
impl Drop for Running {
    fn drop(&mut self) {
        self.handle.abort();
    }
}
fn fingerprint(config: &DiscordConfig) -> u64 {
    let mut hash = DefaultHasher::new();
    // Hash in memory only. Never log credentials or their fingerprints.
    if let Ok(bytes) = serde_json::to_vec(config) {
        bytes.hash(&mut hash);
    }
    hash.finish()
}
async fn supervise(state: State) {
    let mut running: HashMap<Uuid, Running> = HashMap::new();
    loop {
        if let Ok(rows) = state.db.list_enabled_discord_ingress_channels().await {
            let mut wanted = HashMap::new();
            for row in rows {
                let Ok((context, channel)) = row_to_ingress(state.encryption.as_ref(), row) else {
                    continue;
                };
                if channel_liveness(&context, &channel).is_err() {
                    continue;
                }
                if let Ok(config) = serde_json::from_value::<DiscordConfig>(channel.channel_config)
                    && config.validate()
                    && !config.bot_token.is_empty()
                {
                    wanted.insert(channel.internal_id, config);
                }
            }
            running.retain(|id, task| {
                !task.handle.is_finished()
                    && wanted
                        .get(id)
                        .is_some_and(|config| fingerprint(config) == task.fingerprint)
            });
            for (id, config) in wanted {
                running.entry(id).or_insert_with(|| Running {
                    fingerprint: fingerprint(&config),
                    handle: tokio::spawn(hold(state.clone(), id, config)),
                });
            }
        }
        time::sleep(Duration::from_secs(10)).await;
    }
}
async fn claim(state: &State, id: Uuid) -> anyhow::Result<()> {
    match time::timeout(
        Duration::from_secs(5),
        state.db.claim_discord_gateway(id, state.owner),
    )
    .await
    {
        Ok(Ok(true)) => Ok(()),
        _ => anyhow::bail!("Discord Gateway ownership unavailable"),
    }
}
#[derive(Default)]
struct Session {
    id: Option<String>,
    sequence: Option<u64>,
}
async fn hold(state: State, id: Uuid, config: DiscordConfig) {
    let mut session = Session::default();
    loop {
        // Errors may contain remote payloads; expose no token, frame or URL.
        if claim(&state, id).await.is_ok()
            && serve(&state, id, &config, &mut session).await.is_err()
        {
            tracing::warn!(channel_id = %id, "Discord Gateway disconnected; reconnecting");
        }
        time::sleep(Duration::from_secs(10)).await;
    }
}
fn identify(config: &DiscordConfig, session: &Session) -> Value {
    if let (Some(id), Some(sequence)) = (&session.id, session.sequence) {
        json!({"op":6,"d":{"token":config.bot_token,"session_id":id,"seq":sequence}})
    } else {
        // GUILDS + GUILD_MESSAGES. Mentions and replies to the bot carry content
        // without the privileged MESSAGE_CONTENT intent.
        json!({"op":2,"d":{"token":config.bot_token,"intents":513,
            "properties":{"os":"linux","browser":"everruns","device":"everruns"}}})
    }
}
async fn serve(
    state: &State,
    id: Uuid,
    config: &DiscordConfig,
    session: &mut Session,
) -> anyhow::Result<()> {
    // THREAT[TM-DISCORD-001]: the credential-bearing socket has a fixed TLS
    // destination, never an address from tenant config, Gateway frames or a model.
    let mut socket =
        crate::channels::socket_transport::connect("wss://gateway.discord.gg/?v=10&encoding=json")
            .await?;
    let hello = time::timeout(Duration::from_secs(20), socket.next())
        .await?
        .ok_or_else(|| anyhow::anyhow!("Discord Gateway closed"))??;
    let body: Value = serde_json::from_slice(&hello.into_data())?;
    anyhow::ensure!(body["op"] == 10, "Missing Discord Gateway hello");
    let interval = body["d"]["heartbeat_interval"]
        .as_u64()
        .filter(|n| (1000..=120000).contains(n))
        .ok_or_else(|| anyhow::anyhow!("Invalid Discord heartbeat interval"))?;
    socket
        .send(Message::Text(identify(config, session).to_string().into()))
        .await?;
    let period = Duration::from_millis(interval);
    let mut heartbeat = time::interval_at(time::Instant::now() + period / 2, period);
    heartbeat.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
    let mut renew = time::interval(Duration::from_secs(20));
    let mut awaiting_ack = false;
    let mut jobs = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            _ = heartbeat.tick() => {
                anyhow::ensure!(!awaiting_ack, "Discord heartbeat acknowledgement missing");
                socket.send(Message::Text(json!({"op":1,"d":session.sequence}).to_string().into())).await?;
                awaiting_ack = true;
            }
            _ = renew.tick() => claim(state, id).await?,
            _ = jobs.join_next(), if !jobs.is_empty() => {},
            frame = socket.next() => {
                let frame = frame.ok_or_else(|| anyhow::anyhow!("Discord Gateway closed"))??;
                if let Message::Ping(payload) = frame { socket.send(Message::Pong(payload)).await?; continue; }
                if let Message::Close(close) = frame {
                    if close.is_some_and(|c| [4004,4007,4009,4010,4011,4012,4013,4014].contains(&u16::from(c.code))) {
                        *session = Session::default();
                        time::sleep(Duration::from_secs(60)).await;
                    }
                    return Ok(());
                }
                if !frame.is_text() { continue; }
                let frame: Value = serde_json::from_slice(&frame.into_data())?;
                match frame["op"].as_u64() {
                    Some(11) => awaiting_ack = false,
                    Some(1) => {
                        socket.send(Message::Text(json!({"op":1,"d":session.sequence}).to_string().into())).await?;
                    }
                    Some(7) => return Ok(()),
                    Some(9) => { if frame["d"] != true { *session = Session::default(); } return Ok(()); }
                    Some(0) => {
                        if frame["t"] == "READY" {
                            anyhow::ensure!(frame["d"]["user"]["id"] == config.bot_user_id, "Discord bot identity mismatch");
                            tracing::info!(channel_id = %id, "Discord Gateway ready");
                            session.id = frame["d"]["session_id"].as_str().map(str::to_owned);
                        }
                        if let Some(sequence) = frame["s"].as_u64() { session.sequence = Some(sequence); }
                        // Discard unrelated guild traffic before allocating jobs or touching the database.
                        if frame["t"] != "MESSAGE_CREATE"
                            || frame["d"]["guild_id"] != config.guild_id
                            || frame["d"]["channel_id"] != config.channel_id
                            || frame["d"]["author"]["bot"] == true
                        { continue; }
                        anyhow::ensure!(jobs.len() < 32, "Discord intake capacity reached");
                        let Some(session_id) = session.id.clone() else { continue; };
                        let state = state.clone(); let config = config.clone();
                        let sequence = session.sequence.unwrap_or_default();
                        jobs.spawn(async move {
                            if dispatch(&state, id, &config, &session_id, sequence, &frame["d"]).await.is_err() {
                                tracing::warn!(channel_id = %id, "Discord message admission failed");
                            }
                        });
                    }
                    _ => {},
                }
            }
        }
    }
}
async fn dispatch(
    state: &State,
    id: Uuid,
    config: &DiscordConfig,
    session: &str,
    sequence: u64,
    body: &Value,
) -> anyhow::Result<()> {
    claim(state, id).await?;
    let Some(row) = state.db.get_ingress_channel_by_id(id).await? else {
        return Ok(());
    };
    let (context, channel) = row_to_ingress(state.encryption.as_ref(), row)?;
    if channel_liveness(&context, &channel).is_err() {
        return Ok(());
    }
    let current: DiscordConfig = serde_json::from_value(channel.channel_config.clone())?;
    if fingerprint(&current) != fingerprint(config) {
        return Ok(());
    }
    let Some(resolved) = state.channels.resolver.channel(&context, &channel) else {
        return Ok(());
    };
    let Some(driver) = Discord::new(id.to_string(), current).gateway_dispatch(
        session,
        sequence,
        "MESSAGE_CREATE",
        body,
    )?
    else {
        return Ok(());
    };
    let driver = super::DiscordHostDriver::new(state.db.clone(), state.encryption.clone(), id)
        .with_inbound(driver.receive(&ChannelRequest::default()).await?);
    state
        .channels
        .host
        .try_handle(
            &ResolvedChannel::messaging(resolved.config, Arc::new(driver)),
            &ChannelRequest::default(),
        )
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identify_uses_only_required_intents_and_resume_retains_sequence() {
        let config: DiscordConfig = serde_json::from_value(json!({"application_id":"1","guild_id":"2","bot_user_id":"3","channel_id":"4","public_key":"00".repeat(32),"bot_token":"test-only"})).unwrap();
        assert_eq!(identify(&config, &Session::default())["d"]["intents"], 513);
        let frame = identify(
            &config,
            &Session {
                id: Some("session".into()),
                sequence: Some(42),
            },
        );
        assert_eq!(frame["op"], 6);
        assert_eq!(frame["d"]["seq"], 42);
    }
}
