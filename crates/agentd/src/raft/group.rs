//! What agentd keeps per namespace (`install.rs`) for running turns: its
//! turn cap and its shards' allowance ledger. It lives in the directory
//! shard, beside the namespace's agents and secrets, as one more field of
//! its [`OrgConfig`](crate::control::OrgConfig), so every gateway sees the
//! same and a leader change loses nothing.
//!
//! Decisions:
//! - Shards meter spend through allowances (`/install/v1/tenants/{t}/allowances`
//!   on the install's internal link): they ask for money, spend it locally
//!   and settle what each grant used. A namespace has no spend limit on the
//!   public API (money is the controller's, which closes a namespace to
//!   stop it), so a shard is granted whatever it asks for and never waits.
//! - A grant counts against the limit at its full amount until its shard
//!   closes it; then only what it used. So the limit is a strict cap on
//!   what the group can spend, however many shards hold its money.
//! - Answers are kept by request id, so a shard that asks again after a
//!   lost reply gets the same grant, never a second one.
//! - The concurrency limit is a per-shard cap on running turns (a safety
//!   net, like the hosted policy's limits): exact on one shard, and on
//!   many it bounds each shard's share.
//! - The install's controller is recorded once, by the first push; any
//!   other caller is refused (design: one controller per install).

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::dp::{AllowanceGrant, AllowanceRequest};

/// Answers kept for repeated requests.
const ANSWERS_KEPT: usize = 256;
/// How long a shard may spend one grant.
pub const GRANT_FOR_MS: i64 = 60 * 60 * 1000;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Group {
    /// Turns the group runs at once per shard (`None`: no limit).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_turns: Option<u32>,
    /// The most the group may spend, ever (`None`: no limit).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend_limit_micros: Option<i64>,
    /// What closed grants used.
    #[serde(default)]
    pub spent_closed_micros: i64,
    /// Open grants by id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub grants: BTreeMap<String, Granted>,
    /// Recent answers by request id, oldest first.
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub answered: VecDeque<(String, AllowanceGrant)>,
    /// The caller that pushes to this install (on the install's group only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controller: Option<String>,
    /// Revision of the latest protocol-4 ownership transfer/reset. Legacy
    /// Claim leaves this unchanged, preserving old/new replica equivalence.
    #[serde(default)]
    pub controller_revision: u64,
    /// What each of the namespace's schedule triggers last fired at
    /// (`triggers.rs`), by `<agent>/<trigger>`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub trigger_marks: BTreeMap<String, crate::triggers::Mark>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Granted {
    pub amount_micros: i64,
    pub used_micros: i64,
}

/// A change to a group ([`crate::state::Command::Group`]).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum GroupOp {
    /// Replace the limits.
    Set {
        #[serde(default)]
        max_turns: Option<u32>,
        #[serde(default)]
        spend_limit_micros: Option<i64>,
    },
    /// A shard asking for money and settling its grants.
    Ask { request: AllowanceRequest },
    /// Record the install's controller; refused for another one.
    Claim { controller: String },
    /// Compare-and-swap the install owner. Reset is an internal fleet operation;
    /// public handoffs always name their authenticated caller as `expected`.
    Transfer {
        expected: String,
        expected_revision: u64,
        controller: Option<String>,
    },
    /// Schedule triggers fired or armed (`set`), and ones that no longer
    /// run (`forget`). A mark never moves back in time on the same
    /// schedule, so a stale pass cannot fire a time again.
    Triggers {
        #[serde(default)]
        set: BTreeMap<String, crate::triggers::Mark>,
        #[serde(default)]
        forget: Vec<String>,
    },
}

/// What a group reports (`GET /v1/groups/{value}`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct GroupView {
    pub max_turns: Option<u32>,
    pub spend_limit_micros: Option<i64>,
    /// Used by closed grants plus used so far by open ones.
    pub spent_micros: i64,
    /// Granted to shards and not used yet.
    pub reserved_micros: i64,
}

impl Group {
    /// What the group has committed: closed grants' use, open grants whole.
    fn committed(&self) -> i64 {
        self.spent_closed_micros
            + self
                .grants
                .values()
                .map(|g| g.amount_micros.max(g.used_micros))
                .sum::<i64>()
    }

    pub fn view(&self) -> GroupView {
        let used: i64 = self.grants.values().map(|g| g.used_micros).sum();
        GroupView {
            max_turns: self.max_turns,
            spend_limit_micros: self.spend_limit_micros,
            spent_micros: self.spent_closed_micros + used,
            reserved_micros: self.committed() - self.spent_closed_micros - used,
        }
    }

    /// Answer a shard's request, settling its grants first.
    pub fn ask(&mut self, request: &AllowanceRequest, now_ms: i64) -> AllowanceGrant {
        if let Some((_, answer)) = self
            .answered
            .iter()
            .find(|(id, _)| *id == request.request_id)
        {
            return answer.clone();
        }
        for settlement in &request.settlements {
            let Some(grant) = self.grants.get_mut(&settlement.grant_id) else {
                continue;
            };
            grant.used_micros = grant.used_micros.max(settlement.used_micros);
            if settlement.closed {
                self.spent_closed_micros += grant.used_micros;
                self.grants.remove(&settlement.grant_id);
            }
        }
        let available = match self.spend_limit_micros {
            Some(limit) => (limit - self.committed()).max(0),
            None => i64::MAX,
        };
        let granted = request.want_micros.max(0).min(available);
        let answer = AllowanceGrant {
            grant_id: request.request_id.clone(),
            granted_micros: granted,
            spend_until_unix_ms: now_ms + GRANT_FOR_MS,
            reason: (granted == 0 && request.want_micros > 0).then(|| "budget_exhausted".into()),
            per_call_micros: None,
        };
        if granted > 0 {
            self.grants.insert(
                answer.grant_id.clone(),
                Granted {
                    amount_micros: granted,
                    used_micros: 0,
                },
            );
        }
        self.answered
            .push_back((request.request_id.clone(), answer.clone()));
        while self.answered.len() > ANSWERS_KEPT {
            self.answered.pop_front();
        }
        answer
    }
}

/// Apply `op` to `org`'s group (directory shard).
pub fn apply(
    orgs: &mut crate::control::Orgs,
    org: &str,
    op: GroupOp,
    now_ms: i64,
) -> crate::state::Response {
    use crate::state::Response;
    let config = orgs.orgs.entry(org.to_owned()).or_default();
    let group = config.group.get_or_insert_with(Group::default);
    match op {
        GroupOp::Set {
            max_turns,
            spend_limit_micros,
        } => {
            group.max_turns = max_turns;
            group.spend_limit_micros = spend_limit_micros;
            Response::Value {
                value: serde_json::to_value(group.view()).unwrap_or_default(),
            }
        }
        GroupOp::Ask { request } => Response::Value {
            value: serde_json::to_value(group.ask(&request, now_ms)).unwrap_or_default(),
        },
        GroupOp::Transfer {
            expected,
            expected_revision,
            controller,
        } => {
            // THREAT[TM-AUTH-046]: stale requests cannot replace a newer owner.
            if !valid_controller(&expected)
                || controller
                    .as_deref()
                    .is_some_and(|id| !valid_controller(id))
            {
                return Response::Rejected {
                    reason: "invalid controller identity".into(),
                };
            }
            let Some(next_revision) = expected_revision.checked_add(1) else {
                return Response::Rejected {
                    reason: "controller revision exhausted".into(),
                };
            };
            if group.controller_revision == next_revision && group.controller == controller {
                return Response::Duplicate;
            }
            if group.controller_revision != expected_revision
                || group.controller.as_deref() != Some(expected.as_str())
            {
                return Response::Rejected {
                    reason: "the controller changed; read its current identity before retrying"
                        .into(),
                };
            }
            group.controller = controller;
            group.controller_revision = next_revision;
            Response::Ok
        }
        GroupOp::Triggers { set, forget } => {
            for key in forget {
                group.trigger_marks.remove(&key);
            }
            for (key, mark) in set {
                match group.trigger_marks.get(&key) {
                    Some(held) if held.spec == mark.spec && held.at_ms >= mark.at_ms => {}
                    _ => {
                        group.trigger_marks.insert(key, mark);
                    }
                }
            }
            Response::Ok
        }
        GroupOp::Claim { controller } => match &group.controller {
            Some(current) if *current == controller => Response::Duplicate,
            Some(current) => Response::Rejected {
                reason: format!("this install takes pushes from {current} only"),
            },
            None => {
                group.controller = Some(controller);
                Response::Ok
            }
        },
    }
}

/// Controller identities come from API-key ids, JWT subjects, or certificate
/// subjects. Keep their existing syntax, but bound the persisted identity.
pub fn valid_controller(id: &str) -> bool {
    !id.is_empty() && id.len() <= 1024 && !id.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dp::GrantSettlement;

    fn ask(id: &str, want: i64, settlements: Vec<GrantSettlement>) -> AllowanceRequest {
        AllowanceRequest {
            request_id: id.into(),
            shard: "shard-0".into(),
            incarnation: 1,
            want_micros: want,
            settlements,
        }
    }

    fn settle(id: &str, used: i64, closed: bool) -> GrantSettlement {
        GrantSettlement {
            grant_id: id.into(),
            used_micros: used,
            reserved_micros: 0,
            closed,
        }
    }

    #[test]
    fn a_group_with_no_limit_gets_what_it_asks_for() {
        let mut group = Group::default();
        let grant = group.ask(&ask("a", 1_000_000, vec![]), 0);
        assert_eq!(grant.granted_micros, 1_000_000);
        assert_eq!(grant.reason, None);
    }

    #[test]
    fn the_limit_caps_open_grants_whole_and_closed_ones_at_their_use() {
        let mut group = Group {
            spend_limit_micros: Some(1_500_000),
            ..Group::default()
        };
        assert_eq!(
            group.ask(&ask("a", 1_000_000, vec![]), 0).granted_micros,
            1_000_000
        );
        // Only half a dollar is left while the first grant is open.
        assert_eq!(
            group.ask(&ask("b", 1_000_000, vec![]), 0).granted_micros,
            500_000
        );
        let refused = group.ask(&ask("c", 1_000_000, vec![]), 0);
        assert_eq!(refused.granted_micros, 0);
        assert_eq!(refused.reason.as_deref(), Some("budget_exhausted"));
        // The first closes having used 0.2: 0.8 returns to the group.
        let after = group.ask(&ask("d", 1_000_000, vec![settle("a", 200_000, true)]), 0);
        assert_eq!(after.granted_micros, 800_000);
        let view = group.view();
        assert_eq!(view.spent_micros, 200_000);
        assert_eq!(view.reserved_micros, 1_300_000);
    }

    #[test]
    fn asking_again_after_a_lost_reply_gets_the_same_grant() {
        let mut group = Group {
            spend_limit_micros: Some(1_000_000),
            ..Group::default()
        };
        let first = group.ask(&ask("a", 600_000, vec![]), 0);
        let again = group.ask(&ask("a", 600_000, vec![]), 5);
        assert_eq!(first, again);
        assert_eq!(group.view().reserved_micros, 600_000);
    }

    #[test]
    fn handoff_reset_and_stale_retries_preserve_the_group_ledger() {
        use crate::state::Response;
        let mut orgs = crate::control::Orgs::default();
        apply(
            &mut orgs,
            "install",
            GroupOp::Claim {
                controller: "old".into(),
            },
            0,
        );
        let group = orgs
            .orgs
            .get_mut("install")
            .unwrap()
            .group
            .as_mut()
            .unwrap();
        group.max_turns = Some(7);
        group.spend_limit_micros = Some(100);
        group.ask(&ask("grant", 40, vec![]), 0);
        let before = group.view();
        let transfer = |expected: &str, next: Option<&str>, revision: u64| GroupOp::Transfer {
            expected: expected.into(),
            expected_revision: revision,
            controller: next.map(str::to_owned),
        };
        assert!(matches!(
            apply(&mut orgs, "install", transfer("other", Some("new"), 0), 1),
            Response::Rejected { .. }
        ));
        assert!(matches!(
            apply(&mut orgs, "install", transfer("old", Some("new"), 0), 2),
            Response::Ok
        ));
        assert!(matches!(
            apply(&mut orgs, "install", transfer("old", Some("new"), 0), 3),
            Response::Duplicate
        ));
        assert!(matches!(
            apply(&mut orgs, "install", transfer("old", None, 0), 4),
            Response::Rejected { .. }
        ));
        let bytes = serde_json::to_vec(&orgs).unwrap();
        let mut restored: crate::control::Orgs = serde_json::from_slice(&bytes).unwrap();
        assert!(matches!(
            apply(&mut restored, "install", transfer("new", None, 1), 5),
            Response::Ok
        ));
        assert!(matches!(
            apply(&mut restored, "install", transfer("new", None, 1), 6),
            Response::Duplicate
        ));
        assert!(matches!(
            apply(
                &mut restored,
                "install",
                GroupOp::Claim {
                    controller: "recovered".into()
                },
                7
            ),
            Response::Ok
        ));
        assert!(matches!(
            apply(&mut restored, "install", transfer("new", None, 1), 8),
            Response::Rejected { .. }
        ));
        let group = restored.orgs["install"].group.as_ref().unwrap();
        assert_eq!(group.controller.as_deref(), Some("recovered"));
        assert_eq!(group.view(), before);
        assert_eq!(group.grants["grant"].amount_micros, 40);
        assert_eq!(group.answered.len(), 1);
    }

    #[test]
    fn an_old_reset_cannot_clear_a_new_claim_with_the_same_identity() {
        use crate::state::Response;
        let mut orgs = crate::control::Orgs::default();
        let claim = || GroupOp::Claim {
            controller: "same".into(),
        };
        let reset = || GroupOp::Transfer {
            expected: "same".into(),
            expected_revision: 0,
            controller: None,
        };
        apply(&mut orgs, "install", claim(), 0);
        assert!(matches!(
            apply(&mut orgs, "install", reset(), 1),
            Response::Ok
        ));
        apply(&mut orgs, "install", claim(), 2);
        assert!(matches!(
            apply(&mut orgs, "install", reset(), 3),
            Response::Rejected { .. }
        ));
        let group = orgs.orgs["install"].group.as_ref().unwrap();
        assert_eq!(group.controller.as_deref(), Some("same"));
        assert_eq!(group.controller_revision, 1);
    }

    #[test]
    fn a_handoff_cycle_and_limits_push_do_not_reset_the_revision() {
        use crate::state::Response;
        let mut orgs = crate::control::Orgs::default();
        apply(
            &mut orgs,
            "install",
            GroupOp::Claim {
                controller: "old".into(),
            },
            0,
        );
        let transfer = |from: &str, to: &str, expected_revision| GroupOp::Transfer {
            expected: from.into(),
            expected_revision,
            controller: Some(to.into()),
        };
        apply(&mut orgs, "install", transfer("old", "new", 0), 1);
        apply(
            &mut orgs,
            "install",
            GroupOp::Set {
                max_turns: Some(3),
                spend_limit_micros: Some(100),
            },
            2,
        );
        orgs.apply(
            "install",
            &crate::dp::ConfigUpdate {
                epoch: 1,
                version: 1,
                base_version: 0,
                changes: vec![],
            },
        );
        assert_eq!(
            orgs.orgs["install"]
                .group
                .as_ref()
                .unwrap()
                .controller_revision,
            1
        );
        apply(&mut orgs, "install", transfer("new", "old", 1), 3);
        assert!(matches!(
            apply(&mut orgs, "install", transfer("old", "new", 0), 4),
            Response::Rejected { .. }
        ));
        let group = orgs.orgs["install"].group.as_ref().unwrap();
        assert_eq!(group.controller.as_deref(), Some("old"));
        assert_eq!(group.controller_revision, 2);
        assert_eq!(group.max_turns, Some(3));
    }

    #[test]
    fn controller_identities_are_bounded_without_constraining_auth_provider_syntax() {
        for id in [
            "app",
            "jwt:user@example.com",
            "cert:CN=Controller, O=Example",
        ] {
            assert!(valid_controller(id));
        }
        for id in ["", "bad\nsubject", "bad\0subject", &"x".repeat(1025)] {
            assert!(!valid_controller(id));
        }
    }

    #[test]
    fn controller_transfer_is_gated_before_it_can_enter_an_old_voter_log() {
        use crate::state::Command;
        let transfer = Command::Group {
            org: "install".into(),
            change: GroupOp::Transfer {
                expected: "old".into(),
                expected_revision: 0,
                controller: Some("new".into()),
            },
            now_ms: 0,
        };
        let encoded = serde_json::to_value(&transfer).unwrap();
        let decoded: Command = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.minimum_write_protocol(), 4);
        assert_eq!(
            Command::Chain {
                commands: vec![decoded]
            }
            .minimum_write_protocol(),
            4
        );
        assert_eq!(
            Command::Group {
                org: "install".into(),
                change: GroupOp::Claim {
                    controller: "old".into()
                },
                now_ms: 0
            }
            .minimum_write_protocol(),
            1
        );
    }

    #[test]
    fn one_controller_per_install() {
        let mut orgs = crate::control::Orgs::default();
        let claim = |c: &str| GroupOp::Claim {
            controller: c.into(),
        };
        use crate::state::Response;
        assert!(matches!(
            apply(&mut orgs, "install", claim("app"), 0),
            Response::Ok
        ));
        assert!(matches!(
            apply(&mut orgs, "install", claim("app"), 0),
            Response::Duplicate
        ));
        assert!(matches!(
            apply(&mut orgs, "install", claim("other"), 0),
            Response::Rejected { .. }
        ));
    }
}
