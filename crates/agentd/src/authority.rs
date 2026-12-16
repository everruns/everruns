//! A session's authority under Everruns Engine.
//!
//! Engine's `SessionHosting` contract asks one consistency domain to own a
//! session's binding, admitted input, canonical journal, receipts, execution
//! epoch and wakeup obligation together. Here that domain is the shard:
//! every field here is replicated by Raft, and every rule runs in `apply`.
//! The rules follow Everruns' own volatile authority (`MemoryHosting`), with
//! two differences that come from replication:
//!
//! - Time travels in the command (`now_ms`, stamped by the accepting leader),
//!   never read while applying.
//! - Lease expiry is judged against the leader's clock in the command, so
//!   every replica fences the same writes. As in Everruns' contract
//!   (`hosting::conformance::lease_expiry`), an expired epoch can no longer
//!   write even before anyone else claims the session.
//!
//! Engine's shared command reducer (`session_commands::prepare`) is pure, so
//! every replica runs it on the same view and gets the same plan. Event ids
//! in a plan are derived from a seed the proposer chose.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;

use everruns::hosting::SessionBinding;
use everruns::hosting::spi::session_commands::{
    self, CommandReceipt, CommandView, ControlUpdate, SessionCommand,
};
use everruns_contracts::tool_types::ToolCall;
use everruns_contracts::typed_id::{EventId, MessageId, TurnId};
use everruns_core::events::{Event, EventContext, EventData, EventRequest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::types::NodeId;

#[path = "authority_batches.rs"]
pub mod batches;

/// Per-turn receipts kept for this many recent turns.
///
/// Decision: Everruns' authorities keep every receipt; a session of 5,000
/// turns would then hold about 20,000 of them in memory and in every
/// snapshot. Receipts only answer retries and waiters of recent turns, so
/// older ones are dropped: a client that retries an admission more than this
/// many turns later gets a new turn instead of the old receipt.
const KEEP_TURNS: usize = 32;

/// The fence of an append made without an execution epoch: leases start
/// at fence 1, so no holder ever has it. Only a dream's metadata-only
/// events are accepted under it ([`SessionState::append`]).
pub const NO_EPOCH: u64 = 0;

/// Turns whose outcome receipt and terminal event are kept.
///
/// Decision: those two carry the turn's whole response (about 4 KB of JSON a
/// turn with the llmsim mix, four to five times that as parsed values), and
/// the log already holds it. At 256 turns they were nine tenths of the shard
/// state: the 2026-11-15 EKS run reached 0.5 MB per session after ten turns
/// and its nodes ran out of memory near 10 000 sessions each. Only the
/// executor of a turn retries its terminal write, and it does so within the
/// turn, and a new holder only looks for the outcome of the session's last
/// turn (`checkpoint` recomputes a missing one), so the last turn is enough.
/// Kept at 4 the two were still half of the state; the admission receipts
/// above stay longer because a client may retry a message after several
/// turns ran.
const KEEP_OUTCOMES: usize = 1;

/// Epochs lost to slow renewals that are forgiven between a release or
/// progress (`SessionState::forgive`). Decision: enough for a long turn
/// through a busy stretch (each forgiven epoch is a TTL of it), few enough
/// that a turn wedging its own holder is sealed within minutes.
pub const FORGIVE_LIMIT: u32 = 8;

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}

/// The process running the session now.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Holder {
    /// Engine's holder name (one per activation).
    pub name: String,
    /// The node that took the claim, for liveness and placement.
    pub node: NodeId,
    pub fence: u64,
    /// Proposer's clock: after this the session may be claimed again.
    pub expires_ms: i64,
}

/// Engine's `ProactiveCompactionAttempt`, in a serializable shape.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProactiveAttempt {
    pub source_sequence: i64,
    pub estimated_input_tokens: u64,
    pub input_message_count: usize,
    pub source_fingerprint: [u8; 32],
}

/// Freeze receipts and execution state for snapshots without cloning every
/// idle session under the shard lock. Only writes overlapping a live copy
/// pay for a deep clone. The serialized authority stays inline.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(transparent)]
pub struct SharedAuthority(Arc<Authority>);

impl From<Authority> for SharedAuthority {
    fn from(value: Authority) -> Self {
        Self(Arc::new(value))
    }
}

impl std::ops::Deref for SharedAuthority {
    type Target = Authority;

    fn deref(&self) -> &Authority {
        &self.0
    }
}

impl std::ops::DerefMut for SharedAuthority {
    fn deref_mut(&mut self) -> &mut Authority {
        Arc::make_mut(&mut self.0)
    }
}

/// What the shard owns for one session, beside its journal (`SessionState`).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Authority {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<SessionBinding>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_at: Option<i64>,
    /// Journal position of the newest admitted input.
    #[serde(default)]
    pub inbox: i64,
    /// Input consumed by turns, as the holder reports it.
    #[serde(default)]
    pub consumed: i64,
    #[serde(default)]
    pub next_input: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder: Option<Holder>,
    /// Recent claim replies, including an empty reply when the session was
    /// busy. A lost proposal reply must not hand out another epoch.
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub claim_replies: VecDeque<(EventId, Option<Value>)>,
    /// Latest atomic event batch retry result; at most 128 positions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_reply: Option<batches::BatchReceipt>,
    /// Recent release replies, including a lost-lease answer. Replaying a
    /// release must not change a newer holder or finish a turn twice.
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub release_replies: VecDeque<(EventId, Option<bool>)>,
    /// The newest epoch handed out.
    #[serde(default)]
    pub fence: u64,
    #[serde(default)]
    pub attempts: u32,
    /// Epochs forgiven since the last release or progress, and the newest
    /// forgiven (`forgive`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub forgiven: u32,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub forgiven_fence: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel: Option<i64>,
    #[serde(default)]
    pub cancel_reported: bool,
    #[serde(default)]
    pub resume_generation: u64,
    #[serde(default)]
    pub resume_claimed: u64,
    #[serde(default)]
    pub runnable: bool,
    #[serde(default)]
    pub suspended: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_input: Option<MessageId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<ToolCall>,
    #[serde(default)]
    pub human_waits: everruns_core::human_wait::HumanWaitState,
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    pub finalizing: HashSet<TurnId>,
    /// Framework receipts (`assignment/`, `outcome/`, `configuration`, ...).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub records: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub pending_inputs: VecDeque<i64>,
    /// Retained command replies, by command key.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub commands: HashMap<String, CommandReceipt>,
    #[serde(default)]
    pub has_history: bool,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub target_cancels: HashMap<MessageId, i64>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub terminal: HashMap<TurnId, Event>,
    /// Session values and secrets (Everruns `SessionStorageStore`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, String>,
    /// Recent TakeValue replies survive lost proposal responses. Bounded so
    /// a long-running session cannot retain every consumed value.
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub take_replies: VecDeque<(EventId, Option<String>)>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub secrets: BTreeMap<String, String>,
    /// When each value and secret was first set and last changed, in ms
    /// (the Storage tab's `created_at`, `updated_at`), keyed as
    /// [`stamp_key`] writes them. Absent for ones set before shards kept
    /// them; those show no time.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stamps: BTreeMap<String, Stamp>,
    /// The runtime's session record (Everruns `RuntimeSessionStore`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<Value>,
    /// Proactive compaction attempts, by `provider/model`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub proactive: BTreeMap<String, ProactiveAttempt>,
    /// Turns finished, oldest first: (turn, its input), for pruning receipts.
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub finished: VecDeque<(TurnId, Option<MessageId>)>,
    /// Turns with a Framework outcome.
    #[serde(default)]
    pub outcomes: u64,
    /// Tool calls an executor finishes after their turn parked, by call id
    /// (`detach.rs`). While one is live the session owes no work.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub detached: BTreeMap<String, crate::detach::DetachedCall>,
}

impl Authority {
    /// The holder named `name` at `fence`, if it is still the current,
    /// unexpired epoch at `now_ms`.
    pub fn owns(&self, name: &str, fence: u64, now_ms: i64) -> bool {
        self.holder.as_ref().is_some_and(|h| h.name == name) && self.current(fence, now_ms)
    }

    /// Whether epoch `fence` may write at `now_ms`.
    pub fn current(&self, fence: u64, now_ms: i64) -> bool {
        self.holder
            .as_ref()
            .is_some_and(|h| h.fence == fence && h.expires_ms > now_ms)
    }

    /// Whether an execution epoch is leased at `now_ms`.
    pub fn executing(&self, now_ms: i64) -> bool {
        self.holder.as_ref().is_some_and(|h| h.expires_ms > now_ms)
    }

    /// Work is owed: input, a resume, a cancel, a due timer, or a detached
    /// call whose executor stopped renewing it. Nothing is owed while a
    /// detached call runs: its turn resumes when the call settles.
    pub fn owed(&self, now_ms: i64) -> bool {
        if self.suspended || crate::detach::live(self, now_ms) {
            return false;
        }
        self.runnable || self.wake_at.is_some_and(|at| at <= now_ms) || !self.detached.is_empty()
    }

    pub fn configuration(&self) -> Value {
        self.records
            .get("configuration")
            .cloned()
            .unwrap_or(json!({}))
    }

    fn note_commit(&mut self, key: &str, value: &Value) {
        if let Some(input) = key
            .strip_prefix("assignment/")
            .and_then(|key| key.parse::<MessageId>().ok())
            && let Some(position) = self.target_cancels.get(&input).copied()
            && let Ok(assignment) =
                serde_json::from_value::<everruns::hosting::TurnAssignment>(value.clone())
            && (self.open.is_none() || self.open == Some(assignment.turn_id))
        {
            self.cancel = Some(position);
            self.cancel_reported = false;
            self.runnable = true;
        }
        if let Some(turn) = key
            .strip_prefix("outcome/")
            .and_then(|key| key.parse::<TurnId>().ok())
        {
            self.finalizing.remove(&turn);
            // A late retry of an outcome already pruned is not a new turn.
            if !self.records.contains_key(key) && !self.finished.iter().any(|(t, _)| *t == turn) {
                self.outcomes += 1;
                let input = self
                    .terminal
                    .get(&turn)
                    .and_then(|e| e.context.input_message_id);
                self.finished.push_back((turn, input));
            }
        }
    }

    /// Drop receipts of turns older than the newest [`KEEP_TURNS`], and the
    /// outcome and terminal event of turns older than [`KEEP_OUTCOMES`].
    fn prune(&mut self) {
        if let Some(index) = self.finished.len().checked_sub(KEEP_OUTCOMES + 1)
            && let Some((turn, _)) = self.finished.get(index).copied()
        {
            self.drop_outcome(turn, false);
        }
        while self.finished.len() > KEEP_TURNS {
            let Some((turn, input)) = self.finished.pop_front() else {
                break;
            };
            self.drop_outcome(turn, true);
            if let Some(input) = input {
                self.records.remove(&format!("turn_for/{input}"));
                self.records.remove(&format!("assignment/{input}"));
                self.commands.remove(&input.to_string());
                self.target_cancels.remove(&input);
            }
        }
    }

    /// Drop a finished turn's outcome receipt, failure records and terminal
    /// event (see [`KEEP_OUTCOMES`]). Runs after every applied command, so
    /// unless `always` it stops early once the turn has neither left.
    fn drop_outcome(&mut self, turn: TurnId, always: bool) {
        let terminal = self.terminal.remove(&turn).is_some();
        let outcome = self.records.remove(&format!("outcome/{turn}")).is_some();
        if !(always || terminal || outcome) {
            return;
        }
        self.records.remove(&format!("gate_failure/{turn}"));
        let failures = format!("failure/{turn}/");
        let keys: Vec<String> = self
            .records
            .range(failures.clone()..)
            .take_while(|(k, _)| k.starts_with(&failures))
            .map(|(k, _)| k.clone())
            .collect();
        for key in keys {
            self.records.remove(&key);
        }
    }
}

/// An event id the proposer's `seed` determines, the `n`th of a plan.
fn derived_id(seed: EventId, n: usize) -> EventId {
    EventId::from_uuid(uuid::Uuid::from_u128(
        seed.uuid().as_u128().wrapping_add(n as u128),
    ))
}

/// The outcome of an authority write.
pub enum Applied {
    /// A reply for the proposer (JSON), with the events the write appended.
    Done(Value, Vec<Event>),
    /// The epoch is not the current one.
    Fenced,
    /// Refused, with a reason.
    Refused(String),
    /// A conditional append found the log elsewhere.
    Conflict {
        expected: Option<i32>,
        actual: Option<i32>,
    },
}

impl Authority {
    /// A turn is open, parked on a wait or being finalized: it keeps the
    /// definition it started with.
    pub fn in_turn(&self) -> bool {
        self.open.is_some() || !self.pending.is_empty() || !self.finalizing.is_empty()
    }
}

impl crate::state::SessionState {
    /// Re-key a binding written before #5856 to the key its session's own
    /// definition has now; `true` when it did.
    ///
    /// Decision: #5856 moved definition keys from FNV-1a to SHA-256, and a
    /// binding names its build by that key. A binding written before then
    /// still named the FNV key, which no node resolves any more, so Engine
    /// suspended the session at its next activation as
    /// `retained_build_unavailable` and nothing ever ran it again
    /// (2026-12-06). The new key comes from the session's OWN definition,
    /// and only when the old key is exactly that definition's legacy key, so
    /// no session can pick up another's agent (TM-TENANT-027).
    pub fn adopt_current_build_key(&mut self) -> bool {
        let Some(binding) = self.authority.binding.as_mut() else {
            return false;
        };
        if binding.behavior.build_id != crate::hosting::BUILD_ID
            || !crate::state::definitions::is_legacy_key(&binding.behavior.agent)
            || self.definition.is_null()
            || binding.behavior.agent != crate::state::definitions::legacy_key(&self.definition)
        {
            return false;
        }
        binding.behavior.agent = crate::state::definitions::key(&self.definition);
        true
    }

    /// [`Self::adopt_current_build_key`], and lift the suspension the stale
    /// key caused, as [`ControlUpdate::RetryExecution`] would.
    pub fn recover_legacy_build_key(&mut self) -> bool {
        if !self.adopt_current_build_key() {
            return false;
        }
        let a = &mut self.authority;
        if a.suspended && suspended_for_missing_build(a) {
            a.suspended = false;
            a.runnable = true;
            a.holder = None;
        }
        true
    }

    /// A new definition waits ([`crate::state::Command::Redefine`]) and no
    /// turn holds the old one: the epoch running the session hands it back,
    /// so the next claim takes the new one. An epoch otherwise stays with
    /// its session across turns.
    pub fn redefining(&self) -> bool {
        self.next_definition.is_some() && !self.authority.in_turn()
    }

    /// Whether the epoch running this session hands it back: a frozen
    /// session, or one [`Self::redefining`].
    pub fn hands_off(&self) -> bool {
        self.placement == crate::state::Placement::Frozen || self.redefining()
    }

    /// Append one event to the journal, tracking what the authority derives
    /// from events (open turn, pending calls, waits, terminal outcomes).
    pub(crate) fn journal(&mut self, mut request: EventRequest, id: EventId) -> Event {
        self.authority.human_waits.annotate(&mut request);
        let sequence = self.last_sequence().unwrap_or(0) + 1;
        let event = request.into_event(id, sequence);
        let a = &mut self.authority;
        a.human_waits.observe(&event);
        match &event.data {
            EventData::TurnStarted(data) => {
                a.open = Some(data.turn_id);
                a.open_input = Some(data.input_message_id);
                self.turn_start = sequence;
            }
            EventData::InputMessage(_) | EventData::OutputMessageCompleted(_) => {
                a.has_history = true;
            }
            EventData::ToolCallRequested(data) => a.pending = data.tool_calls.clone(),
            EventData::ToolCompleted(data) => {
                a.pending.retain(|call| call.id != data.tool_call_id);
            }
            _ => {}
        }
        let ended = match &event.data {
            EventData::TurnCompleted(data) => Some(data.turn_id),
            EventData::TurnFailed(data) => Some(data.turn_id),
            EventData::TurnCancelled(data) => Some(data.turn_id),
            EventData::TurnSealed(data) => Some(data.turn_id),
            _ => None,
        };
        if let Some(turn) = ended {
            if a.open == Some(turn) {
                a.open = None;
                a.open_input = None;
                a.pending.clear();
            }
            a.finalizing.insert(turn);
            a.terminal.insert(turn, event.clone());
        }
        self.events.push(event.clone());
        event
    }

    /// An executor's append under epoch `fence`.
    pub fn append(
        &mut self,
        fence: u64,
        id: EventId,
        request: EventRequest,
        expected: Option<Option<i32>>,
        now_ms: i64,
    ) -> Applied {
        // A retried proposal (the reply was lost, the command was not)
        // finds its own event at the tail.
        if let Some(event) = self.events.iter().rev().take(32).find(|e| e.id == id) {
            return Applied::Done(json!(event), Vec::new());
        }
        // Decision: a dream's metadata-only events (its activity and usage,
        // `EventRequest::is_dreaming_metadata`) append under no epoch, as a
        // v1 worker's unfenced dreaming emitter does. A dream runs after its
        // turn: on the turn's ports, whose epoch has ended by then, or on an
        // executor sweep's reader ports, and must not take the session's
        // actor lease for its model calls (`Ports::append`).
        let dream = fence == NO_EPOCH && request.is_dreaming_metadata();
        if !dream && !self.authority.current(fence, now_ms) {
            return Applied::Fenced;
        }
        if is_terminal(&request.data)
            && let Some(previous) = request
                .context
                .turn_id
                .and_then(|turn| self.authority.terminal.get(&turn))
        {
            if serde_json::to_value(&previous.data).ok() == serde_json::to_value(&request.data).ok()
            {
                return Applied::Done(json!(previous), Vec::new());
            }
            return Applied::Refused("conflicting turn terminal outcome".into());
        }
        let actual = self.last_sequence();
        if let Some(expected) = expected
            && expected != actual
        {
            return Applied::Conflict { expected, actual };
        }
        let event = self.journal(request, id);
        Applied::Done(json!(event), vec![event])
    }

    /// Run one of Engine's session commands (create, admit, cancel, approve,
    /// resolve, configure, ...) through its shared reducer.
    pub fn command(
        &mut self,
        session: everruns_contracts::typed_id::SessionId,
        command: SessionCommand,
        now_ms: i64,
        seed: EventId,
    ) -> Result<(Value, Vec<Event>), String> {
        let a = &mut self.authority;
        while a
            .pending_inputs
            .front()
            .is_some_and(|sequence| *sequence <= a.consumed)
        {
            a.pending_inputs.pop_front();
        }
        let input = if let SessionCommand::Cancel { input, .. } = &command {
            Some(*input)
        } else {
            None
        };
        let assignment = input
            .and_then(|input| a.records.get(&format!("assignment/{input}")))
            .and_then(|value| {
                serde_json::from_value::<everruns::hosting::TurnAssignment>(value.clone()).ok()
            })
            .map(|a| a.turn_id);
        let head = self.last_sequence().unwrap_or(0);
        let a = &self.authority;
        let view = CommandView {
            session,
            now_ms,
            binding: a.binding.as_ref().map(|value| json!(value)),
            execution_active: a.executing(now_ms),
            suspended: a.suspended,
            suspension_reason: a
                .records
                .get("suspension")
                .and_then(|value| value["reason"].as_str().map(str::to_owned)),
            head,
            open: a
                .open
                .zip(a.open_input)
                .map(|(turn, input)| EventContext::turn(turn, input)),
            pending: a.pending.clone(),
            configuration: serde_json::from_value(a.configuration()).map_err(|e| e.to_string())?,
            previous: command.key().and_then(|key| a.commands.get(&key).cloned()),
            command_count: a.commands.len(),
            queued: a.pending_inputs.len(),
            has_history: a.has_history,
            admitted: input.is_some_and(|input| a.commands.contains_key(&input.to_string())),
            assignment,
            // A finished turn older than KEEP_OUTCOMES has no terminal
            // event left, only its place in `finished`.
            terminal: assignment.is_some_and(|turn| {
                a.terminal.contains_key(&turn) || a.finished.iter().any(|(t, _)| *t == turn)
            }),
            rejected: input
                .is_some_and(|input| a.records.contains_key(&format!("rejected/{input}"))),
            // No branch facts: this authority refuses branch selection.
            history: None,
        };
        let plan = session_commands::prepare(command, view).map_err(|e| e.to_string())?;
        if matches!(
            plan.control,
            ControlUpdate::SelectBranch { .. } | ControlUpdate::DropBranch { .. }
        ) {
            return Err(
                "this session authority does not support conversation branch selection".into(),
            );
        }
        if plan.replay {
            return Ok((plan.reply, Vec::new()));
        }
        let binding = if let ControlUpdate::Bind { binding } = &plan.control {
            Some(
                serde_json::from_value::<SessionBinding>(binding.clone())
                    .map_err(|e| e.to_string())?,
            )
        } else {
            None
        };
        for object in &plan.objects {
            if object.kind == "value" && object.value.as_str().is_none() {
                return Err("invalid shared value write".into());
            }
        }
        for object in plan.objects {
            if object.kind == "value" {
                self.authority.values.insert(
                    object.key,
                    object.value.as_str().unwrap_or_default().to_string(),
                );
            } else {
                self.authority.records.insert(object.key, object.value);
            }
        }
        let mut head = head;
        let mut appended = Vec::new();
        for (n, event) in plan.events.into_iter().enumerate() {
            let event = self.journal(event, derived_id(seed, n));
            head = event.sequence.unwrap_or(head);
            appended.push(event);
        }
        let a = &mut self.authority;
        match plan.control {
            ControlUpdate::None
            | ControlUpdate::SelectBranch { .. }
            | ControlUpdate::DropBranch { .. } => {}
            ControlUpdate::Bind { .. } => {
                if a.binding.is_none() {
                    a.created_at = chrono::DateTime::from_timestamp_millis(now_ms)
                        .unwrap_or_default()
                        .to_rfc3339();
                }
                a.binding = binding;
            }
            ControlUpdate::Admit { message, cancelled } => {
                a.pending_inputs.push_back(i64::from(head));
                if cancelled {
                    a.target_cancels.insert(message, i64::from(head));
                }
                a.inbox = i64::from(head);
                if a.next_input <= a.consumed {
                    a.next_input = a.inbox;
                }
                a.runnable = true;
            }
            ControlUpdate::Resume => {
                a.inbox = i64::from(head);
                a.resume_generation += 1;
                a.runnable = true;
            }
            ControlUpdate::RetryExecution => {
                a.suspended = false;
                a.runnable = true;
                a.holder = None;
            }
            ControlUpdate::Cancel { input, interrupt } => {
                let position = a.inbox;
                a.target_cancels.insert(input, position);
                if interrupt {
                    // A cancelled turn keeps no detached call: its executor
                    // finds the record gone at its next renewal and stops.
                    a.detached.clear();
                    a.cancel = Some(position);
                    a.cancel_reported = false;
                    a.runnable = true;
                }
            }
        }
        if let Some(key) = plan.key {
            a.commands.insert(
                key,
                CommandReceipt {
                    // Its digest: the full value of an admission is the
                    // whole message, held again for every recent receipt.
                    fingerprint: session_commands::fingerprint_digest(&plan.fingerprint),
                    value: plan.reply.clone(),
                },
            );
        }
        Ok((plan.reply, appended))
    }

    /// Take a new epoch for `name` on `node`, if the session owes work and
    /// no unexpired epoch holds it. The reply is Engine's `LeasedActor`.
    pub fn claim_with_id(
        &mut self,
        name: &str,
        node: NodeId,
        ttl_ms: i64,
        now_ms: i64,
        claim_id: Option<&EventId>,
    ) -> Option<Value> {
        if let Some(id) = claim_id
            && let Some((_, reply)) = self
                .authority
                .claim_replies
                .iter()
                .find(|(old, _)| old == id)
        {
            return reply.clone();
        }
        let reply = self.claim(name, node, ttl_ms, now_ms);
        if let Some(id) = claim_id {
            self.authority.claim_replies.push_back((*id, reply.clone()));
            while self.authority.claim_replies.len() > 4 {
                self.authority.claim_replies.pop_front();
            }
        }
        reply
    }

    /// Take a new epoch without a retry key (legacy stored commands).
    pub fn claim(&mut self, name: &str, node: NodeId, ttl_ms: i64, now_ms: i64) -> Option<Value> {
        self.adopt_current_build_key();
        let a = &mut self.authority;
        a.binding.as_ref()?;
        if crate::detach::live(a, now_ms) {
            return None;
        }
        if a.wake_at.is_some_and(|at| at <= now_ms) {
            a.wake_at = None;
            a.resume_generation += 1;
            a.runnable = true;
        }
        if !a.detached.is_empty() {
            // Expired: the turn resumes and reruns or cuts off each call,
            // as after a crash mid-tool.
            a.detached.clear();
            a.resume_generation += 1;
            a.runnable = true;
        }
        if !a.runnable || a.suspended || a.executing(now_ms) {
            return None;
        }
        // A new turn runs the definition the control plane sent last
        // (`Command::Redefine`), as a v1 turn read its agent afresh; a turn
        // already open, parked on a wait or being finalized keeps the one it
        // started with. Only the build key moves: Engine keeps the
        // Environment and metadata the session was created with.
        if !a.in_turn()
            && let Some(next) = self.next_definition.take()
            && let Some(binding) = self.authority.binding.as_mut()
        {
            let definition = crate::state::definitions::intern(next);
            binding.behavior.agent = crate::state::definitions::key(&definition);
            self.agent = definition["name"].as_str().unwrap_or_default().to_owned();
            self.definition = definition;
        }
        let a = &mut self.authority;
        a.fence += 1;
        a.holder = Some(Holder {
            name: name.to_owned(),
            node,
            fence: a.fence,
            expires_ms: now_ms + ttl_ms,
        });
        a.attempts += 1;
        a.cancel_reported = a.cancel.is_some();
        a.resume_claimed = a.resume_generation;
        Some(json!({
            "fence": a.fence,
            "inbox_seq": a.inbox,
            "cancel_inbox_seq": a.cancel,
            "consumed_seq": a.consumed,
            "next_input_seq": a.next_input,
            "attempts": a.attempts,
        }))
    }

    /// Commit receipts that ride on a lease write (Engine's
    /// `commit_with_lease`), each only if absent, under the lease write's
    /// own ownership check: they commit exactly when it does.
    fn ride(&mut self, receipts: Vec<(String, Value)>) {
        let a = &mut self.authority;
        for (key, value) in receipts {
            if !a.records.contains_key(&key) {
                a.note_commit(&key, &value);
                a.records.insert(key, value);
            }
        }
    }

    /// Extend `name`'s epoch `fence`, committing `receipts` with it. `None`:
    /// the epoch was superseded.
    pub fn renew(
        &mut self,
        name: &str,
        fence: u64,
        ttl_ms: i64,
        consumed: i64,
        receipts: Vec<(String, Value)>,
        now_ms: i64,
    ) -> Option<Value> {
        if !self.authority.owns(name, fence, now_ms) {
            return None;
        }
        self.ride(receipts);
        let a = &mut self.authority;
        a.consumed = a.consumed.max(consumed);
        if let Some(holder) = a.holder.as_mut() {
            holder.expires_ms = holder.expires_ms.max(now_ms + ttl_ms);
        }
        a.cancel_reported = a.cancel.is_some();
        Some(json!({ "inbox_seq": a.inbox, "cancel_inbox_seq": a.cancel }))
    }

    /// `name`'s resumed epoch `fence` made progress: count attempts from it
    /// again. `false`: the epoch was superseded.
    pub fn progress(&mut self, name: &str, fence: u64, now_ms: i64) -> bool {
        let a = &mut self.authority;
        if !a.owns(name, fence, now_ms) {
            return false;
        }
        a.attempts = 1;
        a.forgiven = 0;
        true
    }

    /// `name`'s epoch `fence` was lost to renewals that did not get through
    /// while its holder stayed alive (Engine's `forgive_actor_lease`): not a
    /// holder death, so its claim's attempt is taken back. An epoch that
    /// still holds the session gives it back, runnable, so the next epoch
    /// resumes at once. At most [`FORGIVE_LIMIT`] epochs between a release
    /// or progress, so a turn that wedges its own holder is still sealed;
    /// each epoch once. `false`: nothing changed.
    pub fn forgive(&mut self, name: &str, fence: u64) -> bool {
        let a = &mut self.authority;
        if fence == 0 || fence > a.fence || fence <= a.forgiven_fence || a.forgiven >= FORGIVE_LIMIT
        {
            return false;
        }
        a.forgiven += 1;
        a.forgiven_fence = fence;
        if a.holder
            .as_ref()
            .is_some_and(|h| h.name == name && h.fence == fence)
        {
            a.holder = None;
            a.runnable = true;
        }
        // A later epoch's own attempt stays counted.
        a.attempts = a
            .attempts
            .saturating_sub(1)
            .max(u32::from(a.holder.is_some()));
        true
    }

    /// Give `name`'s epoch back. With `hand_off`, mid-turn: the session stays
    /// runnable so the next epoch resumes the open turn at once.
    #[expect(
        clippy::too_many_arguments,
        reason = "the arguments match the stored Release command and its retry key"
    )]
    pub fn release_with_id(
        &mut self,
        name: &str,
        fence: u64,
        consumed: i64,
        hand_off: bool,
        receipts: Vec<(String, Value)>,
        now_ms: i64,
        release_id: Option<&EventId>,
    ) -> (Option<bool>, bool) {
        if let Some(id) = release_id
            && let Some((_, reply)) = self
                .authority
                .release_replies
                .iter()
                .find(|(old, _)| old == id)
        {
            return (*reply, false);
        }
        let reply = self.release(name, fence, consumed, hand_off, receipts, now_ms);
        if let Some(id) = release_id {
            self.authority.release_replies.push_back((*id, reply));
            while self.authority.release_replies.len() > 4 {
                self.authority.release_replies.pop_front();
            }
        }
        (reply, true)
    }

    /// Give an epoch back without a retry key (legacy stored commands).
    pub fn release(
        &mut self,
        name: &str,
        fence: u64,
        consumed: i64,
        hand_off: bool,
        receipts: Vec<(String, Value)>,
        now_ms: i64,
    ) -> Option<bool> {
        if !self.authority.owns(name, fence, now_ms) {
            return None;
        }
        self.ride(receipts);
        let a = &mut self.authority;
        a.consumed = a.consumed.max(consumed);
        a.holder = None;
        a.attempts = 0;
        a.forgiven = 0;
        a.runnable = hand_off
            || !a.finalizing.is_empty()
            || a.resume_generation > a.resume_claimed
            || a.inbox > a.consumed
            || (a.cancel.is_some() && !a.cancel_reported);
        if a.cancel_reported {
            a.cancel = None;
        }
        a.cancel_reported = false;
        a.prune();
        Some(a.runnable)
    }

    /// The first reply to a retried value take, including an absent value.
    /// Look it up before lease fencing: the original epoch may have ended.
    pub(crate) fn replay_take(&self, op: &WriteOp) -> Option<Value> {
        let WriteOp::TakeValue {
            op_id: Some(id), ..
        } = op
        else {
            return None;
        };
        self.authority
            .take_replies
            .iter()
            .find(|(old, _)| old == id)
            .map(|(_, reply)| json!(reply))
    }

    /// A Framework write under epoch `fence`: a receipt, suspension, timer,
    /// session value, session record or compaction state.
    pub fn write(&mut self, fence: u64, op: WriteOp, now_ms: i64) -> Applied {
        if !self.authority.current(fence, now_ms) {
            return Applied::Fenced;
        }
        if matches!(&op, WriteOp::Suspend { reason } if reason == MISSING_BUILD)
            && self.adopt_current_build_key()
        {
            // A stale pre-#5856 key, not a missing build: the next epoch
            // resolves it (`adopt_current_build_key`), so the session stays
            // runnable once this epoch is given back.
            self.authority.resume_generation += 1;
            self.authority.runnable = true;
            return Applied::Done(Value::Null, Vec::new());
        }
        let a = &mut self.authority;
        let reply = match op {
            WriteOp::Commit { key, value, absent } => {
                if absent && a.records.contains_key(&key) {
                    json!(false)
                } else {
                    a.note_commit(&key, &value);
                    a.records.insert(key, value);
                    json!(true)
                }
            }
            WriteOp::Suspend { reason } => {
                a.suspended = true;
                a.records
                    .insert("suspension".into(), json!({ "reason": reason }));
                Value::Null
            }
            WriteOp::Schedule { wake_at } => {
                a.wake_at = wake_at;
                Value::Null
            }
            WriteOp::SetValue { key, value } => {
                a.stamp(false, &key, now_ms);
                a.values.insert(key, value);
                Value::Null
            }
            WriteOp::TakeValue { key, op_id } => {
                a.unstamp(false, &key);
                let reply = a.values.remove(&key);
                if let Some(id) = op_id {
                    a.take_replies.push_back((id, reply.clone()));
                    while a.take_replies.len() > 4 {
                        a.take_replies.pop_front();
                    }
                }
                json!(reply)
            }
            WriteOp::DeleteValue { key } => {
                a.unstamp(false, &key);
                json!(a.values.remove(&key).is_some())
            }
            WriteOp::SetSecret { key, value } => {
                a.stamp(true, &key, now_ms);
                a.secrets.insert(key, value);
                Value::Null
            }
            WriteOp::DeleteSecret { key } => {
                a.unstamp(true, &key);
                json!(a.secrets.remove(&key).is_some())
            }
            WriteOp::Execution { session } => {
                a.execution = Some(session);
                Value::Null
            }
            WriteOp::Title { title } => match a.execution.as_mut() {
                Some(session) => {
                    session["title"] = json!(title);
                    session.clone()
                }
                None => return Applied::Refused("no session record".into()),
            },
            WriteOp::Checkpoint { checkpoint } => {
                let same = |c: &crate::state::Checkpoint| {
                    c.provider_type == checkpoint.provider_type
                        && c.model == checkpoint.model
                        && c.format_version == checkpoint.format_version
                };
                match self.checkpoints.iter_mut().find(|c| same(c)) {
                    Some(current) if current.source_sequence >= checkpoint.source_sequence => {
                        json!(false)
                    }
                    Some(current) => {
                        *current = checkpoint;
                        json!(true)
                    }
                    None => {
                        self.checkpoints.push(checkpoint);
                        json!(true)
                    }
                }
            }
            WriteOp::Proactive { key, attempt } => {
                a.proactive.insert(key, attempt);
                Value::Null
            }
        };
        Applied::Done(reply, Vec::new())
    }
}

/// When a session value or secret was first set and last changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub created_ms: i64,
    pub updated_ms: i64,
}

/// [`Authority::stamps`]' key for a value (`secret` false) or a secret.
pub fn stamp_key(secret: bool, key: &str) -> String {
    format!("{}:{key}", if secret { "secret" } else { "value" })
}

impl Authority {
    /// Record that a value or secret was set at `now_ms`.
    pub fn stamp(&mut self, secret: bool, key: &str, now_ms: i64) {
        let stamp = self.stamps.entry(stamp_key(secret, key)).or_insert(Stamp {
            created_ms: now_ms,
            updated_ms: now_ms,
        });
        stamp.updated_ms = now_ms;
    }

    /// Forget a removed value's or secret's times.
    pub fn unstamp(&mut self, secret: bool, key: &str) {
        self.stamps.remove(&stamp_key(secret, key));
    }
}

/// Framework writes fenced by an epoch (see [`SessionState::write`]).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "write", rename_all = "snake_case")]
pub enum WriteOp {
    Commit {
        key: String,
        value: Value,
        absent: bool,
    },
    Suspend {
        reason: String,
    },
    Schedule {
        wake_at: Option<i64>,
    },
    SetValue {
        key: String,
        value: String,
    },
    TakeValue {
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        op_id: Option<EventId>,
    },
    DeleteValue {
        key: String,
    },
    SetSecret {
        key: String,
        value: String,
    },
    DeleteSecret {
        key: String,
    },
    Execution {
        session: Value,
    },
    Title {
        title: String,
    },
    Checkpoint {
        checkpoint: crate::state::Checkpoint,
    },
    Proactive {
        key: String,
        attempt: ProactiveAttempt,
    },
}

/// Engine's suspension reason for a binding no node can resolve
/// (`SessionCompatibility::MissingBuild`).
const MISSING_BUILD: &str = "retained_build_unavailable";

fn suspended_for_missing_build(a: &Authority) -> bool {
    a.records
        .get("suspension")
        .and_then(|s| s["reason"].as_str())
        == Some(MISSING_BUILD)
}

pub fn is_terminal(data: &EventData) -> bool {
    matches!(
        data,
        EventData::TurnCompleted(_)
            | EventData::TurnFailed(_)
            | EventData::TurnCancelled(_)
            | EventData::TurnSealed(_)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::SessionState;
    use everruns_contracts::typed_id::SessionId;
    use everruns_core::events::{EventContext, TurnCompletedData};

    /// One finished turn as the authority sees it: admitted, its terminal
    /// event journaled, its outcome committed.
    fn finish(a: &mut Authority, session: SessionId) -> (TurnId, MessageId) {
        let (turn, input) = (TurnId::new(), MessageId::new());
        a.records.insert(format!("assignment/{input}"), json!({}));
        a.records.insert(format!("turn_for/{input}"), json!(turn));
        let context = EventContext {
            turn_id: Some(turn),
            input_message_id: Some(input),
            ..Default::default()
        };
        let event = Event::new(
            session,
            context,
            TurnCompletedData {
                turn_id: turn,
                ..Default::default()
            },
        );
        a.terminal.insert(turn, event);
        let key = format!("outcome/{turn}");
        let outcome = json!({"response": "x".repeat(4096)});
        a.note_commit(&key, &outcome);
        a.records.insert(key, outcome);
        a.prune();
        (turn, input)
    }

    const TTL: i64 = 10_000;

    /// A session with input owed, as a claim finds it.
    fn owed() -> SessionState {
        let mut s = SessionState::default();
        s.authority.binding = Some(everruns::hosting::SessionBinding {
            framework: 1,
            behavior: everruns::hosting::AgentBuild::new("agent", "build-1"),
            harness: None,
            environment: None,
            metadata: json!(null),
        });
        s.authority.runnable = true;
        s
    }

    /// The attempts a claim at `now` reports (Engine seals past 3).
    fn claim(s: &mut SessionState, now: i64) -> (u64, u64) {
        let reply = s.claim("exec", 1, TTL, now).expect("claimable");
        (
            reply["fence"].as_u64().unwrap(),
            reply["attempts"].as_u64().unwrap(),
        )
    }

    #[test]
    fn a_retried_claim_returns_its_first_reply_without_another_epoch() {
        let mut s = owed();
        let (claim_1, claim_2) = (EventId::new(), EventId::new());
        let first = s.claim_with_id("exec", 1, TTL, 1, Some(&claim_1)).unwrap();
        let fence = first["fence"].as_u64().unwrap();
        assert_eq!(
            s.claim_with_id("exec", 1, TTL, 2, Some(&claim_1)),
            Some(first.clone())
        );
        assert_eq!(s.authority.fence, fence);
        assert_eq!(s.authority.attempts, 1);

        s.release("exec", fence, 0, true, Vec::new(), 3).unwrap();
        assert_eq!(
            s.claim_with_id("exec", 1, TTL, 4, Some(&claim_1)),
            Some(first)
        );
        assert_eq!(s.authority.fence, fence);
        let second = s.claim_with_id("exec", 1, TTL, 5, Some(&claim_2)).unwrap();
        assert_eq!(second["fence"].as_u64(), Some(fence + 1));
        assert_eq!(s.authority.attempts, 1);
    }

    #[test]
    fn a_busy_claim_retry_stays_busy_after_the_lease_expires() {
        let mut s = owed();
        let (claim_1, busy, new) = (EventId::new(), EventId::new(), EventId::new());
        let first = s.claim_with_id("exec", 1, TTL, 1, Some(&claim_1)).unwrap();
        assert!(s.claim_with_id("other", 2, TTL, 2, Some(&busy)).is_none());
        assert!(
            s.claim_with_id("other", 2, TTL, TTL + 2, Some(&busy))
                .is_none()
        );
        assert_eq!(Some(s.authority.fence), first["fence"].as_u64());
        assert!(
            s.claim_with_id("other", 2, TTL, TTL + 3, Some(&new))
                .is_some()
        );
    }

    #[test]
    fn a_retried_release_does_not_release_the_next_epoch() {
        let mut s = owed();
        let first = s.claim("first", 1, TTL, 1).unwrap();
        let old_fence = first["fence"].as_u64().unwrap();
        let release_id = EventId::new();
        assert_eq!(
            s.release_with_id(
                "first",
                old_fence,
                0,
                true,
                Vec::new(),
                2,
                Some(&release_id)
            ),
            (Some(true), true)
        );
        let next = s.claim("next", 2, TTL, 3).unwrap();
        let next_fence = next["fence"].as_u64().unwrap();
        assert!(next_fence > old_fence);
        assert_eq!(
            s.release_with_id(
                "first",
                old_fence,
                999,
                false,
                Vec::new(),
                4,
                Some(&release_id)
            ),
            (Some(true), false)
        );
        assert_eq!(s.authority.holder.as_ref().unwrap().fence, next_fence);
        assert_eq!(s.authority.consumed, 0);
    }

    #[test]
    fn a_retried_take_returns_its_first_value_without_consuming_a_new_one() {
        use crate::state::{Command, Response, ShardState};

        let session = SessionId::new();
        let mut state = ShardState::default();
        let mut owned = owed();
        let (fence, _) = claim(&mut owned, 1);
        state.sessions.insert(session, owned);
        let mut changes = Vec::new();
        let write = |change, now_ms| Command::Write {
            session,
            fence,
            change,
            now_ms,
        };
        state.apply(
            write(
                WriteOp::SetValue {
                    key: "k".into(),
                    value: "first".into(),
                },
                2,
            ),
            &mut changes,
        );
        let id = EventId::new();
        let take = || WriteOp::TakeValue {
            key: "k".into(),
            op_id: Some(id),
        };
        assert!(matches!(
            state.apply(write(take(), 3), &mut changes),
            Response::Value { value } if value == json!("first")
        ));
        state.apply(
            write(
                WriteOp::SetValue {
                    key: "k".into(),
                    value: "next".into(),
                },
                4,
            ),
            &mut changes,
        );
        changes.clear();
        assert!(matches!(
            state.apply(write(take(), TTL + 2), &mut changes),
            Response::Value { value } if value == json!("first")
        ));
        assert!(changes.is_empty());
        assert_eq!(state.sessions[&session].authority.values["k"], "next");
    }

    /// A dream's metadata-only events append with no epoch, beside a turn
    /// or after it; any other event without the current epoch is fenced.
    #[test]
    fn only_dream_metadata_appends_without_an_epoch() {
        use everruns_core::events::DreamingActivityData;
        let session = SessionId::new();
        let mut s = owed();
        let (fence, _) = claim(&mut s, 0);
        let dream = || {
            EventRequest::new(
                session,
                EventContext::default(),
                DreamingActivityData {
                    operation_id: "op".into(),
                    status: "started".into(),
                    note_count: 0,
                    reason: None,
                    cost_usd: None,
                    model: None,
                    usage: None,
                },
            )
        };
        let other = || {
            EventRequest::new(
                session,
                EventContext::default(),
                TurnCompletedData::default(),
            )
        };
        let done = |a: Applied| matches!(a, Applied::Done(..));
        // While a turn holds the session, and after its epoch ended.
        assert!(done(s.append(NO_EPOCH, EventId::new(), dream(), None, 1)));
        assert!(done(s.append(
            NO_EPOCH,
            EventId::new(),
            dream(),
            None,
            TTL + 1
        )));
        assert!(matches!(
            s.append(NO_EPOCH, EventId::new(), other(), None, 1),
            Applied::Fenced
        ));
        // A stale epoch's dream event is fenced too: only no epoch skips it.
        assert!(matches!(
            s.append(fence + 1, EventId::new(), dream(), None, 1),
            Applied::Fenced
        ));
        assert!(done(s.append(fence, EventId::new(), other(), None, 1)));
    }

    /// (a) A holder that dies never reports back: each expired epoch counts,
    /// and the fourth claim is past the poison limit, as before.
    #[test]
    fn a_turn_whose_holder_keeps_dying_is_still_sealed() {
        let mut s = owed();
        let attempts: Vec<u64> = (0..4).map(|n| claim(&mut s, n * (TTL + 1)).1).collect();
        assert_eq!(attempts, vec![1, 2, 3, 4]);
    }

    /// (b) The R9 soak: a holder that stays alive but keeps losing its epoch
    /// to renewals that do not get through says so, and the next claim
    /// counts as before it. The turn is never sealed for it, and resumes at
    /// once (the epoch is handed back, no TTL to wait out).
    #[test]
    fn a_turn_whose_live_holder_keeps_losing_its_lease_is_not_sealed() {
        let mut s = owed();
        for n in 0..FORGIVE_LIMIT as i64 {
            let (fence, attempts) = claim(&mut s, n);
            assert_eq!(attempts, 1, "claim {n}");
            assert!(s.forgive("exec", fence));
            assert!(s.authority.holder.is_none() && s.authority.runnable);
            assert!(!s.forgive("exec", fence), "an epoch is forgiven once");
        }
        // The report can come after the next epoch already claimed: the
        // later epoch keeps its own attempt.
        let mut s = owed();
        let (first, _) = claim(&mut s, 0);
        let (_, second) = claim(&mut s, TTL + 1);
        assert_eq!(second, 2);
        assert!(s.forgive("exec", first));
        assert_eq!(s.authority.attempts, 1);
        assert!(!s.forgive("exec", first + 5), "never claimed");
    }

    /// Forgiveness is bounded between a release or progress, so a turn that
    /// wedges its own holder (renewals starved by the turn itself) is
    /// sealed in the end.
    #[test]
    fn forgiveness_is_bounded_until_progress() {
        let mut s = owed();
        for n in 0..FORGIVE_LIMIT as i64 {
            let (fence, _) = claim(&mut s, n);
            assert!(s.forgive("exec", fence));
        }
        let (fence, attempts) = claim(&mut s, 100);
        assert_eq!(attempts, 1);
        assert!(!s.forgive("exec", fence), "past the limit it counts again");
        let (fence, attempts) = claim(&mut s, 100 + TTL + 1);
        assert_eq!(attempts, 2);
        // Progress counts from this epoch again, and lifts the bound.
        assert!(s.progress("exec", fence, 100 + TTL + 2));
        assert!(s.forgive("exec", fence));
    }

    #[test]
    fn only_the_last_turn_keeps_its_outcome_and_admissions_stay_longer() {
        let session = SessionId::new();
        let mut a = Authority::default();
        let turns: Vec<_> = (0..KEEP_TURNS + 8)
            .map(|_| finish(&mut a, session))
            .collect();
        let (last, _) = turns[turns.len() - 1];
        assert!(a.records.contains_key(&format!("outcome/{last}")));
        assert!(a.terminal.contains_key(&last));
        let outcomes = a
            .records
            .keys()
            .filter(|k| k.starts_with("outcome/"))
            .count();
        assert_eq!((outcomes, a.terminal.len()), (KEEP_OUTCOMES, KEEP_OUTCOMES));
        // The newest KEEP_TURNS admissions still answer a retry; older ones are gone.
        let (_, kept) = turns[turns.len() - KEEP_TURNS];
        let (_, dropped) = turns[turns.len() - KEEP_TURNS - 1];
        assert!(a.records.contains_key(&format!("assignment/{kept}")));
        assert!(!a.records.contains_key(&format!("assignment/{dropped}")));
        assert_eq!(a.finished.len(), KEEP_TURNS);
        assert_eq!(a.outcomes, turns.len() as u64);
    }

    #[test]
    fn a_late_retry_of_a_pruned_outcome_is_not_a_new_turn() {
        let session = SessionId::new();
        let mut a = Authority::default();
        let (old, _) = finish(&mut a, session);
        finish(&mut a, session);
        let key = format!("outcome/{old}");
        assert!(!a.records.contains_key(&key));
        a.note_commit(&key, &json!({}));
        assert_eq!((a.outcomes, a.finished.len()), (2, 2));
    }
}
