use super::*;

fn view() -> CommandView {
    let mut view = CommandView::new(SessionId::new(), 1_000_000);
    view.binding = Some(json!({"agent":"assistant","build_id":"v1"}));
    view.open = Some(EventContext::turn(TurnId::new(), MessageId::new()));
    view
}

fn approval(id: &str) -> ToolCall {
    ToolCall {
        id: format!("tool_approval_{id}"),
        name: "approve_tool_call".into(),
        arguments: json!({"code":"tool_approval_required","error":"waiting", "tool_call_id":id,
            "tool":"mutate","arguments":{"n":1},"fingerprint":format!("sha256:{id}"),
            "risk":"policy","mode":"normal","asked_at":"1970-01-01T00:16:40Z",
            "expires_at":"1970-01-01T00:18:20Z"}),
    }
}
fn result(id: &str) -> ToolCompletedData {
    ToolCompletedData::success(id.into(), String::new(), vec![], None)
}
fn call(id: &str) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: "render_client".into(),
        arguments: json!({}),
    }
}

#[test]
fn empty_command_identity_cannot_be_hidden_by_a_namespace() {
    let result = prepare(
        SessionCommand::Cancel {
            id: String::new(),
            input: MessageId::new(),
        },
        view(),
    );
    assert!(result.err().unwrap().to_string().contains("identity"));
}

#[test]
fn idempotent_binding_still_opens_at_command_capacity() {
    let mut view = view();
    view.command_count = 100_000;
    let command = SessionCommand::Create {
        binding: view.binding.clone().unwrap(),
    };
    assert!(prepare(command, view).is_ok());
}

#[test]
fn accepted_approval_replays_after_its_deadline_and_without_a_pending_call() {
    let mut view = view();
    view.pending = vec![approval("a")];
    let command = SessionCommand::Approve {
        id: "answer".into(),
        approvals: vec![ApprovalCommit {
            turn_id: view.open.as_ref().unwrap().turn_id.unwrap(),
            request_id: view.pending[0].id.clone(),
            decision: ToolApprovalDecision::Allow,
        }],
    };
    let plan = prepare(command.clone(), view.clone()).unwrap();
    assert_eq!(plan.objects.len(), 1);
    view.now_ms = 2_000_000;
    view.pending.clear();
    view.open = None;
    view.previous = Some(CommandReceipt {
        fingerprint: plan.fingerprint,
        value: plan.reply.clone(),
    });
    let retry = prepare(command, view).unwrap();
    assert!(retry.replay);
    assert_eq!(retry.reply, plan.reply);
    assert!(retry.events.is_empty());
    assert!(retry.objects.is_empty());
    assert!(matches!(retry.control, ControlUpdate::None));
}

#[test]
fn omitted_approval_has_no_persisted_permission_and_speaks_the_shared_outcome() {
    use everruns_contracts::execution_api::ToolApprovalAnswer;
    let mut view = view();
    view.pending = vec![approval("a"), approval("b")];
    let turn = view.open.as_ref().unwrap().turn_id.unwrap();
    let plan = prepare(
        SessionCommand::SubmitApprovals {
            id: "answer".into(),
            turn,
            decisions: vec![ToolApprovalAnswer::new(
                view.pending[0].id.clone(),
                ToolApprovalDecision::Allow,
            )],
            authorizer: None,
            partial: false,
        },
        view,
    )
    .unwrap();
    assert_eq!(
        plan.objects.len(),
        1,
        "silence must not manufacture a permission record"
    );
    assert_eq!(plan.reply["resolved"][1]["outcome"], "not_approved");
    let event = serde_json::to_value(&plan.events[2]).unwrap();
    assert!(
        event["data"]["result"][0]["text"]
            .as_str()
            .unwrap()
            .contains("not_approved")
    );
    let spoken = serde_json::to_value(&plan.events[3]).unwrap();
    assert!(
        spoken["data"]["message"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("didn't approve")
    );
    assert!(matches!(plan.control, ControlUpdate::Resume));
}

#[test]
fn client_results_use_canonical_names_and_partial_batches_do_not_resume() {
    let mut view = view();
    view.pending = vec![call("a"), call("b")];
    let turn = view.open.as_ref().unwrap().turn_id.unwrap();
    let command = SessionCommand::Resolve {
        id: "first".into(),
        turn,
        results: vec![result("a")],
    };
    let plan = prepare(command, view.clone()).unwrap();
    assert!(matches!(plan.control, ControlUpdate::None));
    assert_eq!(
        serde_json::to_value(&plan.events[0]).unwrap()["data"]["tool_name"],
        "render_client"
    );
    view.pending.remove(0);
    let plan = prepare(
        SessionCommand::Resolve {
            id: "second".into(),
            turn,
            results: vec![result("b")],
        },
        view,
    )
    .unwrap();
    assert!(matches!(plan.control, ControlUpdate::Resume));
}

#[test]
fn a_malformed_member_rejects_the_entire_mixed_batch() {
    let mut view = view();
    view.pending = vec![approval("a"), call("b")];
    let turn = view.open.as_ref().unwrap().turn_id.unwrap();
    let result = prepare(
        SessionCommand::ResolveWaits {
            id: "batch".into(),
            turn,
            approvals: vec![ApprovalCommit {
                turn_id: turn,
                request_id: view.pending[0].id.clone(),
                decision: ToolApprovalDecision::AllowAlways,
            }],
            results: vec![result("not-pending")],
        },
        view,
    );
    assert!(result.err().unwrap().to_string().contains("pending call"));
}

#[test]
fn sequence_exhaustion_rejects_a_seed_before_the_first_append() {
    let mut view = view();
    view.head = i32::MAX - 1;
    let result = prepare(
        SessionCommand::Seed {
            id: "seed".into(),
            messages: vec![RuntimeMessage::user("one"), RuntimeMessage::user("two")],
        },
        view,
    );
    assert!(
        result
            .err()
            .unwrap()
            .to_string()
            .contains("sequence capacity")
    );
}

#[test]
fn a_command_cannot_reuse_another_payloads_receipt() {
    let mut view = view();
    view.previous = Some(CommandReceipt {
        fingerprint: json!({"input":MessageId::new()}),
        value: json!({}),
    });
    assert!(
        prepare(
            SessionCommand::Cancel {
                id: "cancel".into(),
                input: MessageId::new()
            },
            view
        )
        .err()
        .unwrap()
        .to_string()
        .contains("different input")
    );
}

#[test]
fn restored_build_retry_is_fenced_binding_preserving_and_idempotent() {
    let mut facts = view();
    facts.execution_active = false;
    facts.suspended = true;
    facts.suspension_reason = Some("retained_build_unavailable".into());
    let command = SessionCommand::RetryExecution {
        id: "restore-v1".into(),
        binding: facts.binding.clone().unwrap(),
    };
    let plan = prepare(command.clone(), facts.clone()).unwrap();
    assert!(matches!(plan.control, ControlUpdate::RetryExecution));
    assert!(plan.events.is_empty() && plan.objects.is_empty());
    facts.execution_active = true;
    assert!(prepare(command.clone(), facts.clone()).is_err());
    facts.execution_active = false;
    facts.binding.as_mut().unwrap()["build_id"] = json!("changed");
    assert!(prepare(command.clone(), facts.clone()).is_err());
    facts.binding = Some(command.fingerprint());
    facts.suspension_reason = Some("uncertain_agent_start".into());
    assert!(prepare(command.clone(), facts.clone()).is_err());
    // A lost reply must replay even after execution restarts or a different
    // suspension appears; it must not clear that later suspension.
    facts.execution_active = true;
    facts.previous = Some(CommandReceipt {
        fingerprint: plan.fingerprint,
        value: plan.reply.clone(),
    });
    let replay = prepare(command, facts).unwrap();
    assert!(replay.replay && matches!(replay.control, ControlUpdate::None));
    assert_eq!(replay.reply, plan.reply);
}

#[test]
fn causal_admission_retry_retains_first_commit_without_changing_identity() {
    use crate::causal::CausalContext;
    let mut message = crate::RuntimeMessage::user("hello");
    let original = CausalContext::from_traceparents([
        "00-1234567890abcdef1234567890abcdef-1234567890abcdef-00",
    ]);
    original.write_metadata(&mut message.metadata);
    let mut legacy_fingerprint = serde_json::to_value(&message).unwrap();
    legacy_fingerprint
        .as_object_mut()
        .unwrap()
        .remove("created_at");
    let command = SessionCommand::Admit {
        message: Box::new(message.clone()),
        cancelled: false,
        context: None,
    };
    let first = prepare(command, view()).unwrap();
    let crate::events::EventData::InputMessage(accepted) = &first.events[0].data else {
        panic!("input event")
    };
    assert_eq!(
        CausalContext::from_metadata(accepted.message.metadata.as_ref()),
        original
    );

    CausalContext::from_traceparents(["00-2234567890abcdef1234567890abcdef-2234567890abcdef-00"])
        .write_metadata(&mut message.metadata);
    let mut retry_view = view();
    retry_view.previous = Some(CommandReceipt {
        fingerprint: legacy_fingerprint,
        value: first.reply.clone(),
    });
    let retry = prepare(
        SessionCommand::Admit {
            message: Box::new(message),
            cancelled: false,
            context: None,
        },
        retry_view,
    )
    .unwrap();
    assert!(retry.replay);
    assert!(retry.events.is_empty());
    assert_eq!(retry.reply, first.reply);
}

fn branch_view() -> CommandView {
    let mut view = view();
    view.open = None;
    view.execution_active = false;
    view.head = 6;
    view.history = Some(history::HistoryView {
        revision: 3,
        active: history::DEFAULT_BRANCH.into(),
        retained: None,
        requested: Some(Ok(vec![history::SequenceRange::new(1, 3)])),
        branches: 1,
        obligations: false,
    });
    view
}

fn select(revision: u64, ranges: Option<Vec<history::SequenceRange>>) -> SessionCommand {
    SessionCommand::SelectBranch {
        id: "rewind".into(),
        expected_revision: revision,
        branch: "rewound".into(),
        ranges,
        discard: false,
    }
}

#[test]
fn branch_selection_commits_canonical_ranges_at_the_next_revision_and_replays() {
    let ranges = Some(vec![history::SequenceRange::new(1, 3)]);
    let plan = prepare(select(3, ranges.clone()), branch_view()).unwrap();
    assert_eq!(plan.key.as_deref(), Some("history_branch:rewind"));
    assert!(
        plan.events.is_empty(),
        "branch changes never rewrite the journal"
    );
    let ControlUpdate::SelectBranch {
        branch,
        ranges: selected,
        revision,
        discard,
    } = &plan.control
    else {
        panic!("expected a branch selection");
    };
    assert_eq!(
        (branch.as_str(), *revision, *discard),
        ("rewound", 4, false)
    );
    assert_eq!(selected, &[history::SequenceRange::new(1, 3)]);
    assert_eq!(plan.reply["revision"], 4);

    // A lost reply replays even though the revision moved on.
    let mut retry = branch_view();
    retry.history.as_mut().unwrap().revision = 4;
    retry.previous = Some(CommandReceipt {
        fingerprint: plan.fingerprint.clone(),
        value: plan.reply.clone(),
    });
    let replay = prepare(select(3, ranges.clone()), retry.clone()).unwrap();
    assert!(replay.replay);
    assert_eq!(replay.reply, plan.reply);
    assert!(matches!(replay.control, ControlUpdate::None));
    assert!(
        prepare(select(3, None), retry.clone()).is_err(),
        "a reused identity with different input must conflict"
    );

    // A host that keeps the fingerprint as its digest answers the same.
    retry.previous = Some(CommandReceipt {
        fingerprint: fingerprint_digest(&plan.fingerprint),
        value: plan.reply.clone(),
    });
    let replay = prepare(select(3, ranges), retry.clone()).unwrap();
    assert!(replay.replay);
    assert_eq!(replay.reply, plan.reply);
    assert!(prepare(select(3, None), retry).is_err());
}

#[test]
fn a_fingerprint_digest_ignores_key_order_but_not_content() {
    let full = json!({"b": 1, "a": [true, null, "x", {"d": 2.5, "c": "y"}]});
    let reordered: Value =
        serde_json::from_str(r#"{"a":[true,null,"x",{"c":"y","d":2.5}],"b":1}"#).unwrap();
    let digest = fingerprint_digest(&full);
    assert!(same_fingerprint(&digest, &reordered));
    assert!(!same_fingerprint(
        &digest,
        &json!({"a": [true, null, "x"], "b": 1})
    ));
    assert!(!same_fingerprint(
        &digest,
        &json!({"b": "1", "a": [true, null, "x", {"d": 2.5, "c": "y"}]})
    ));
    // A full fingerprint compares as it always did, even one that holds
    // the digest's key beside others.
    assert!(same_fingerprint(&full, &reordered));
    let lookalike = json!({"$fingerprint_sha256": "x", "other": 1});
    assert!(same_fingerprint(&lookalike, &lookalike.clone()));
}

#[test]
fn branch_selection_refuses_unsupported_stale_or_busy_authorities() {
    let ranges = Some(vec![history::SequenceRange::new(1, 3)]);
    let mut unsupported = branch_view();
    unsupported.history = None;
    assert!(
        prepare(select(3, ranges.clone()), unsupported)
            .err()
            .unwrap()
            .to_string()
            .contains("does not support")
    );
    assert!(matches!(
        prepare(select(2, ranges.clone()), branch_view()),
        Err(CommandError::Conflict(
            "conversation history revision changed"
        ))
    ));
    let busy: [fn(&mut CommandView); 6] = [
        |view| view.execution_active = true,
        |view| view.suspended = true,
        |view| view.open = Some(EventContext::turn(TurnId::new(), MessageId::new())),
        |view| view.pending = vec![call("client")],
        |view| view.queued = 1,
        |view| view.history.as_mut().unwrap().obligations = true,
    ];
    for apply in busy {
        let mut view = branch_view();
        apply(&mut view);
        assert!(
            matches!(
                prepare(select(3, ranges.clone()), view),
                Err(CommandError::Conflict(message)) if message.contains("quiescent")
            ),
            "owed work must refuse a branch change"
        );
    }
}

#[test]
fn branch_selection_conflicts_on_a_different_lineage_and_needs_known_branches() {
    let mut view = branch_view();
    view.history.as_mut().unwrap().retained = Some(vec![history::SequenceRange::new(1, 6)]);
    assert!(matches!(
        prepare(
            select(3, Some(vec![history::SequenceRange::new(1, 3)])),
            view.clone()
        ),
        Err(CommandError::Conflict(_))
    ));
    // Reselecting a retained branch takes its retained ranges.
    let plan = prepare(select(3, None), view).unwrap();
    assert!(matches!(
        plan.control,
        ControlUpdate::SelectBranch { ref ranges, .. }
            if ranges == &[history::SequenceRange::new(1, 6)]
    ));
    assert!(prepare(select(3, None), branch_view()).is_err());
    let mut invalid = branch_view();
    invalid.history.as_mut().unwrap().requested = Some(Err("whole turns".into()));
    assert!(prepare(select(3, Some(vec![])), invalid).is_err());

    // Selecting the active branch again changes nothing.
    let mut active = branch_view();
    let facts = active.history.as_mut().unwrap();
    facts.active = "rewound".into();
    facts.retained = Some(vec![history::SequenceRange::new(1, 3)]);
    let plan = prepare(select(3, None), active).unwrap();
    assert!(matches!(plan.control, ControlUpdate::None));
    assert_eq!(plan.reply["changed"], false);
}

/// EVE-1339: a truncating restore drops the active branch from the catalog
/// instead of retaining it, so it neither grows the catalog nor shares a
/// fingerprint with the retaining selection of the same identity.
#[test]
fn discarding_selection_replaces_the_active_branch_and_fingerprints_apart() {
    let ranges = Some(vec![history::SequenceRange::new(1, 3)]);
    let discarding = |ranges| SessionCommand::SelectBranch {
        id: "rewind".into(),
        expected_revision: 3,
        branch: "rewound".into(),
        ranges,
        discard: true,
    };
    let mut full = branch_view();
    full.history.as_mut().unwrap().branches = history::MAX_BRANCHES;
    assert!(matches!(
        prepare(select(3, ranges.clone()), full.clone()),
        Err(CommandError::Capacity(_))
    ));
    let plan = prepare(discarding(ranges.clone()), full).unwrap();
    assert!(matches!(
        plan.control,
        ControlUpdate::SelectBranch { discard: true, .. }
    ));
    assert_eq!(plan.fingerprint["discard"], true);
    assert!(
        select(3, ranges.clone())
            .fingerprint()
            .get("discard")
            .is_none(),
        "retaining selections keep their pre-existing fingerprint"
    );
    let mut retry = branch_view();
    retry.previous = Some(CommandReceipt {
        fingerprint: plan.fingerprint.clone(),
        value: plan.reply.clone(),
    });
    assert!(
        prepare(select(3, ranges), retry).is_err(),
        "a retaining retry cannot replay a discarding command"
    );
}

/// EVE-1339: deleting a retained branch bumps the revision, never touches
/// the active branch and needs no quiescence.
#[test]
fn dropping_a_branch_removes_only_retained_inactive_branches() {
    let drop = |branch: &str| SessionCommand::DropBranch {
        id: "drop".into(),
        expected_revision: 3,
        branch: branch.into(),
    };
    let mut view = branch_view();
    view.execution_active = true;
    view.history.as_mut().unwrap().retained = Some(vec![history::SequenceRange::new(1, 3)]);
    let plan = prepare(drop("old"), view.clone()).unwrap();
    assert_eq!(plan.key.as_deref(), Some("history_branch_drop:drop"));
    assert!(matches!(
        plan.control,
        ControlUpdate::DropBranch { ref branch, revision: 4 } if branch == "old"
    ));
    assert_eq!(plan.reply["branch"], history::DEFAULT_BRANCH);
    assert!(
        prepare(drop(history::DEFAULT_BRANCH), view.clone()).is_err(),
        "the active branch cannot be deleted"
    );
    let mut stale = view.clone();
    stale.history.as_mut().unwrap().revision = 4;
    assert!(matches!(
        prepare(drop("old"), stale),
        Err(CommandError::Conflict(_))
    ));
    let mut missing = view;
    missing.history.as_mut().unwrap().retained = None;
    assert!(prepare(drop("old"), missing).is_err());
}

fn permission_request(id: &str, people: Vec<String>) -> ToolCall {
    let mut call = approval(id);
    call.arguments["permission"] = json!({
        "permission": "github.pull_request.merge", "title": "Merge pull requests",
        "target": {"type": "github_repository", "id": "a/b"},
        "options": [{"permission": "github.pull_request.merge", "title": "Merge pull requests",
            "includes": ["github.pull_request.merge"], "target": {"type": "github_repository", "id": "a/b"}, "scopes": ["once", "chat"]}],
        "approvers": {"people": people},
    });
    call
}

fn submit(
    view: CommandView,
    answer: everruns_contracts::execution_api::ToolApprovalAnswer,
    authorizer: Option<uuid::Uuid>,
) -> std::result::Result<CommandPlan, CommandError> {
    let turn = view.open.as_ref().unwrap().turn_id.unwrap();
    prepare(
        SessionCommand::SubmitApprovals {
            id: "answer".into(),
            turn,
            decisions: vec![answer],
            authorizer,
            partial: true,
        },
        view,
    )
}

#[test]
fn answering_one_request_leaves_the_others_open() {
    use everruns_contracts::execution_api::ToolApprovalAnswer;
    use everruns_contracts::permissions::PermissionScope;
    let mut view = view();
    view.pending = vec![permission_request("a", vec![]), approval("b")];
    let answer = |scope| ToolApprovalAnswer {
        scope: Some(scope),
        ..ToolApprovalAnswer::new(view.pending[0].id.clone(), ToolApprovalDecision::Allow)
    };
    let plan = submit(view.clone(), answer(PermissionScope::Chat), None).unwrap();
    assert_eq!(plan.reply["resolved"].as_array().unwrap().len(), 1);
    assert!(!matches!(plan.control, ControlUpdate::Resume));
    assert_eq!(plan.objects.len(), 1);
    // Nobody can allow more than the request offered.
    assert!(submit(view.clone(), answer(PermissionScope::Always), None).is_err());
}

#[test]
fn a_request_about_one_persons_account_is_theirs_to_allow() {
    use everruns_contracts::execution_api::ToolApprovalAnswer;
    let owner = uuid::Uuid::new_v4();
    let mut view = view();
    view.pending = vec![permission_request("a", vec![owner.to_string()])];
    let answer = |decision| ToolApprovalAnswer::new(view.pending[0].id.clone(), decision);
    let allow = || answer(ToolApprovalDecision::Allow);
    assert!(submit(view.clone(), allow(), Some(owner)).is_ok());
    assert!(submit(view.clone(), allow(), Some(uuid::Uuid::new_v4())).is_err());
    assert!(submit(view.clone(), allow(), None).is_err());
    assert!(submit(view.clone(), answer(ToolApprovalDecision::Reject), None).is_ok());
}
