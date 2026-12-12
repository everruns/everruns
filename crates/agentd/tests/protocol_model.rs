//! Exhaustive model check of the shard protocols on the real state machine.
//!
//! `protocol_simulation.rs` drives the real `ShardState` with seeded random
//! faults and samples one interleaving per seed. This file drives the same
//! state machine through [Stateright](https://docs.rs/stateright), which
//! visits every interleaving reachable within small bounds: one or two
//! shards and a directory, one session, up to two executors, and a budget
//! for each kind of fault. Four focused checks each take a slice of the
//! protocol, so every one finishes in seconds.
//!
//! Where the TLA+ models (`tests/models/data-plane-v2/`) check the design,
//! this checks the code: the `Moves`, `Epochs` and `Grants`
//! invariants on `ShardState::apply` itself, so the two can't drift apart.
//!
//! What can happen at each step (every enabled one is explored):
//! - a message in the network arrives, arrives and stays (duplicated), or
//!   arrives and loses its reply. A dropped message needs no step of its
//!   own: for safety, one that is never delivered is the same thing;
//! - an idle executor claims the session at the directory's shard; a holding
//!   one writes a step, reserves spend, renews or releases its epoch;
//! - a rebalancer asks the session's shard to freeze toward a shard;
//! - a move driver starts for a frozen session whose epoch is gone, or for
//!   a prepared copy past its grace, and then takes its next step on each
//!   reply, using the node's own move rules (`everruns_agentd::moves`);
//! - an executor or a driver dies, or a driver times out (the same thing to
//!   the protocol: a later driver starts the move over);
//! - the clock advances half a lease, and a proposer may stamp a command up
//!   to half a lease behind (a new leader's clock).
//!
//! What must hold in every state:
//! - one owner: at most one shard holds the session live, and that copy is
//!   the one the directory names;
//! - one writer: the session accepts writes only from epochs that grow;
//! - no lost write: every write an executor saw acknowledged is held by some
//!   copy of the session, or by a copy in flight to its next shard;
//! - a shard holds a reservation only for a session it holds, and no grant
//!   has more reserved and spent than it was granted.
//!
//! States are compared by their canonical JSON (`serde_json::Value` sorts
//! object keys), so two states that serialize alike are one state.
//!
//! The walk needs an optimized build, so `cargo test` leaves this target out
//! (`test = false` in Cargo.toml). Run it, and the bug patches in
//! `protocol_model_bugs/` that must keep failing, with
//! `scripts/agentd/check-protocol-model.sh`.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};

use everruns::SessionId;
use everruns::hosting::SessionBinding;
use everruns::hosting::spi::session_commands::SessionCommand;
use everruns_agentd::allowance::Grant;
use everruns_agentd::authority::WriteOp;
use everruns_agentd::moves;
use everruns_agentd::state::{Command, Placed, Placement, Response, ShardId, ShardState};
use everruns_contracts::runtime::message::RuntimeMessage;
use everruns_contracts::typed_id::{EventId, MessageId};
use serde_json::{Value, json};
use stateright::report::{ReportData, ReportDiscovery, Reporter};
use stateright::{Checker, Model, Property};

const DIRECTORY: ShardId = 0;
const TENANT: &str = "t";
const PER_CALL: i64 = 100;
const TTL_MS: i64 = 1_000;
/// One clock step: half a lease, so an epoch lives two ticks.
const TICK_MS: i64 = TTL_MS / 2;
/// A prepared copy waits this long before asking the directory (the
/// node's `PREPARED_GRACE`).
const PREPARED_GRACE_MS: i64 = 2_000;
const START_MS: i64 = 1_000_000;

/// How much of each thing may happen on one path. Every path that stays
/// inside the budget is explored.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct FaultBudget {
    /// Client messages; a session runs a turn only with input waiting.
    inputs: u8,
    claims: u8,
    /// Writes, reservations, renewals and releases together.
    work: u8,
    freezes: u8,
    executor_deaths: u8,
    /// Driver deaths and timeouts together.
    driver_restarts: u8,
    duplicates: u8,
    lost_replies: u8,
    /// Commands stamped half a lease behind.
    skews: u8,
    ticks: u8,
}

/// The bounds of one check.
#[derive(Clone, Debug)]
struct Bounds {
    shards: Vec<ShardId>,
    executors: usize,
    /// What a holding executor may do.
    work: &'static [Work],
    budget: FaultBudget,
}

const NO_FAULTS: FaultBudget = FaultBudget {
    inputs: 0,
    claims: 0,
    work: 0,
    freezes: 0,
    executor_deaths: 0,
    driver_restarts: 0,
    duplicates: 0,
    lost_replies: 0,
    skews: 0,
    ticks: 0,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Driver {
    /// Moving the session out of `shard`.
    Move,
    /// Settling a prepared copy in `shard`.
    Prepared,
}

#[derive(Clone, Debug)]
enum Reply {
    None,
    /// To executor `n`'s request `life`.
    Executor {
        n: usize,
        life: u64,
    },
    /// To the driver of (`shard`, `kind`), for its step `life`.
    Driver {
        shard: ShardId,
        kind: Driver,
        life: u64,
    },
}

#[derive(Clone, Debug)]
struct Msg {
    to: ShardId,
    command: Command,
    reply: Reply,
}

#[derive(Clone, Debug)]
enum Step {
    Revoke { to: ShardId },
    Import { to: ShardId, leaving: u64 },
    Place { leaving: u64, proposed: Placed },
    Settle { rest: Vec<(ShardId, Command)> },
    Locate { generation: u64 },
    Last,
}

#[derive(Clone, Debug)]
struct Running {
    life: u64,
    step: Step,
}

/// The life of the request its asker waits for; any other is stale.
const CURRENT: u64 = 1;
const STALE: u64 = 0;

#[derive(Clone, Debug)]
struct Executor {
    life: u64,
    /// The epoch it believes it holds: shard and fence.
    holding: Option<(ShardId, u64)>,
    waiting: bool,
    written: u64,
}

impl Default for Executor {
    fn default() -> Self {
        Self {
            life: CURRENT,
            holding: None,
            waiting: false,
            written: 0,
        }
    }
}

/// One state of the world.
#[derive(Clone, Debug)]
struct World {
    now: i64,
    session: SessionId,
    shards: BTreeMap<ShardId, ShardState>,
    /// A multiset; kept sorted by its canonical form so equal worlds list
    /// their messages alike.
    net: Vec<Msg>,
    executors: Vec<Executor>,
    drivers: BTreeMap<(ShardId, Driver), Running>,
    prepared_since: BTreeMap<ShardId, i64>,
    /// When each driver key last started: the node's tick starts a driver
    /// at most once per tick, which keeps a driver that keeps failing (an
    /// epoch still leased, a move still running) from looping forever.
    driver_started: BTreeMap<(ShardId, Driver), i64>,
    acked: BTreeSet<String>,
    /// Highest fence the session accepted a write from, anywhere.
    fence: u64,
    budget: FaultBudget,
    /// The first invariant this world broke.
    violation: Option<String>,
    /// Canonical fingerprint, computed once per state.
    key: u64,
}

impl Hash for World {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key.hash(state);
    }
}

impl PartialEq for World {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

fn canonical(value: &impl serde::Serialize) -> String {
    serde_json::to_value(value).unwrap().to_string()
}

fn command_key(command: &Command) -> String {
    canonical(command)
}

fn msg_key(msg: &Msg) -> String {
    format!("{} {:?} {}", msg.to, msg.reply, command_key(&msg.command))
}

impl World {
    fn new(bounds: &Bounds) -> Self {
        let session = SessionId::from_uuid(uuid::Uuid::from_u128(1));
        let mut world = Self {
            now: START_MS,
            session,
            shards: BTreeMap::new(),
            net: Vec::new(),
            executors: vec![Executor::default(); bounds.executors],
            drivers: BTreeMap::new(),
            prepared_since: BTreeMap::new(),
            driver_started: BTreeMap::new(),
            acked: BTreeSet::new(),
            fence: 0,
            budget: bounds.budget,
            violation: None,
            key: 0,
        };
        for shard in std::iter::once(DIRECTORY).chain(bounds.shards.iter().copied()) {
            world.shards.insert(shard, ShardState::default());
        }
        for &shard in &bounds.shards {
            world.apply(
                shard,
                Command::Grant {
                    tenant: TENANT.into(),
                    grant_id: format!("g{shard}"),
                    grant: Grant {
                        granted_micros: 2 * PER_CALL,
                        per_call_micros: PER_CALL,
                        spend_until_ms: i64::MAX,
                        used_micros: 0,
                        overrun_micros: 0,
                    },
                },
            );
        }
        let home = bounds.shards[0];
        let definition = json!({ "name": "model" });
        let build =
            everruns_agentd::hosting::build_for(&definition, everruns_agentd::hosting::BUILD_ID);
        let binding = serde_json::to_value(SessionBinding {
            framework: 1,
            behavior: build,
            harness: None,
            environment: None,
            metadata: Value::Null,
        })
        .unwrap();
        let placed = world.apply(
            DIRECTORY,
            Command::Place {
                session,
                shard: home,
                generation: 1,
                previous: 0,
            },
        );
        assert!(matches!(placed, Response::Ok), "{placed:?}");
        let created = world.apply(
            home,
            Command::Host {
                session,
                command: SessionCommand::Create { binding },
                definition: Some(definition),
                now_ms: START_MS,
                seed: EventId::from_uuid(uuid::Uuid::from_u128(2)),
                blobs: false,
            },
        );
        assert!(matches!(created, Response::Value { .. }), "{created:?}");
        let assigned = world.apply(
            home,
            Command::Assign {
                session,
                tenant: TENANT.into(),
                labels: Default::default(),
            },
        );
        assert!(matches!(assigned, Response::Ok), "{assigned:?}");
        world.settle_bookkeeping();
        world
    }

    /// Sort the network, note prepared copies, and fingerprint the world.
    fn settle_bookkeeping(&mut self) {
        self.net.sort_by_cached_key(msg_key);
        let prepared: Vec<ShardId> = self
            .shards
            .iter()
            .filter(|(_, s)| {
                s.sessions
                    .get(&self.session)
                    .is_some_and(|s| s.placement == Placement::Prepared)
            })
            .map(|(shard, _)| *shard)
            .collect();
        let now = self.now;
        self.prepared_since
            .retain(|shard, _| prepared.contains(shard));
        for shard in prepared {
            self.prepared_since.entry(shard).or_insert(now);
        }
        let mut text = String::new();
        for (shard, state) in &self.shards {
            text += &format!("{shard}:{}\n", canonical(state));
        }
        for msg in &self.net {
            text += &msg_key(msg);
            text.push('\n');
        }
        text += &format!(
            "{} {:?} {:?} {:?} {:?} {:?} {} {:?} {:?}",
            self.now,
            self.executors,
            self.drivers
                .iter()
                .map(|(k, r)| (k, r.life, step_key(&r.step)))
                .collect::<Vec<_>>(),
            self.prepared_since,
            self.driver_started,
            self.acked,
            self.fence,
            self.budget,
            self.violation,
        );
        let mut hasher = std::hash::DefaultHasher::new();
        text.hash(&mut hasher);
        self.key = hasher.finish();
    }

    fn violate(&mut self, what: String) {
        if self.violation.is_none() {
            self.violation = Some(what);
        }
    }

    /// Apply `command` in `shard` and check every invariant after it.
    fn apply(&mut self, shard: ShardId, command: Command) -> Response {
        let write = match &command {
            Command::Write { fence, .. } => Some(*fence),
            _ => None,
        };
        let state = self.shards.get_mut(&shard).unwrap();
        let response = state.apply(command, &mut Vec::new());
        if let (Some(fence), Response::Value { .. }) = (write, &response) {
            if fence < self.fence {
                self.violate(format!(
                    "one writer: took a write from epoch {fence} after {}",
                    self.fence
                ));
            }
            self.fence = self.fence.max(fence);
        }
        self.check();
        response
    }

    fn check(&mut self) {
        let session = self.session;
        let directory = self.shards[&DIRECTORY].directory.get(&session).copied();
        let live: Vec<(ShardId, u64)> = self
            .shards
            .iter()
            .filter(|(shard, _)| **shard != DIRECTORY)
            .filter_map(|(shard, state)| {
                state
                    .sessions
                    .get(&session)
                    .filter(|s| s.placement == Placement::Live)
                    .map(|s| (*shard, s.generation))
            })
            .collect();
        if live.len() > 1 {
            self.violate(format!("one owner: live in {live:?}"));
        }
        if let Some(&(shard, generation)) = live.first()
            && directory != Some(Placed { shard, generation })
        {
            self.violate(format!(
                "one owner: the live copy in {shard} at {generation} is not the directory's {directory:?}"
            ));
        }
        let mut problems = Vec::new();
        for (shard, state) in &self.shards {
            for (tenant, allowance) in &state.allowances.tenants {
                for held in allowance.reserved.keys() {
                    if !state.sessions.contains_key(held) {
                        problems.push(format!(
                            "shard {shard} holds a reservation of {tenant} for a session it left"
                        ));
                    }
                }
                for (id, grant) in &allowance.grants {
                    let held: i64 = allowance
                        .reserved
                        .values()
                        .filter(|r| &r.grant == id)
                        .map(|r| r.micros)
                        .sum();
                    if grant.used_micros + held > grant.granted_micros + grant.overrun_micros {
                        problems.push(format!(
                            "shard {shard} grant {id}: {} used + {held} held over {} granted",
                            grant.used_micros, grant.granted_micros
                        ));
                    }
                }
            }
        }
        for key in &self.acked {
            if !self.holds(key) {
                problems.push(format!("lost acknowledged write {key}"));
            }
        }
        for problem in problems {
            self.violate(problem);
        }
    }

    /// Whether some copy of the session, or a copy in flight, has `key`.
    fn holds(&self, key: &str) -> bool {
        let in_shards = self.shards.values().any(|state| {
            state
                .sessions
                .get(&self.session)
                .is_some_and(|s| s.authority.records.contains_key(key))
        });
        let in_flight = self.net.iter().any(|msg| match &msg.command {
            Command::Import { image, .. } => image.authority.records.contains_key(key),
            _ => false,
        });
        in_shards || in_flight
    }

    /// The shard the directory names: where callers send work.
    fn home(&self) -> Option<ShardId> {
        self.shards[&DIRECTORY]
            .directory
            .get(&self.session)
            .map(|p| p.shard)
    }

    fn stamp(&mut self, skew: bool) -> i64 {
        if skew {
            self.budget.skews -= 1;
            self.now - TICK_MS
        } else {
            self.now
        }
    }

    fn send(&mut self, to: ShardId, command: Command, reply: Reply) {
        self.net.push(Msg { to, command, reply });
    }

    /// Mark every reply in flight that `which` matches as stale: whoever
    /// asked is gone or has asked again, so it will ignore them. Their
    /// requests still arrive and apply.
    ///
    /// Decision: requests carry `CURRENT` or `STALE` rather than a counter
    /// that only grows. A stale reply is ignored whatever its number, so
    /// two worlds that differ only in such numbers behave alike; with a
    /// counter they were distinct states and the walk did not end.
    fn forget_replies(&mut self, which: impl Fn(&Reply) -> bool) {
        for msg in &mut self.net {
            if which(&msg.reply) {
                match &mut msg.reply {
                    Reply::Executor { life, .. } | Reply::Driver { life, .. } => *life = STALE,
                    Reply::None => {}
                }
            }
        }
    }

    fn forget_driver_replies(&mut self, key: (ShardId, Driver)) {
        self.forget_replies(
            |r| matches!(r, Reply::Driver { shard, kind, .. } if (*shard, *kind) == key),
        );
    }

    /// A new request of the driver `key`: earlier replies to it go stale.
    fn next_life(&mut self, key: (ShardId, Driver)) -> u64 {
        self.forget_driver_replies(key);
        CURRENT
    }

    fn deliver(&mut self, i: usize, keep: bool, lose_reply: bool) {
        let msg = if keep {
            self.net[i].clone()
        } else {
            self.net.remove(i)
        };
        let response = self.apply(msg.to, msg.command.clone());
        if lose_reply {
            return;
        }
        match msg.reply {
            Reply::None => {}
            Reply::Executor { n, life } => self.executor_reply(n, life, &msg.command, response),
            Reply::Driver { shard, kind, life } => self.driver_reply(shard, kind, life, response),
        }
    }

    fn client_sends(&mut self) {
        self.budget.inputs -= 1;
        let Some(shard) = self.home() else { return };
        // Ids from the remaining budget: unique on a path, and alike on
        // paths that sent as many messages.
        let n = 100 + u128::from(self.budget.inputs);
        let mut message = RuntimeMessage::user("go");
        message.id = MessageId::from_uuid(uuid::Uuid::from_u128(n));
        message.created_at = chrono::DateTime::from_timestamp_millis(START_MS).unwrap_or_default();
        let session = self.session;
        self.send(
            shard,
            Command::Host {
                session,
                command: SessionCommand::Admit {
                    message: Box::new(message),
                    cancelled: false,
                    context: None,
                },
                definition: None,
                now_ms: self.now,
                seed: EventId::from_uuid(uuid::Uuid::from_u128(n + 1000)),
                blobs: false,
            },
            Reply::None,
        );
    }

    fn executor_acts(&mut self, n: usize, work: Work, skew: bool) {
        let session = self.session;
        self.forget_replies(|r| matches!(r, Reply::Executor { n: m, .. } if *m == n));
        let life = CURRENT;
        let holder = format!("e{n}");
        let now_ms = self.stamp(skew);
        let reply = Reply::Executor { n, life };
        let (shard, command) = match (work, self.executors[n].holding) {
            (Work::Claim, None) => {
                self.budget.claims -= 1;
                let Some(shard) = self.home() else { return };
                (
                    shard,
                    Command::Claim {
                        injected_runtime: false,
                        session,
                        holder,
                        node: 1,
                        ttl_ms: TTL_MS,
                        now_ms,
                        claim_id: None,
                    },
                )
            }
            (Work::Write, Some((shard, fence))) => {
                self.budget.work -= 1;
                let written = self.executors[n].written;
                (
                    shard,
                    Command::Write {
                        session,
                        fence,
                        change: WriteOp::Commit {
                            key: format!("step/{fence}/{holder}/{written}"),
                            value: json!(written),
                            absent: false,
                        },
                        now_ms,
                    },
                )
            }
            (Work::Reserve, Some((shard, _))) => {
                self.budget.work -= 1;
                (shard, Command::Reserve { session, now_ms })
            }
            (Work::Renew, Some((shard, fence))) => {
                self.budget.work -= 1;
                (
                    shard,
                    Command::Renew {
                        session,
                        holder,
                        fence,
                        ttl_ms: TTL_MS,
                        consumed: 0,
                        receipts: Vec::new(),
                        now_ms,
                    },
                )
            }
            (Work::Release { hand_off }, Some((shard, fence))) => {
                self.budget.work -= 1;
                (
                    shard,
                    Command::Release {
                        session,
                        holder,
                        fence,
                        consumed: 0,
                        hand_off,
                        receipts: Vec::new(),
                        now_ms,
                        release_id: None,
                    },
                )
            }
            _ => unreachable!("actions only offer work an executor can do"),
        };
        self.executors[n].waiting = true;
        self.send(shard, command, reply);
    }

    fn executor_reply(&mut self, n: usize, life: u64, command: &Command, response: Response) {
        if self.executors[n].life != life {
            return; // the incarnation that asked is gone
        }
        self.executors[n].waiting = false;
        match (command, response) {
            (Command::Claim { holder, .. }, Response::Value { value }) => {
                if let Some(fence) = value["fence"].as_u64() {
                    let session = self.session;
                    // The claim went to the shard that answered; the
                    // executor keeps writing there.
                    let shard = self
                        .shards
                        .iter()
                        .find(|(_, state)| {
                            state.sessions.get(&session).is_some_and(|s| {
                                s.authority
                                    .holder
                                    .as_ref()
                                    .is_some_and(|h| h.name == *holder && h.fence == fence)
                            })
                        })
                        .map(|(shard, _)| *shard)
                        .or_else(|| self.home())
                        .unwrap_or(DIRECTORY);
                    let executor = &mut self.executors[n];
                    executor.holding = Some((shard, fence));
                    executor.written = 0;
                }
            }
            (
                Command::Write {
                    change: WriteOp::Commit { key, .. },
                    ..
                },
                Response::Value {
                    value: Value::Bool(true),
                },
            ) => {
                self.executors[n].written += 1;
                self.acked.insert(key.clone());
            }
            (Command::Write { .. }, _) | (Command::Release { .. }, _) => {
                self.executors[n].holding = None;
            }
            (Command::Renew { .. }, Response::Value { value }) if value.is_null() => {
                self.executors[n].holding = None;
            }
            (Command::Renew { .. } | Command::Reserve { .. }, Response::Value { .. }) => {}
            (Command::Renew { .. } | Command::Reserve { .. }, _) => {
                self.executors[n].holding = None;
            }
            _ => {}
        }
    }

    /// Drivers the node's tick would start now.
    fn wanted_drivers(&self) -> Vec<(ShardId, Driver)> {
        let mut wanted = Vec::new();
        for (shard, state) in &self.shards {
            let Some(s) = state.sessions.get(&self.session) else {
                continue;
            };
            match s.placement {
                Placement::Frozen if s.moving_to.is_some() && !s.authority.executing(self.now) => {
                    wanted.push((*shard, Driver::Move));
                }
                Placement::Prepared
                    if self
                        .prepared_since
                        .get(shard)
                        .is_some_and(|since| self.now - since >= PREPARED_GRACE_MS) =>
                {
                    wanted.push((*shard, Driver::Prepared));
                }
                _ => {}
            }
        }
        wanted.retain(|key| {
            !self.drivers.contains_key(key)
                && self.driver_started.get(key).is_none_or(|at| *at < self.now)
        });
        wanted
    }

    fn start_driver(&mut self, shard: ShardId, kind: Driver, skew: bool) {
        let session = self.session;
        let life = self.next_life((shard, kind));
        self.driver_started.insert((shard, kind), self.now);
        let reply = Reply::Driver { shard, kind, life };
        let s = &self.shards[&shard].sessions[&session];
        let step = match kind {
            Driver::Prepared => {
                let generation = s.generation;
                self.send(DIRECTORY, Command::Locate { session }, reply);
                Step::Locate { generation }
            }
            Driver::Move => {
                let to = s.moving_to.unwrap_or(shard);
                if to == shard {
                    self.send(shard, moves::unfreeze(shard, session), reply);
                    Step::Last
                } else {
                    let now_ms = self.stamp(skew);
                    self.send(shard, Command::Revoke { session, now_ms }, reply);
                    Step::Revoke { to }
                }
            }
        };
        self.drivers.insert((shard, kind), Running { life, step });
    }

    fn driver_reply(&mut self, shard: ShardId, kind: Driver, life: u64, response: Response) {
        let session = self.session;
        let key = (shard, kind);
        if self.drivers.get(&key).is_none_or(|r| r.life != life) {
            return;
        }
        let running = self.drivers.remove(&key).unwrap();
        let life = self.next_life(key);
        let reply = Reply::Driver { shard, kind, life };
        let next = match running.step {
            Step::Revoke { to } => {
                let Response::Ok = response else { return };
                // Read right after the revoke applied, as the node reads
                // its replica once the proposal returns.
                let Some(s) = self.shards[&shard].sessions.get(&session) else {
                    return;
                };
                let mut image = everruns_agentd::sm::move_image(s);
                let leaving = image.generation;
                image.generation = leaving + 1;
                self.send(
                    to,
                    Command::Import {
                        session,
                        image: Box::new(image),
                    },
                    reply,
                );
                Step::Import { to, leaving }
            }
            Step::Import { to, leaving } => {
                let Ok(proposed) = moves::after_import(shard, to, leaving, &response) else {
                    return;
                };
                self.send(
                    DIRECTORY,
                    Command::Place {
                        session,
                        shard: proposed.shard,
                        generation: proposed.generation,
                        previous: leaving,
                    },
                    reply,
                );
                Step::Place { leaving, proposed }
            }
            Step::Place { leaving, proposed } => {
                let Ok(current) = moves::after_place(leaving, proposed, &response) else {
                    return;
                };
                let rest = moves::settle(shard, session, leaving, current);
                self.next_settle(rest, reply)
            }
            Step::Settle { rest } => {
                if !moves::step_done(&response) {
                    return;
                }
                self.next_settle(rest, reply)
            }
            Step::Locate { generation } => {
                let Response::Placement { current } = response else {
                    return;
                };
                let Some(command) = moves::settle_prepared(shard, session, generation, current)
                else {
                    return;
                };
                self.send(shard, command, reply);
                Step::Last
            }
            Step::Last => return,
        };
        self.drivers.insert(key, Running { life, step: next });
    }

    fn next_settle(&mut self, mut rest: Vec<(ShardId, Command)>, reply: Reply) -> Step {
        let (to, command) = rest.remove(0);
        self.send(to, command, reply);
        if rest.is_empty() {
            Step::Last
        } else {
            Step::Settle { rest }
        }
    }
}

fn step_key(step: &Step) -> String {
    match step {
        Step::Settle { rest } => format!(
            "Settle {:?}",
            rest.iter()
                .map(|(to, c)| (to, command_key(c)))
                .collect::<Vec<_>>()
        ),
        other => format!("{other:?}"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Work {
    Claim,
    Write,
    Reserve,
    Renew,
    Release { hand_off: bool },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Action {
    Deliver(usize),
    Duplicate(usize),
    DeliverLosingReply(usize),
    Executor {
        n: usize,
        work: Work,
        skew: bool,
    },
    ClientSends,
    Freeze {
        to: ShardId,
    },
    StartDriver {
        shard: ShardId,
        kind: Driver,
        skew: bool,
    },
    ExecutorDies(usize),
    DriverStops {
        shard: ShardId,
        kind: Driver,
    },
    Tick,
}

struct ShardModel {
    bounds: Bounds,
}

impl Model for ShardModel {
    type State = World;
    type Action = Action;

    fn init_states(&self) -> Vec<World> {
        vec![World::new(&self.bounds)]
    }

    fn actions(&self, w: &World, actions: &mut Vec<Action>) {
        if w.violation.is_some() {
            return;
        }
        let b = w.budget;
        for (i, msg) in w.net.iter().enumerate() {
            actions.push(Action::Deliver(i));
            if b.duplicates > 0 {
                actions.push(Action::Duplicate(i));
            }
            if b.lost_replies > 0 && !matches!(msg.reply, Reply::None) {
                actions.push(Action::DeliverLosingReply(i));
            }
        }
        let skews: &[bool] = if b.skews > 0 {
            &[false, true]
        } else {
            &[false]
        };
        for (n, e) in w.executors.iter().enumerate() {
            if !e.waiting {
                let works: &[Work] = match e.holding {
                    None if b.claims > 0 => &[Work::Claim],
                    Some(_) if b.work > 0 => self.bounds.work,
                    _ => &[],
                };
                for &work in works {
                    for &skew in skews {
                        actions.push(Action::Executor { n, work, skew });
                    }
                }
            }
            if b.executor_deaths > 0 && (e.waiting || e.holding.is_some()) {
                actions.push(Action::ExecutorDies(n));
            }
        }
        if b.inputs > 0 && w.home().is_some() {
            actions.push(Action::ClientSends);
        }
        if b.freezes > 0 && w.home().is_some() {
            for &to in &self.bounds.shards {
                actions.push(Action::Freeze { to });
            }
        }
        for (shard, kind) in w.wanted_drivers() {
            let skews: &[bool] = if kind == Driver::Move {
                skews
            } else {
                &[false]
            };
            for &skew in skews {
                actions.push(Action::StartDriver { shard, kind, skew });
            }
        }
        if b.driver_restarts > 0 {
            for &(shard, kind) in w.drivers.keys() {
                actions.push(Action::DriverStops { shard, kind });
            }
        }
        if b.ticks > 0 {
            actions.push(Action::Tick);
        }
    }

    fn next_state(&self, last: &World, action: Action) -> Option<World> {
        let mut w = last.clone();
        match action {
            Action::Deliver(i) => w.deliver(i, false, false),
            Action::Duplicate(i) => {
                w.budget.duplicates -= 1;
                w.deliver(i, true, false);
            }
            Action::DeliverLosingReply(i) => {
                w.budget.lost_replies -= 1;
                w.deliver(i, false, true);
            }
            Action::Executor { n, work, skew } => w.executor_acts(n, work, skew),
            Action::ClientSends => w.client_sends(),
            Action::Freeze { to } => {
                w.budget.freezes -= 1;
                let shard = w.home()?;
                let session = w.session;
                w.send(
                    shard,
                    Command::Freeze {
                        session,
                        to: Some(to),
                    },
                    Reply::None,
                );
            }
            Action::StartDriver { shard, kind, skew } => w.start_driver(shard, kind, skew),
            Action::ExecutorDies(n) => {
                w.budget.executor_deaths -= 1;
                w.forget_replies(|r| matches!(r, Reply::Executor { n: m, .. } if *m == n));
                w.executors[n] = Executor::default();
            }
            Action::DriverStops { shard, kind } => {
                w.budget.driver_restarts -= 1;
                w.forget_driver_replies((shard, kind));
                w.drivers.remove(&(shard, kind));
            }
            Action::Tick => {
                w.budget.ticks -= 1;
                w.now += TICK_MS;
            }
        }
        w.settle_bookkeeping();
        Some(w)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::always("every invariant holds", |_, w: &World| {
                w.violation.is_none()
            }),
            // The space must reach what the check claims to cover.
            Property::sometimes("a write is acknowledged", |_, w: &World| {
                !w.acked.is_empty()
            }),
            Property::sometimes("a move commits", |_, w: &World| {
                w.shards[&DIRECTORY]
                    .directory
                    .get(&w.session)
                    .is_some_and(|p| p.generation > 1)
            }),
            Property::sometimes("an acknowledged write moves", |_, w: &World| {
                !w.acked.is_empty()
                    && w.shards[&DIRECTORY]
                        .directory
                        .get(&w.session)
                        .is_some_and(|p| p.generation > 1 && p.shard != 1)
                    && w.shards.iter().any(|(shard, state)| {
                        *shard != 1
                            && state.sessions.get(&w.session).is_some_and(|s| {
                                s.placement == Placement::Live
                                    && w.acked.iter().all(|k| s.authority.records.contains_key(k))
                            })
                    })
            }),
        ]
    }
}

/// An action as a reader of a failing path wants it: which message moved.
fn describe(before: &World, action: &Action) -> String {
    let msg = |i: usize| {
        let m = &before.net[i];
        let text = command_key(&m.command);
        format!(
            "to {}: {}",
            m.to,
            text.chars().take(200).collect::<String>()
        )
    };
    match action {
        Action::Deliver(i) => format!("deliver {}", msg(*i)),
        Action::Duplicate(i) => format!("deliver and keep {}", msg(*i)),
        Action::DeliverLosingReply(i) => format!("deliver, reply lost, {}", msg(*i)),
        other => format!("{other:?} (t+{})", before.now - START_MS),
    }
}

/// Prints how far the walk got, every few seconds; discoveries are
/// reported by the test itself.
struct Progress;

impl Reporter<ShardModel> for Progress {
    fn report_checking(&mut self, data: ReportData) {
        eprintln!(
            "{} states, {} unique, depth {}, {}s",
            data.total_states,
            data.unique_states,
            data.max_depth,
            data.duration.as_secs()
        );
    }

    fn report_discoveries(
        &mut self,
        _: &ShardModel,
        _: BTreeMap<&'static str, ReportDiscovery<ShardModel>>,
    ) {
    }
}

fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Walk every state reachable within `bounds` and fail with the shortest
/// path found to a broken invariant. `reach` names `sometimes` properties
/// the walk must reach, so a check can't pass by covering nothing.
fn check(name: &str, bounds: Bounds, reach: &[&'static str]) {
    let started = std::time::Instant::now();
    let checker = ShardModel { bounds }
        .checker()
        .threads(threads())
        // Depth first: memory holds one path, not a frontier of whole
        // shard states (breadth first ran a 15 GB box out of memory).
        .spawn_dfs()
        .join_and_report(&mut Progress);
    eprintln!(
        "{name}: {} states ({} unique), max depth {}, {:.1?}",
        checker.state_count(),
        checker.unique_state_count(),
        checker.max_depth(),
        started.elapsed()
    );
    if let Some(path) = checker.discovery("every invariant holds") {
        let violation = path.last_state().violation.clone().unwrap_or_default();
        let states = path.clone().into_states();
        let steps: Vec<String> = states
            .iter()
            .zip(path.into_actions())
            .map(|(before, action)| describe(before, &action))
            .collect();
        panic!("{name}: {violation}\nafter:\n  {}", steps.join("\n  "));
    }
    for property in reach {
        assert!(
            checker.discovery(property).is_some(),
            "{name}: never reached \"{property}\""
        );
    }
}

/// Moves alone, under late, duplicated and lost messages and a driver that
/// dies: three freezes in any order, toward either shard. The ground of the
/// late freeze and the late thaw the random simulation found.
#[test]
fn moves_keep_one_owner() {
    check(
        "moves",
        Bounds {
            shards: vec![1, 2],
            executors: 0,
            work: &[],
            budget: FaultBudget {
                freezes: 2,
                driver_restarts: 1,
                duplicates: 1,
                ticks: 3,
                ..NO_FAULTS
            },
        },
        &["a move commits"],
    );
}

/// A move while an executor writes on a clock up to half a lease behind:
/// the ground of the late write the random simulation found.
#[test]
fn moves_keep_every_acknowledged_write() {
    check(
        "moves with a writer",
        Bounds {
            shards: vec![1, 2],
            executors: 1,
            work: &[Work::Write],
            budget: FaultBudget {
                inputs: 1,
                claims: 1,
                work: 2,
                freezes: 1,
                skews: 1,
                ticks: 3,
                ..NO_FAULTS
            },
        },
        &["a write is acknowledged", "an acknowledged write moves"],
    );
}

/// Epochs and spend in one shard: two executors claiming, writing,
/// reserving, renewing and releasing through a crash, clock skew, and
/// duplicated and lost messages.
#[test]
fn epochs_and_grants_keep_one_writer_and_the_balance() {
    check(
        "epochs and grants",
        Bounds {
            shards: vec![1],
            executors: 2,
            work: &[
                Work::Write,
                Work::Reserve,
                Work::Renew,
                Work::Release { hand_off: false },
                Work::Release { hand_off: true },
            ],
            budget: FaultBudget {
                inputs: 1,
                claims: 2,
                work: 2,
                executor_deaths: 1,
                lost_replies: 1,
                skews: 1,
                ticks: 3,
                ..NO_FAULTS
            },
        },
        &["a write is acknowledged"],
    );
}

/// A move of a session holding a reservation: the leaving copy's spend
/// must close, and the grant stays within its balance on both shards.
#[test]
fn moves_with_spend_keep_reservations_with_their_session() {
    check(
        "moves with spend",
        Bounds {
            shards: vec![1, 2],
            executors: 1,
            work: &[Work::Reserve],
            budget: FaultBudget {
                inputs: 1,
                claims: 1,
                work: 1,
                freezes: 1,
                ticks: 3,
                ..NO_FAULTS
            },
        },
        &["a move commits"],
    );
}
