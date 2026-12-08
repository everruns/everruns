//! Bounded standalone forks: capture first, then import a closed complete child.
//! The coordinator never copies the parent's execution receipts or leases.
use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{Extension, Json, Router, routing::post};
use everruns::hosting::spi::session_commands::{SessionCommand, validate_history_seed};
use everruns_contracts::dataplane::SealedSecret;
use everruns_contracts::dataplane_seal as seal;
use everruns_contracts::typed_id::{EventId, MessageId, SessionId, TurnId};
use everruns_core::events::Event;
use everruns_core::message::{ContentPart, RuntimeMessage};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::api::Lookup;
use crate::dp::{ConfigChange, Connection};
use crate::gateway::{Gateway, parse};
use crate::session_fork_source::{Metadata, Page, ReceiptState, SourceVersion};
use crate::state::{Command, Placement, Response, SessionState, ShardId};

type ApiError = (StatusCode, String);
pub(crate) const PROTOCOL: u32 = 4;
pub(crate) const RECEIPT: &str = "framework/fork";
const IMAGE_BYTES: usize = 16 << 20;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ForkBody {
    /// Supply the same fresh id on retries after a lost HTTP reply.
    id: Option<SessionId>,
    up_to_message_id: Option<MessageId>,
}

pub(crate) fn routes() -> Router<Arc<Gateway>> {
    Router::new().route("/v1/sessions/{session}/fork", post(fork))
}

fn error(status: StatusCode, reason: impl ToString) -> ApiError {
    (status, reason.to_string())
}

fn internal(reason: impl ToString) -> ApiError {
    error(StatusCode::SERVICE_UNAVAILABLE, reason)
}

fn budget<T: Serialize>(value: &T, maximum: usize) -> Result<(), ApiError> {
    if crate::payload::encoded_len(value) > maximum {
        return Err(error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "fork exceeds bounded import budget",
        ));
    }
    Ok(())
}

async fn source(
    gateway: &Arc<Gateway>,
    parent: SessionId,
    section: &str,
    version: Option<SourceVersion>,
    after: Option<&str>,
) -> Result<Page, ApiError> {
    let path = format!("/shard/sessions/{parent}/fork-source");
    let body = json!({ "section":section, "after":after, "version":version });
    let gw = gateway.clone();
    gateway
        .with_shard(parent, move |shard| {
            let gw = gw.clone();
            let path = path.clone();
            let body = body.clone();
            async move { gw.call::<Lookup<Page>>(shard, &path, Some(&body)).await }
        })
        .await
}

async fn capture_map<T: serde::de::DeserializeOwned + Serialize>(
    gateway: &Arc<Gateway>,
    parent: SessionId,
    metadata: &Metadata,
    section: &str,
    remaining: &mut usize,
) -> Result<BTreeMap<String, T>, ApiError> {
    let mut result = BTreeMap::new();
    let mut after: Option<String> = None;
    loop {
        let page = source(
            gateway,
            parent,
            section,
            Some(metadata.version),
            after.as_deref(),
        )
        .await?;
        for (key, value) in page.items {
            *remaining = remaining
                .checked_sub(crate::payload::encoded_len(&(&key, &value)))
                .ok_or_else(|| {
                    error(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "fork storage exceeds bounded import budget",
                    )
                })?;
            result.insert(key, serde_json::from_value(value).map_err(internal)?);
        }
        if !page.more {
            return Ok(result);
        }
        let next = page
            .next
            .ok_or_else(|| internal("fork page did not advance"))?;
        if after
            .as_ref()
            .is_some_and(|after| next.as_str() <= after.as_str())
        {
            return Err(internal("fork page did not advance"));
        }
        after = Some(next);
    }
}

/// Match the hosted fork's history contract: text/media only; no half tool
/// exchanges, admitted inputs or parent command/outcome receipts.
fn event_message(event: &Event) -> Option<&RuntimeMessage> {
    use everruns_core::events::EventData;
    match &event.data {
        EventData::InputMessage(data) => Some(&data.message),
        EventData::OutputMessageCompleted(data) => Some(&data.message),
        _ => None,
    }
}

fn conversation(event: &Event) -> Option<RuntimeMessage> {
    let mut message = event_message(event)?.clone();
    message.content.retain(|part| {
        matches!(
            part,
            ContentPart::Text(_)
                | ContentPart::Image(_)
                | ContentPart::ImageFile(_)
                | ContentPart::File(_)
        )
    });
    (!message.content.is_empty()).then_some(message)
}

fn ends_turn(event: &Event) -> Option<TurnId> {
    use everruns_core::events::EventData;
    match &event.data {
        EventData::TurnCompleted(data) => Some(data.turn_id),
        EventData::TurnFailed(data) => Some(data.turn_id),
        EventData::TurnCancelled(data) => Some(data.turn_id),
        EventData::TurnSealed(data) => Some(data.turn_id),
        _ => None,
    }
}

struct History {
    wanted: Option<MessageId>,
    messages: Vec<RuntimeMessage>,
    bytes: usize,
    selected: Option<(i32, usize)>,
    selected_turn: Option<TurnId>,
    current_turn: Option<TurnId>,
    overflow: bool,
    cut: i32,
    complete: bool,
}

impl History {
    fn new(wanted: Option<MessageId>, head: i32) -> Self {
        Self {
            wanted,
            messages: Vec::new(),
            bytes: 0,
            selected: None,
            selected_turn: None,
            current_turn: None,
            overflow: false,
            cut: head,
            complete: false,
        }
    }

    fn push(&mut self, event: &Event) -> Result<(), ApiError> {
        if self.complete {
            return Ok(());
        }
        if let everruns_core::events::EventData::TurnStarted(data) = &event.data {
            self.current_turn = Some(data.turn_id);
            if self.selected.is_some() && Some(data.input_message_id) == self.wanted {
                self.selected_turn = Some(data.turn_id);
            }
        }
        let selected = self.wanted.is_some()
            && self.selected.is_none()
            && event_message(event).is_some_and(|message| Some(message.id) == self.wanted);
        if let Some(message) = conversation(event) {
            self.bytes += crate::payload::encoded_len(&message);
            if self.messages.len() == 4096 || self.bytes > 4 << 20 {
                if self.wanted.is_none() || self.selected.is_none() {
                    return Err(error(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "fork history needs at most4096 messages within4MiB",
                    ));
                }
                self.overflow = true;
            }
            if !self.overflow {
                self.messages.push(message);
            }
        }
        // A message made only of tool calls still names a valid fork cut,
        // although its calls are intentionally omitted from seeded history.
        if selected {
            self.selected = Some((event.sequence.unwrap_or(0), self.messages.len()));
            // An input can be queued during another turn. Its authoritative
            // turn is the later TurnStarted linking this exact message id.
            self.selected_turn = match &event.data {
                everruns_core::events::EventData::OutputMessageCompleted(_) => {
                    event.context.turn_id.or(self.current_turn)
                }
                _ => None,
            };
        }
        if self.selected_turn.is_some() && ends_turn(event) == self.selected_turn {
            if self.overflow {
                return Err(error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "fork history exceeds4MiB",
                ));
            }
            self.cut = event.sequence.unwrap_or(self.cut);
            self.complete = true;
        }
        if ends_turn(event) == self.current_turn {
            self.current_turn = None;
        }
        Ok(())
    }

    fn finish(mut self) -> Result<(Vec<RuntimeMessage>, i32), ApiError> {
        if self.wanted.is_some() && !self.complete {
            let (cut, len) = self
                .selected
                .ok_or_else(|| error(StatusCode::NOT_FOUND, "fork message not found"))?;
            self.cut = cut;
            self.messages.truncate(len);
        }
        validate_history_seed(&self.messages).map_err(internal)?;
        Ok((self.messages, self.cut))
    }
}

async fn history(
    gateway: &Arc<Gateway>,
    parent: SessionId,
    head: i32,
    wanted: Option<MessageId>,
) -> Result<(Vec<RuntimeMessage>, i32), ApiError> {
    let mut cursor = 0;
    let mut history = History::new(wanted, head);
    loop {
        let page = crate::gateway_v1::read_events_page(gateway, parent, cursor, head).await?;
        let last = page.events.last().and_then(|event| event.sequence);
        for event in page.events {
            history.push(&event)?;
        }
        if history.complete || !page.more {
            return history.finish();
        }
        cursor = last
            .filter(|last| *last > cursor)
            .ok_or_else(|| internal("fork history page did not advance"))?;
    }
}

/// Rebind stored session secrets through authenticated encryption, never copy
/// their ciphertext under a different session id. Sandboxes always start fresh.
fn reseal_session_secrets(
    key: &seal::Key,
    key_id: &str,
    org: &str,
    parent: SessionId,
    child: SessionId,
    stored: BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, ApiError> {
    let mut result = BTreeMap::new();
    for (name, stored) in stored {
        if name == everruns_contracts::session_sandbox::SESSION_SANDBOX_SECRET_NAME {
            continue;
        }
        let plain =
            seal::open_session_secret(key, key_id, org, &parent.to_string(), &name, &stored)
                .map_err(|_| internal("parent secret could not be opened"))?;
        let sealed = seal::seal_session_secret(key, key_id, org, &child.to_string(), &name, &plain)
            .map_err(|_| internal("fork secret could not be sealed"))?;
        result.insert(name, sealed);
    }
    Ok(result)
}

fn scoped_name(name: &str, parent: SessionId, child: SessionId) -> Result<String, ApiError> {
    let old = format!("@{}", crate::install::session_scope(&parent.to_string()));
    let prefix = name
        .strip_suffix(&old)
        .ok_or_else(|| internal("credential is outside parent scope"))?;
    Ok(crate::install::scoped(
        prefix,
        &crate::install::session_scope(&child.to_string()),
    ))
}

fn credential_changes(
    key: &seal::Key,
    key_id: &str,
    org: &str,
    parent: SessionId,
    child: SessionId,
    secrets: Vec<SealedSecret>,
    connections: Vec<Connection>,
) -> Result<Vec<Value>, ApiError> {
    let mut changes = Vec::new();
    for secret in secrets {
        if secret.data_key_id != key_id {
            return Err(internal("parent credential key changed; retry fork"));
        }
        let name = scoped_name(&secret.secret_id, parent, child)?;
        let plain = seal::unseal(key, org, &secret)
            .map_err(|_| internal("parent credential could not be opened"))?;
        let sealed = seal::seal_with_source(
            key,
            key_id,
            org,
            &name,
            1,
            seal::SecretPlaintext {
                bytes: &plain,
                source: secret.source,
            },
            seal::random_nonce(),
        )
        .map_err(|_| internal("fork credential could not be sealed"))?;
        changes.push(ConfigChange::Secret(sealed).to_value());
    }
    for mut connection in connections {
        connection.connection_id = scoped_name(&connection.connection_id, parent, child)?;
        let parent_scope = format!("@{}", crate::install::session_scope(&parent.to_string()));
        if connection.token_secret_id.ends_with(&parent_scope) {
            connection.token_secret_id = scoped_name(&connection.token_secret_id, parent, child)?;
        } else if connection.token_secret_id.contains("@session.") {
            return Err(internal("credential binding names another session"));
        }
        changes.push(ConfigChange::Connection(connection).to_value());
    }
    budget(&changes, CREDENTIAL_BYTES)?;
    if changes.len() > CREDENTIAL_CHANGES {
        return Err(error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "fork credential count exceeds setup budget",
        ));
    }
    Ok(changes)
}

async fn credentials(
    gateway: &Arc<Gateway>,
    metadata: &Metadata,
    parent: SessionId,
    child: SessionId,
    key: &seal::Key,
    key_id: &str,
) -> Result<(Vec<Value>, SourceVersion), ApiError> {
    let directory = gateway.directory_shard()?;
    let mut version = None;
    let mut sections: Vec<Vec<Value>> = Vec::new();
    for section in ["secrets", "connections"] {
        let mut values = Vec::new();
        let mut after: Option<String> = None;
        let mut size = 0;
        loop {
            let body = json!({ "section":section, "after":after, "version":version });
            let path = format!("/shard/orgs/{}/fork-config/{parent}", metadata.tenant);
            let page: Page = gateway.call(directory, &path, Some(&body)).await?;
            version = Some(page.version);
            for (_, value) in page.items {
                size += crate::payload::encoded_len(&value);
                if size > IMAGE_BYTES {
                    return Err(error(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "fork credentials exceed import budget",
                    ));
                }
                values.push(value);
            }
            if !page.more {
                break;
            }
            let next = page
                .next
                .ok_or_else(|| internal("credential page did not advance"))?;
            if after
                .as_ref()
                .is_some_and(|after| next.as_str() <= after.as_str())
            {
                return Err(internal("credential page did not advance"));
            }
            after = Some(next);
        }
        sections.push(values);
    }
    let connections = sections
        .pop()
        .unwrap_or_default()
        .into_iter()
        .map(serde_json::from_value)
        .collect::<Result<Vec<Connection>, _>>()
        .map_err(internal)?;
    let secrets = sections
        .pop()
        .unwrap_or_default()
        .into_iter()
        .map(serde_json::from_value)
        .collect::<Result<Vec<SealedSecret>, _>>()
        .map_err(internal)?;
    Ok((
        credential_changes(
            key,
            key_id,
            &metadata.tenant,
            parent,
            child,
            secrets,
            connections,
        )?,
        version.unwrap_or_default(),
    ))
}

struct Snapshot {
    messages: Vec<RuntimeMessage>,
    files: BTreeMap<String, crate::files::Entry>,
    values: BTreeMap<String, String>,
    secrets: BTreeMap<String, String>,
    receipt: Value,
}

fn image(
    metadata: Metadata,
    child: SessionId,
    snapshot: Snapshot,
    now: i64,
) -> Result<SessionState, ApiError> {
    let Snapshot {
        messages,
        files,
        values,
        secrets,
        receipt,
    } = snapshot;
    let mut state = SessionState {
        definition: crate::state::definitions::intern(metadata.definition),
        agent: metadata.agent,
        created_ms: now,
        tenant: Some(metadata.tenant),
        labels: metadata.labels,
        generation: 1,
        importing: true,
        ..Default::default()
    };
    state.platform.agent_ref = metadata.agent_ref;
    state.platform.memory = metadata.memory;
    state.platform.servers = metadata.servers;
    state.platform.owner = metadata.owner;
    state.record = metadata.record;
    state.record.revision = 0;
    for (ordinal, command) in [
        SessionCommand::Create {
            binding: serde_json::to_value(metadata.binding).map_err(internal)?,
        },
        SessionCommand::Configure {
            id: format!("fork-configuration-{child}"),
            patch: metadata.configuration,
        },
        SessionCommand::Seed {
            id: format!("fork-history-{child}"),
            messages,
        },
    ]
    .into_iter()
    .enumerate()
    {
        let seed = EventId::from_uuid(uuid::Uuid::new_v5(
            &child.uuid(),
            format!("fork-image-{ordinal}").as_bytes(),
        ));
        state.command(child, command, now, seed).map_err(internal)?;
    }
    state.authority.values = values;
    state.authority.secrets = secrets;
    state.authority.records.insert(RECEIPT.into(), receipt);
    let readonly_directories: Vec<_> = files
        .iter()
        .filter(|(_, entry)| entry.dir && entry.readonly)
        .map(|(path, _)| path.clone())
        .collect();
    let changes = files
        .into_iter()
        .map(|(path, entry)| {
            if entry.dir {
                crate::files::Change::Mkdir { path }
            } else {
                crate::files::Change::Put {
                    path,
                    encoding: entry.encoding,
                    content: entry.content,
                    size: entry.size,
                    readonly: entry.readonly,
                    if_absent: true,
                    expected: None,
                }
            }
        })
        .collect();
    let result = state
        .files
        .commit(format!("fork-files-{child}"), changes, now);
    if result.get("refused").is_some() {
        return Err(error(StatusCode::CONFLICT, "fork workspace was refused"));
    }
    for path in readonly_directories {
        if let Some(entry) = state.files.entries.get_mut(&path) {
            entry.readonly = true;
        }
    }
    budget(&state, IMAGE_BYTES)?;
    Ok(state)
}

async fn read_receipt(
    gateway: &Arc<Gateway>,
    child: SessionId,
) -> Result<Option<(ShardId, ReceiptState)>, ApiError> {
    let mut shard = match gateway.locate(child).await {
        Ok(shard) => shard,
        Err((StatusCode::NOT_FOUND, _)) => return Ok(None),
        Err(error) => return Err(error),
    };
    for _ in 0..16 {
        let receipt: Lookup<ReceiptState> = gateway
            .call(
                shard,
                &format!("/shard/sessions/{child}/fork-receipt"),
                None,
            )
            .await?;
        match receipt {
            Lookup::Here(receipt) => return Ok(Some((shard, receipt))),
            Lookup::Moved { shard: moved } => {
                shard = moved;
                gateway.forget(child);
            }
            Lookup::Missing => return Ok(None),
        }
    }
    Err(internal("fork moved too often; retry"))
}

fn verify_receipt(receipt: &ReceiptState, request: &Value) -> Result<Value, ApiError> {
    receipt
        .record
        .as_ref()
        .filter(|record| record["request"] == *request)
        .cloned()
        .ok_or_else(|| {
            error(
                StatusCode::CONFLICT,
                "fork id already belongs to another session or request",
            )
        })
}

async fn finish(
    gateway: &Arc<Gateway>,
    install: &crate::install::Install,
    child: SessionId,
    request: &Value,
) -> Result<Value, ApiError> {
    if request["install"] != install.id {
        return Err(error(
            StatusCode::NOT_FOUND,
            "fork does not belong to this install",
        ));
    }
    let (shard, receipt) = read_receipt(gateway, child)
        .await?
        .ok_or_else(|| internal("fork image is missing"))?;
    let record = verify_receipt(&receipt, request)?;
    if receipt.importing {
        let org = record["tenant"]
            .as_str()
            .ok_or_else(|| internal("fork group is missing"))?;
        let changes: Vec<Value> =
            serde_json::from_value(record["credentials"].clone()).map_err(internal)?;
        let hash = record["request_hash"]
            .as_str()
            .ok_or_else(|| internal("fork receipt is invalid"))?
            .to_owned();
        if !changes.is_empty() {
            let directory = gateway.directory_shard()?;
            match gateway
                .propose(
                    directory,
                    &Command::CopyForkCredentials {
                        org: org.to_owned(),
                        session: child,
                        request_hash: hash.clone(),
                        changes,
                    },
                )
                .await?
            {
                Response::Ok | Response::Duplicate => {}
                other => {
                    return Err(error(
                        StatusCode::CONFLICT,
                        format!("fork credential setup refused: {other:?}"),
                    ));
                }
            }
        }
        if receipt.placement == Placement::Prepared {
            match gateway
                .propose(
                    shard,
                    &Command::Activate {
                        session: child,
                        generation: receipt.generation,
                    },
                )
                .await?
            {
                Response::Ok | Response::Duplicate => {}
                other => {
                    return Err(error(
                        StatusCode::CONFLICT,
                        format!("fork activation refused: {other:?}"),
                    ));
                }
            }
        }
        let shard = gateway.locate(child).await?;
        let hash = record["request_hash"]
            .as_str()
            .ok_or_else(|| internal("fork receipt is invalid"))?
            .to_owned();
        match gateway
            .propose(
                shard,
                &Command::FinishFork {
                    session: child,
                    request_hash: hash,
                },
            )
            .await?
        {
            Response::Ok | Response::Duplicate => {}
            other => {
                return Err(error(
                    StatusCode::CONFLICT,
                    format!("fork completion refused: {other:?}"),
                ));
            }
        }
    }
    let gw = gateway.clone();
    let view: crate::api::SessionView = gateway
        .with_shard(child, move |shard| {
            let gw = gw.clone();
            async move {
                gw.call(shard, &format!("/shard/sessions/{child}"), None)
                    .await
            }
        })
        .await?;
    let mut result =
        serde_json::to_value(crate::session_dto::SessionResponse::from(view)).map_err(internal)?;
    result["forked_from_session_id"] = request["parent"].clone();
    result["forked_from_sequence"] = record["cut"].clone();
    Ok(result)
}

async fn fork(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<Extension<crate::install::Caller>>,
    Path(parent): Path<String>,
    Json(body): Json<ForkBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let install = gateway
        .install()
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "this gateway runs no install"))?;
    if caller.is_none() {
        return Err(error(StatusCode::UNAUTHORIZED, "install caller required"));
    }
    let parent = parse(&parent)?;
    let child = body.id.unwrap_or_default();
    if child == parent {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "fork needs a new session id",
        ));
    }
    // Check the ratchet before private source calls: generic shard transport
    // retries non-success responses, so a private protocol conflict would
    // otherwise become a misleading availability timeout. Every possible
    // directory/authority receiver must decode the new fork commands first.
    gateway.refresh_registry().await;
    let shards: Vec<_> = gateway.topology()?.shards.keys().copied().collect();
    for shard in shards {
        crate::session_lifecycle::require_protocol(&gateway, shard).await?;
    }
    let request = json!({"install":install.id,"parent":parent,"child":child,"up_to_message_id":body.up_to_message_id});
    if let Some((_, receipt)) = read_receipt(&gateway, child).await? {
        verify_receipt(&receipt, &request)?;
        return Ok((
            StatusCode::CREATED,
            Json(finish(&gateway, &install, child, &request).await?),
        ));
    }
    let metadata = source(&gateway, parent, "metadata", None, None)
        .await?
        .metadata
        .ok_or_else(|| internal("parent metadata is missing"))?;
    if install.group_of(&metadata.labels)? != metadata.tenant {
        return Err(error(
            StatusCode::NOT_FOUND,
            "parent does not belong to this install",
        ));
    }
    let (key, key_id) = install
        .existing_data_key(&gateway, &metadata.tenant)
        .await?;
    let (messages, cut) = history(&gateway, parent, metadata.head, body.up_to_message_id).await?;
    let mut remaining = IMAGE_BYTES
        .checked_sub(
            crate::payload::encoded_len(&metadata) + crate::payload::encoded_len(&messages),
        )
        .ok_or_else(|| error(StatusCode::PAYLOAD_TOO_LARGE, "fork exceeds import budget"))?;
    let files = capture_map(&gateway, parent, &metadata, "files", &mut remaining).await?;
    let values = capture_map(&gateway, parent, &metadata, "values", &mut remaining).await?;
    let secrets = capture_map(&gateway, parent, &metadata, "secrets", &mut remaining).await?;
    let secrets = reseal_session_secrets(&key, &key_id, &metadata.tenant, parent, child, secrets)?;
    let (credentials, group_config_version) =
        credentials(&gateway, &metadata, parent, child, &key, &key_id).await?;
    remaining
        .checked_sub(crate::payload::encoded_len(&credentials))
        .ok_or_else(|| {
            error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "fork credentials exceed import budget",
            )
        })?;
    // Final CAS read catches storage-only mutations as well as new messages.
    source(&gateway, parent, "metadata", Some(metadata.version), None).await?;
    let directory = gateway.directory_shard()?;
    let checked: Page = gateway
        .call(
            directory,
            &format!("/shard/orgs/{}/fork-config/{parent}", metadata.tenant),
            Some(&json!({ "section":"secrets", "version":group_config_version })),
        )
        .await?;
    debug_assert_eq!(checked.version, group_config_version);
    let receipt = json!({"request_hash":hex::encode(Sha256::digest(serde_json::to_vec(&request).map_err(internal)?)),"request":request,"tenant":metadata.tenant,"cut":cut,"group_config_version":group_config_version,"credentials":credentials});
    let image = tokio::task::spawn_blocking(move || {
        image(
            metadata,
            child,
            Snapshot {
                messages: messages,
                files: files,
                values: values,
                secrets: secrets,
                receipt: receipt,
            },
            crate::node::now_ms(),
        )
    })
    .await
    .map_err(internal)??;
    // Place first, as ordinary create does. A missing or PREPARED/importing
    // child is closed to user input until the entire fork has completed.
    let shard = gateway.locate(parent).await?;
    let response = gateway.place_entry(child, shard, 1, 0).await?;
    let shard = match response {
        Response::Ok | Response::Duplicate => shard,
        Response::Placement {
            current: Some(current),
        } => current.shard,
        other => {
            return Err(error(
                StatusCode::CONFLICT,
                format!("fork placement refused: {other:?}"),
            ));
        }
    };
    match gateway
        .propose(
            shard,
            &Command::ImportFork {
                session: child,
                image: Box::new(image),
            },
        )
        .await?
    {
        Response::Ok | Response::Duplicate => {}
        other => {
            return Err(error(
                StatusCode::CONFLICT,
                format!("fork import refused: {other:?}"),
            ));
        }
    }
    Ok((
        StatusCode::CREATED,
        Json(finish(&gateway, &install, child, &request).await?),
    ))
}

/// A new child may be absent or the identical fork. This authority-side
/// precondition protects plans built from an empty child outside the shard:
/// even a legacy generation-zero session cannot be replaced by the image.
pub(crate) fn import_guard(
    session: SessionId,
    image: &SessionState,
    held: Option<&SessionState>,
    forwarded: bool,
) -> Option<Response> {
    let Some(record) = image.authority.records.get(RECEIPT) else {
        return Some(Response::Rejected {
            reason: "fork image has no receipt".into(),
        });
    };
    if image.generation != 1
        || !image.importing
        || image.authority.holder.is_some()
        || !image.authority.pending_inputs.is_empty()
        || image.authority.open.is_some()
        || record["request"]["child"] != session.to_string()
        || record["request"]["parent"] == session.to_string()
        || record["tenant"].as_str() != image.tenant.as_deref()
    {
        return Some(Response::Rejected {
            reason: "invalid fork image".into(),
        });
    }
    if forwarded {
        return Some(Response::Rejected {
            reason: "fork id was already used".into(),
        });
    }
    held.map(|held| {
        if held.authority.records.get(RECEIPT).is_some_and(|previous| {
            previous["request"] == record["request"]
                && previous["request_hash"] == record["request_hash"]
        }) {
            Response::Duplicate
        } else {
            Response::Rejected {
                reason: "fork id already belongs to another session".into(),
            }
        }
    })
}

/// Only this narrow, protocol-gated transition can open a prepared fork.
/// Receipt contents come from the trusted coordinator, not request JSON.
pub(crate) fn ready(state: &mut SessionState, request_hash: &str) -> Response {
    let Some(receipt) = state.authority.records.get_mut(RECEIPT) else {
        return Response::Rejected {
            reason: "not a fork".into(),
        };
    };
    if request_hash.len() != 64 || receipt["request_hash"] != request_hash {
        return Response::Rejected {
            reason: "fork receipt does not match".into(),
        };
    }
    if !state.importing {
        return Response::Duplicate;
    }
    if state.placement != Placement::Live {
        return Response::Frozen;
    }
    if let Some(object) = receipt.as_object_mut() {
        object.remove("credentials");
    }
    state.importing = false;
    Response::Ok
}

#[cfg(test)]
#[path = "session_fork_tests.rs"]
mod tests;

const CREDENTIAL_BYTES: usize = 1 << 20;
const CREDENTIAL_CHANGES: usize = 128;
pub(super) fn credential_receipt_id(session: SessionId) -> String {
    crate::install::scoped(
        "agentd.fork",
        &crate::install::session_scope(&session.to_string()),
    )
}

/// The directory commits the namespace copy and its receipt in one command.
/// A lost reply cannot reapply old bindings over a later operator edit.
pub(crate) fn copy_credentials(
    config: &mut crate::control::OrgConfig,
    session: SessionId,
    request_hash: &str,
    changes: Vec<Value>,
) -> Response {
    let reject = |reason: &str| Response::Rejected {
        reason: reason.to_owned(),
    };
    if config.stopped() {
        return reject("fork group is stopped");
    }
    let receipt_id = credential_receipt_id(session);
    if let Some(receipt) = config.connections.get(&receipt_id) {
        return if receipt.kind == "agentd_fork_receipt"
            && receipt.settings["request_hash"] == request_hash
        {
            Response::Duplicate
        } else {
            reject("fork credential receipt does not match")
        };
    }
    if request_hash.len() != 64
        || !request_hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        || changes.len() > CREDENTIAL_CHANGES
        || crate::payload::encoded_len(&changes) > CREDENTIAL_BYTES
    {
        return reject("fork credential copy exceeds setup budget");
    }
    let Some(next_version) = config.applied_version.checked_add(1) else {
        return reject("group configuration version exhausted");
    };
    let suffix = format!("@{}", crate::install::session_scope(&session.to_string()));
    let mut secrets = BTreeMap::new();
    let mut connections = BTreeMap::new();
    for change in changes {
        match ConfigChange::parse(&change) {
            Some(ConfigChange::Secret(secret)) => {
                if !secret.secret_id.ends_with(&suffix)
                    || secret.revision != 1
                    || config
                        .data_key
                        .as_ref()
                        .is_none_or(|key| key.data_key_id != secret.data_key_id)
                    || config
                        .secrets
                        .get(&secret.secret_id)
                        .is_some_and(|held| held != &secret)
                {
                    return reject("fork credential target is not empty");
                }
                if secrets.insert(secret.secret_id.clone(), secret).is_some() {
                    return reject("duplicate fork credential");
                }
            }
            Some(ConfigChange::Connection(connection)) => {
                if !connection.connection_id.ends_with(&suffix)
                    || connection.connection_id == receipt_id
                    || config
                        .connections
                        .get(&connection.connection_id)
                        .is_some_and(|held| held != &connection)
                {
                    return reject("fork binding target is not empty");
                }
                if connections
                    .insert(connection.connection_id.clone(), connection)
                    .is_some()
                {
                    return reject("duplicate fork binding");
                }
            }
            _ => return reject("unsupported fork credential change"),
        }
    }
    for connection in connections.values() {
        if connection.token_secret_id.contains("@session.")
            && !connection.token_secret_id.ends_with(&suffix)
        {
            return reject("fork binding names another session");
        }
        if !connection.token_secret_id.is_empty()
            && !secrets.contains_key(&connection.token_secret_id)
            && !config.secrets.contains_key(&connection.token_secret_id)
        {
            return reject("fork binding credential is missing");
        }
    }
    config.secrets.extend(secrets);
    config.connections.extend(connections);
    config.connections.insert(
        receipt_id.clone(),
        Connection {
            connection_id: receipt_id,
            kind: "agentd_fork_receipt".into(),
            settings: json!({"request_hash":request_hash}),
            token_secret_id: String::new(),
            refresh_owner: Default::default(),
        },
    );
    config.applied_version = next_version;
    Response::Ok
}
