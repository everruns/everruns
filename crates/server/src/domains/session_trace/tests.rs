// Trace API over real events in a real database: batching, elision, step
// detail, request pages, event lists and org isolation.

use std::sync::Arc;

use chrono::Utc;
use everruns_contracts::tool_types::ToolCall;
use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
use everruns_core::events::{
    Event, EventContext, LlmGenerationData, ToolCompletedData, ToolStartedData, TurnCompletedData,
    TurnStartedData,
};
use everruns_core::message::RuntimeMessage;
use everruns_core::{Caller, ContentPart, DEFAULT_ORG_ID, TokenUsage};
use serde_json::json;

use super::*;
use crate::domains::common::{Command, CommandErrorKind, Ctx};
use crate::storage::{CreateEventRow, StorageBackend};

fn row(event: Event) -> CreateEventRow {
    let value = serde_json::to_value(&event).expect("serialize event");
    CreateEventRow {
        session_id: event.session_id,
        event_type: event.event_type.clone(),
        ts: Utc::now(),
        context: value["context"].clone(),
        data: value["data"].clone(),
        metadata: None,
        tags: None,
    }
}

fn ctx(db: &Arc<StorageBackend>, org: i64) -> Ctx {
    Ctx::minimal_for_test(Caller::internal(org), db.clone(), None)
}

/// One turn: a model call asking for `calls` (tool name, succeeds), the
/// calls, then an answer. The history grows by two messages per turn.
fn turn(
    session: SessionId,
    prompt: &str,
    history: usize,
    calls: &[(&str, bool)],
) -> Vec<CreateEventRow> {
    let turn = TurnId::new();
    let message = MessageId::new();
    let ctx = EventContext::turn(turn, message);
    let messages: Vec<RuntimeMessage> = (0..history)
        .map(|i| RuntimeMessage::user(format!("message {i}")))
        .collect();
    let tool_calls: Vec<ToolCall> = calls
        .iter()
        .enumerate()
        .map(|(i, (name, _))| ToolCall {
            id: format!("call_{}_{i}", turn.uuid().simple()),
            name: (*name).to_string(),
            arguments: json!({"i": i}),
        })
        .collect();
    let mut out = vec![
        row(Event::new(
            session,
            ctx.clone(),
            TurnStartedData {
                turn_id: turn,
                input_message_id: message,
                input_content: Some(prompt.to_string()),
                agent_id: None,
                agent_name: None,
                agent_description: None,
                origin: None,
            },
        )),
        row(Event::new(
            session,
            ctx.clone(),
            LlmGenerationData::success(
                messages.clone(),
                vec![],
                Some("Working.".to_string()),
                tool_calls.clone(),
                "gpt-6.1-sol".to_string(),
                None,
                Some(TokenUsage::new(100, 10)),
                Some(500),
                None,
            )
            .with_request_body(Some(json!({
                "model": "gpt-6.1-sol",
                "input": [{"type": "reasoning", "encrypted_content": "enc-do-not-publish"}]
            }))),
        )),
    ];
    for (call, (_, ok)) in tool_calls.iter().zip(calls) {
        out.push(row(Event::new(
            session,
            ctx.clone(),
            ToolStartedData {
                tool_call: call.clone(),
                tool_call_fingerprint: None,
                display_name: None,
                narration: None,
                side_effect_class: None,
            },
        )));
        let mut done = ToolCompletedData::success(
            call.id.clone(),
            call.name.clone(),
            vec![ContentPart::text("ok")],
            Some(10),
        );
        if !ok {
            done.success = false;
            done.status = "error".to_string();
            done.error = Some("boom".to_string());
        }
        out.push(row(Event::new(session, ctx.clone(), done)));
    }
    let mut longer = messages;
    longer.push(RuntimeMessage::user("tool results"));
    out.push(row(Event::new(
        session,
        ctx.clone(),
        LlmGenerationData::success(
            longer,
            vec![],
            Some("Done.".to_string()),
            vec![],
            "gpt-6.1-sol".to_string(),
            None,
            Some(TokenUsage::new(100, 10)),
            Some(500),
            None,
        ),
    )));
    out.push(row(Event::new(
        session,
        ctx,
        serde_json::from_value::<TurnCompletedData>(json!({
            "turn_id": turn.to_string(),
            "iterations": 2,
            "usage": {"input_tokens": 200, "output_tokens": 20}
        }))
        .expect("turn.completed payload"),
    )));
    out
}

async fn seeded() -> (Arc<StorageBackend>, SessionId) {
    seeded_with(false).await
}

/// Store each `llm.generation` row's prompt in the request store, as the
/// event service does, leaving the row with digests only.
async fn split_prompts(db: &StorageBackend, rows: Vec<CreateEventRow>) -> Vec<CreateEventRow> {
    let mut out = Vec::with_capacity(rows.len());
    for mut row in rows {
        if row.event_type == "llm.generation" {
            let mut data: LlmGenerationData = serde_json::from_value(row.data.clone()).unwrap();
            let parts = data.detach_request();
            db.database()
                .store_llm_request_parts(row.session_id.uuid(), parts)
                .await
                .unwrap();
            row.data = serde_json::to_value(&data).unwrap();
            assert_eq!(row.data["messages"], json!([]));
            assert!(row.data.get("request_body").is_none());
        }
        out.push(row);
    }
    out
}

/// [`seeded`], with each model call's prompt in the request store when
/// `split`, as new events store it; inline otherwise, as older events do.
async fn seeded_with(split: bool) -> (Arc<StorageBackend>, SessionId) {
    let db = Arc::new(StorageBackend::test_database());
    let session = db.create_test_session().await;
    let prepare = |rows: Vec<CreateEventRow>| {
        let db = db.clone();
        async move {
            if split {
                split_prompts(&db, rows).await
            } else {
                rows
            }
        }
    };
    // Turn 1: one call. Turn 2: a batch of 12 web_fetch calls (5 failed),
    // then 3 get_agent calls. Turn 3: 250 alternating calls, never batched.
    db.create_events(prepare(turn(session, "first", 2, &[("web_fetch", true)])).await)
        .await
        .unwrap();
    let mut calls: Vec<(&str, bool)> = (0..12)
        .map(|i| ("web_fetch", i % 3 != 0 && i != 1))
        .collect();
    calls.extend([("get_agent", true); 3]);
    db.create_events(prepare(turn(session, "second", 4, &calls)).await)
        .await
        .unwrap();
    let alternating: Vec<(&str, bool)> = (0..250)
        .map(|i| (if i % 2 == 0 { "a" } else { "b" }, i % 50 != 7))
        .collect();
    db.create_events(prepare(turn(session, "third", 6, &alternating)).await)
        .await
        .unwrap();
    (db, session)
}

#[tokio::test]
async fn overview_counts_and_buckets() {
    let (db, session) = seeded().await;
    let overview = GetSessionTrace {
        session_id: session.to_string(),
        buckets: Some(2),
    }
    .execute(&ctx(&db, DEFAULT_ORG_ID))
    .await
    .unwrap();
    assert_eq!(overview.turn_count, 3);
    // Model call + answer per turn, plus the tool calls.
    assert_eq!(overview.step_count, 3 * 2 + 1 + 15 + 250);
    assert_eq!(overview.bucket_size, 2);
    assert_eq!(overview.buckets.len(), 2);
    assert_eq!(overview.buckets[0].from_turn, 1);
    assert_eq!(overview.buckets[1].to_turn, 3);
    assert_eq!(overview.error_turns, vec![3, 2]);
}

#[tokio::test]
async fn turns_fold_repeated_calls_and_elide_long_turns() {
    let (db, session) = seeded().await;
    let page = ListSessionTraceTurns {
        session_id: session.to_string(),
        before: None,
        after: None,
        around: None,
        sequence: None,
        limit: None,
    }
    .execute(&ctx(&db, DEFAULT_ORG_ID))
    .await
    .unwrap();
    assert_eq!(page.turn_count, 3);
    assert!(!page.has_earlier && !page.has_later);
    assert_eq!(page.turns.len(), 3);

    let first = &page.turns[0];
    assert_eq!(first.prompt.as_deref(), Some("first"));
    assert_eq!(first.items.len(), 3);

    let second = &page.turns[1];
    let shape: Vec<&str> = second
        .items
        .iter()
        .map(|i| match i {
            TraceItem::Step(s) => s.kind.as_str(),
            TraceItem::Batch(_) => "batch",
            TraceItem::Gap(_) => "gap",
        })
        .collect();
    assert_eq!(shape, ["model", "batch", "tool", "tool", "tool", "answer"]);
    let TraceItem::Batch(batch) = &second.items[1] else {
        unreachable!()
    };
    assert_eq!((batch.name.as_str(), batch.count), ("web_fetch", 12));
    assert_eq!((batch.failed, batch.succeeded), (5, 7));
    assert_eq!(batch.failures.len(), 5);
    assert!(batch.failures.iter().all(|f| f.status == "error"));

    let third = &page.turns[2];
    assert_eq!(third.items.len(), 25);
    let TraceItem::Gap(gap) = &third.items[12] else {
        unreachable!()
    };
    // 252 rows; 12 kept at each end.
    assert_eq!((gap.first_step, gap.last_step, gap.count), (13, 240, 228));
    assert_eq!(gap.errors, 4);

    // A cursor page around the third turn's event sequence.
    let around = ListSessionTraceTurns {
        session_id: session.to_string(),
        before: None,
        after: None,
        around: None,
        sequence: Some(third.start_sequence + 3),
        limit: Some(1),
    }
    .execute(&ctx(&db, DEFAULT_ORG_ID))
    .await
    .unwrap();
    assert_eq!(around.turns.len(), 1);
    assert_eq!(around.turns[0].turn, 3);
    assert!(around.has_earlier && !around.has_later);

    let gap_steps = ListSessionTraceSteps {
        session_id: session.to_string(),
        turn: 3,
        from_step: Some(gap.first_step),
        to_step: Some(gap.last_step),
        errors_only: Some(true),
        limit: Some(2),
    }
    .execute(&ctx(&db, DEFAULT_ORG_ID))
    .await
    .unwrap();
    assert_eq!(gap_steps.steps.len(), 2);
    assert!(gap_steps.next_step.is_some());
}

#[tokio::test]
async fn step_detail_and_request_show_what_changed() {
    let (db, session) = seeded().await;
    step_detail_and_request(&db, session).await;
}

/// The same reads over events whose prompts are in the request store give
/// the same answers as over events that carry them inline.
#[tokio::test]
async fn split_prompts_read_back_like_inline_ones() {
    let (db, session) = seeded_with(true).await;
    step_detail_and_request(&db, session).await;
}

/// The Events view's read: the prompt of one model call, by sequence, for
/// both stored shapes.
#[tokio::test]
async fn generation_request_returns_the_prompt_for_both_shapes() {
    for split in [false, true] {
        let (db, session) = seeded_with(split).await;
        let c = ctx(&db, DEFAULT_ORG_ID);
        let generation = db
            .database()
            .latest_context_generation(session)
            .await
            .unwrap()
            .expect("a model call");
        let request = GetSessionGenerationRequest {
            session_id: session.to_string(),
            sequence: generation.sequence,
        }
        .execute(&c)
        .await
        .unwrap();
        assert_eq!(request.messages.len(), 7, "split: {split}");
        assert_eq!(request.messages[0]["role"], json!("user"));
        let not_model = GetSessionGenerationRequest {
            session_id: session.to_string(),
            sequence: 1,
        }
        .execute(&c)
        .await;
        assert!(not_model.is_err(), "split: {split}");
    }
}

async fn step_detail_and_request(db: &Arc<StorageBackend>, session: SessionId) {
    let c = ctx(db, DEFAULT_ORG_ID);
    let tool = GetSessionTraceStep {
        session_id: session.to_string(),
        turn: 1,
        step: 2,
        full: None,
    }
    .execute(&c)
    .await
    .unwrap();
    assert_eq!(tool.step.kind, "tool");
    assert_eq!(tool.input.unwrap().value, Some(json!({"i": 0})));
    assert!(tool.output.is_some());
    let types: Vec<_> = tool.events.iter().map(|e| e.event_type.as_str()).collect();
    assert_eq!(types, ["tool.started", "tool.completed"]);

    let answer = GetSessionTraceStep {
        session_id: session.to_string(),
        turn: 1,
        step: 3,
        full: None,
    }
    .execute(&c)
    .await
    .unwrap();
    let request = answer.request.unwrap();
    // The answer's request adds one message to the previous call's two.
    assert_eq!((request.message_count, request.new_from), (3, 2));
    assert_eq!(request.new_messages.len(), 1);

    let page = ListSessionTraceRequest {
        session_id: session.to_string(),
        turn: 1,
        step: 3,
        role: Some("user".to_string()),
        offset: Some(1),
        limit: Some(1),
        full: None,
        native: None,
    }
    .execute(&c)
    .await
    .unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].index, 1);
    assert!(page.messages[0].content.is_some());
    // The answer's call recorded no provider body; the first call did.
    assert!(!page.has_native_request && page.native_request.is_none());
    let native = ListSessionTraceRequest {
        session_id: session.to_string(),
        turn: 1,
        step: 1,
        role: None,
        offset: None,
        limit: None,
        full: None,
        native: Some(true),
    }
    .execute(&c)
    .await
    .unwrap();
    assert!(native.has_native_request);
    let body = native.native_request.unwrap();
    assert_eq!(body["model"], json!("gpt-6.1-sol"));
    assert!(!body.to_string().contains("do-not-publish"), "{body}");

    let not_model = ListSessionTraceRequest {
        session_id: session.to_string(),
        turn: 1,
        step: 2,
        role: None,
        offset: None,
        limit: None,
        full: None,
        native: None,
    }
    .execute(&c)
    .await;
    assert!(not_model.is_err());

    let events = ListSessionTraceTurnEvents {
        session_id: session.to_string(),
        turn: 1,
        after_sequence: None,
        limit: Some(3),
    }
    .execute(&c)
    .await
    .unwrap();
    assert_eq!(events.events.len(), 3);
    assert_eq!(events.events[0].event_type, "turn.started");
    let rest = ListSessionTraceTurnEvents {
        session_id: session.to_string(),
        turn: 1,
        after_sequence: events.next_after_sequence,
        limit: None,
    }
    .execute(&c)
    .await
    .unwrap();
    assert_eq!(rest.events.len(), 3);
    assert_eq!(rest.events.last().unwrap().event_type, "turn.completed");
    assert!(rest.next_after_sequence.is_none());
}

#[tokio::test]
async fn turn_input_loads_full_text_from_its_start_event() {
    let db = Arc::new(StorageBackend::test_database());
    let session = db.create_test_session().await;
    let input = "The original input contains a long line.\n".repeat(2_000);
    db.create_events(turn(session, &input, 0, &[]))
        .await
        .unwrap();
    let command = || GetSessionTraceTurnInput {
        session_id: session.to_string(),
        turn: 1,
    };
    let full = command().run(&ctx(&db, DEFAULT_ORG_ID)).await.unwrap();
    assert_eq!(full.content.as_deref(), Some(input.as_str()));
    assert!(command().run(&ctx(&db, 424_242)).await.is_err());
}

#[tokio::test]
async fn other_orgs_cannot_read_a_trace() {
    let (db, session) = seeded().await;
    let err = GetSessionTrace {
        session_id: session.to_string(),
        buckets: None,
    }
    .execute(&ctx(&db, 424_242))
    .await
    .unwrap_err();
    assert!(matches!(err.kind, CommandErrorKind::NotFound(_)), "{err:?}");
}

/// Seeded large-session check against the success bars in
/// knowledge/ui/session-trace.md: 10K turns and ~1M steps, one turn with 10K
/// tool calls. Seeding takes a while, so it runs only with
/// `EVERRUNS_TRACE_BENCH=1`; it prints p95s and asserts the server bars.
#[tokio::test]
async fn large_session_meets_the_success_bars() {
    if std::env::var("EVERRUNS_TRACE_BENCH").as_deref() != Ok("1") {
        return;
    }
    let db = Arc::new(StorageBackend::test_database());
    let session = db.create_test_session().await;
    let id = session.uuid();
    let pool = db.database().pool().clone();
    // Index rows straight from SQL: 10K turns of ~100 steps, alternating
    // tools so nothing batches, and turn 5000 with 10K calls of one tool.
    for sql in [
        "INSERT INTO session_trace_turns (session_id, turn_no, turn_id, start_sequence, end_sequence, \
            started_at, ended_at, status, prompt_preview, step_count, model_calls, tool_calls, \
            subagent_calls, error_count, input_tokens, output_tokens) \
         SELECT $1, t, gen_random_uuid(), t * 1000, t * 1000 + 999, \
            NOW() - make_interval(secs => 100000 - t * 10), NOW() - make_interval(secs => 100000 - t * 10 - 5), \
            CASE WHEN t % 97 = 0 THEN 'failed' ELSE 'completed' END, 'prompt ' || t, \
            CASE WHEN t = 5000 THEN 10002 ELSE 100 END, 2, 98, 0, (t % 97 = 0)::INT, 1000, 100 \
         FROM generate_series(1, 10000) t",
        "INSERT INTO session_trace_steps (session_id, turn_no, step_no, kind, status, start_sequence, \
            end_sequence, started_at, duration_ms, name, target, result, tool_call_id) \
         SELECT $1, t, s, 'tool', CASE WHEN s % 31 = 0 THEN 'error' ELSE 'success' END, \
            t * 1000 + s, t * 1000 + s, NOW() - make_interval(secs => 100000 - t * 10), 20, \
            CASE WHEN t = 5000 THEN 'web_fetch' WHEN s % 2 = 0 THEN 'a' ELSE 'b' END, \
            'https://example.com/' || s, 'ok', 'call_' || t || '_' || s \
         FROM generate_series(1, 10000) t, \
              generate_series(1, CASE WHEN t = 5000 THEN 10002 ELSE 100 END) s",
        "INSERT INTO session_trace_state (session_id, projected_sequence, turn_count) \
         VALUES ($1, 0, 10000)",
        "ANALYZE session_trace_turns",
        "ANALYZE session_trace_steps",
    ] {
        sqlx::query(sql).bind(id).execute(&pool).await.unwrap();
    }
    let c = ctx(&db, DEFAULT_ORG_ID);

    async fn p95<F, Fut>(runs: usize, mut f: F) -> std::time::Duration
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = usize>,
    {
        let mut times = Vec::with_capacity(runs);
        for _ in 0..runs {
            let started = std::time::Instant::now();
            f().await;
            times.push(started.elapsed());
        }
        times.sort();
        times[(runs * 95).div_ceil(100) - 1]
    }

    let mut size = 0;
    let first_screen = p95(40, || async {
        let overview = GetSessionTrace {
            session_id: session.to_string(),
            buckets: None,
        }
        .execute(&c)
        .await
        .unwrap();
        let turns = ListSessionTraceTurns {
            session_id: session.to_string(),
            before: None,
            after: None,
            around: None,
            sequence: None,
            limit: None,
        }
        .execute(&c)
        .await
        .unwrap();
        serde_json::to_vec(&overview).unwrap().len() + serde_json::to_vec(&turns).unwrap().len()
    })
    .await;
    for _ in 0..1 {
        size = serde_json::to_vec(
            &ListSessionTraceTurns {
                session_id: session.to_string(),
                before: None,
                after: None,
                around: None,
                sequence: None,
                limit: None,
            }
            .execute(&c)
            .await
            .unwrap(),
        )
        .unwrap()
        .len();
    }
    let big_turn = p95(40, || async {
        let page = ListSessionTraceTurns {
            session_id: session.to_string(),
            before: None,
            after: None,
            around: Some(5000),
            sequence: None,
            limit: Some(1),
        }
        .execute(&c)
        .await
        .unwrap();
        assert_eq!(page.turns[0].items.len(), 1);
        page.turns.len()
    })
    .await;
    let step = p95(40, || async {
        ListSessionTraceSteps {
            session_id: session.to_string(),
            turn: 5000,
            from_step: Some(4000),
            to_step: None,
            errors_only: None,
            limit: None,
        }
        .execute(&c)
        .await
        .unwrap()
        .steps
        .len()
    })
    .await;
    println!(
        "trace bench: first screen p95 {first_screen:?} ({size} bytes of turns), \
         10K-step turn p95 {big_turn:?}, steps page p95 {step:?}"
    );
    assert!(
        first_screen.as_millis() < 150,
        "first screen {first_screen:?}"
    );
    assert!(size < 250 * 1024, "first screen is {size} bytes");
    assert!(big_turn.as_millis() < 150, "10K-step turn {big_turn:?}");
    assert!(step.as_millis() < 100, "steps page {step:?}");
}

/// Events stored with their prompt inline move to the request store on the
/// operator's command and read back the same; the events table refuses any
/// other change.
#[tokio::test]
async fn old_inline_prompts_move_and_read_back_the_same() {
    let (db, session) = seeded_with(false).await;
    let database = db.database();
    let dry = database.move_inline_prompts(None, 100, true).await.unwrap();
    assert!(dry.moved > 0);
    let mut cursor = None;
    let mut moved = 0;
    loop {
        let batch = database
            .move_inline_prompts(cursor, 2, false)
            .await
            .unwrap();
        moved += batch.moved;
        assert_eq!(batch.kept, 0);
        match batch.cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(moved, dry.moved);
    // The seeded prompts are a few words, smaller than their digests, so
    // the rows are checked for shape here, not for size.
    let rows: Vec<serde_json::Value> = sqlx::query_scalar(
        "SELECT data FROM events WHERE session_id = $1 AND event_type = 'llm.generation'",
    )
    .bind(session.uuid())
    .fetch_all(database.pool())
    .await
    .unwrap();
    assert!(!rows.is_empty());
    for row in &rows {
        assert_eq!(row["messages"], json!([]));
        assert!(row["request"].is_object());
        assert!(row.get("request_body").is_none());
    }
    // Nothing is left to move, and the reads answer as before.
    let again = database
        .move_inline_prompts(None, 100, false)
        .await
        .unwrap();
    assert_eq!(again.moved, 0);
    // The walk advances over events with nothing to move, so a run reads
    // each event once instead of searching past them every batch.
    assert!(again.cursor.is_some());
    step_detail_and_request(&db, session).await;

    // Append-only otherwise: a plain update, and a prompt move that would
    // change anything else, are refused.
    let refused = sqlx::query(
        "UPDATE events SET data = data || '{\"x\":1}' WHERE session_id = $1 AND event_type = 'llm.generation'",
    )
    .bind(session.uuid())
    .execute(database.pool())
    .await;
    assert!(refused.is_err());
    let mut tx = everruns_durable::begin_transaction(database.pool())
        .await
        .unwrap();
    sqlx::query("SELECT set_config('app.prompt_move', 'true', true)")
        .execute(&mut *tx)
        .await
        .unwrap();
    let refused = sqlx::query(
        "UPDATE events SET data = data || '{\"x\":1}' WHERE session_id = $1 AND event_type = 'llm.generation'",
    )
    .bind(session.uuid())
    .execute(&mut *tx)
    .await;
    assert!(refused.is_err());
}

/// Parts stored one to an object, as before a call's parts shared one, join
/// larger objects on the operator's command. The prompts read back the same
/// before, between and after the old objects go.
#[tokio::test]
async fn old_prompt_objects_join_and_read_back_the_same() {
    use crate::storage::blob_store::{BlobMetadata, ObjectStoreBlobStore, SharedBlobStore};

    let (db, session) = seeded_with(false).await;
    let blobs: SharedBlobStore = Arc::new(ObjectStoreBlobStore::in_memory());
    let db = Arc::new((*db).clone().with_blob_store(Some(blobs.clone())));
    let database = db.database();
    let moved = database
        .move_inline_prompts(None, 1_000, false)
        .await
        .unwrap();
    assert!(moved.moved > 1);
    let prefix = format!("llm-request-parts/{}/", session.uuid());
    let objects = async || blobs.list_with_prefix(&prefix, None).await.unwrap().len();
    // New writes: at most one object per call.
    assert!(objects().await <= moved.moved);
    step_detail_and_request(&db, session).await;

    // Store the parts as an older server did.
    let digests: Vec<String> =
        sqlx::query_scalar("SELECT digest FROM llm_request_parts WHERE session_id = $1")
            .bind(session.uuid())
            .fetch_all(database.pool())
            .await
            .unwrap();
    let parts = database
        .llm_request_parts(session.uuid(), &digests)
        .await
        .unwrap();
    assert_eq!(parts.len(), digests.len());
    for object in blobs.list_with_prefix(&prefix, None).await.unwrap() {
        blobs.delete(&object.key).await.unwrap();
    }
    let metadata = BlobMetadata::new("llm_request_part", json!({}));
    for (digest, bytes) in parts {
        let key = format!("{prefix}{digest}");
        blobs.put(&key, bytes, &metadata).await.unwrap();
        sqlx::query(
            "UPDATE llm_request_parts SET blob_key = $3 WHERE session_id = $1 AND digest = $2",
        )
        .bind(session.uuid())
        .bind(&digest)
        .bind(&key)
        .execute(database.pool())
        .await
        .unwrap();
    }
    // One object is gone: its row stays as it is.
    let lost = &digests[0];
    blobs.delete(&format!("{prefix}{lost}")).await.unwrap();

    let mut before = session.uuid().as_u128();
    before -= 1;
    let before = Some(uuid::Uuid::from_u128(before));
    let dry = database
        .repack_llm_request_parts(before, true, false)
        .await
        .unwrap();
    assert_eq!(dry.cursor, Some(session.uuid()));
    assert_eq!((dry.parts, dry.written), (digests.len(), 1));
    let single = objects().await;
    assert_eq!(single, digests.len() - 1);

    let done = database
        .repack_llm_request_parts(before, false, false)
        .await
        .unwrap();
    assert_eq!((done.parts, done.written), (single, 1));
    assert_eq!((done.kept, done.deleted), (1, 0));
    assert_eq!(objects().await, single + 1, "the old objects stay");

    let deleted = database
        .repack_llm_request_parts(before, false, true)
        .await
        .unwrap();
    assert_eq!((deleted.parts, deleted.deleted), (0, single));
    assert_eq!(objects().await, 1);
    let read = database
        .llm_request_parts(session.uuid(), &digests)
        .await
        .unwrap();
    assert_eq!(read.len(), single);
    for (digest, bytes) in read {
        assert_eq!(crate::storage::blob_store::content_sha256(&bytes), digest);
    }
}
