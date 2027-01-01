//! Notices against a real database and a mock of Slack: what is posted and
//! where, what stays quiet, how a notice closes, and who may press.

use chrono::{DateTime, Duration, Utc};
use everruns_core::DEFAULT_ORG_ID;
use everruns_core::channel::SessionBinding;
use serde_json::{Value, json};
use uuid::Uuid;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::channels::slack::events::tests_support::{mock_provider, provider_requests};
use crate::channels::slack::host_tests::{Slack, slack_config};
use crate::storage::{CreateEventRow, CreateSessionRow, StuckNoticeRow, TurnWatchChange};

const ROOM: &str = "C0ROOM";
const THREAD: &str = "1700000000.000100";

struct Run {
    slack: Slack,
    api: MockServer,
    root: SessionId,
    helper: SessionId,
}

impl Run {
    async fn new() -> Self {
        Self::with(slack_config(SessionBinding::Coordinated)).await
    }

    /// A coordinator bound to a Slack channel, asked by `U1` in a thread, and
    /// the helper it handed the work to.
    async fn with(config: SlackChannelConfig) -> Self {
        let mut slack = Slack::new(config).await;
        slack.state.frontend_url = "https://console.example".into();
        let api = mock_provider().await;
        Mock::given(path("/chat.postMessage"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"ok": true, "channel": ROOM, "ts": "1800000000.000200"})),
            )
            .mount(&api)
            .await;
        Mock::given(path("/chat.update"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
            .mount(&api)
            .await;
        let agent = slack.context.agent_id;
        let harness = Some(slack.context.harness_id);
        let session = async |title: &str, parent| {
            slack
                .db
                .create_session(CreateSessionRow {
                    org_id: DEFAULT_ORG_ID,
                    owner_principal_id: everruns_contracts::typed_id::PrincipalId::from_seed(1),
                    agent_id: agent,
                    harness_id: harness,
                    title: Some(title.into()),
                    parent_session_id: parent,
                    ..Default::default()
                })
                .await
                .unwrap()
                .id
        };
        let root = session("Coordinator", None).await;
        let helper = session("Update styk <!channel>", Some(root)).await;
        let channel = slack.channel.internal_id;
        slack
            .db
            .bind_channel_session(channel, &format!("slack:channel:{ROOM}"), root.uuid())
            .await
            .unwrap();
        let run = Self {
            slack,
            api,
            root,
            helper,
        };
        run.asked("message_1").await;
        run.event(
            run.root,
            "turn.started",
            json!({"input_message_id": "message_1"}),
            ago(60),
        )
        .await;
        run
    }

    async fn asked(&self, message: &str) {
        self.target(self.root, message).await;
    }

    async fn target(&self, session: SessionId, message: &str) {
        self.slack
            .db
            .record_channel_input_target(
                session.uuid(),
                message,
                self.slack.channel.internal_id,
                None,
                THREAD,
                &json!({"channel_id": ROOM, "thread_ref": THREAD,
                        "extra": {"slack_recipient_user_id": "U1"}}),
            )
            .await
            .unwrap();
    }

    async fn event(&self, session: SessionId, kind: &str, data: Value, at: DateTime<Utc>) -> i32 {
        self.slack
            .db
            .create_event(CreateEventRow {
                session_id: session,
                event_type: kind.into(),
                ts: at,
                context: json!({}),
                data,
                metadata: None,
                tags: None,
            })
            .await
            .unwrap()
            .sequence
    }

    async fn watch(
        &self,
        session: SessionId,
        state: &str,
        sequence: i32,
        at: DateTime<Utc>,
        error: Option<Value>,
    ) {
        self.slack
            .db
            .watch_turn(&TurnWatchChange {
                session_id: session.uuid(),
                turn_id: Some("turn_1".into()),
                input_message_id: Some("message_h".into()),
                state,
                sequence,
                at,
                error,
                check_at: Some(at),
            })
            .await
            .unwrap();
    }

    /// The helper asks to merge.
    async fn asks(&self) {
        let sequence = self
            .event(
                self.helper,
                "tool.call_requested",
                json!({"tool_calls": [{"id": "tool_approval_1", "name": "approve_tool_call",
                       "arguments": approval("CI is green <!here>")}]}),
                Utc::now(),
            )
            .await;
        self.watch(self.helper, "waiting", sequence, Utc::now(), None)
            .await;
    }

    async fn stops(&self, session: SessionId, code: &str) {
        let started = ago(20);
        let sequence = self
            .event(session, "turn.started", json!({}), started)
            .await;
        self.watch(session, "running", sequence, started, None)
            .await;
        let at = ago(8);
        let sequence = self.event(session, "turn.failed", json!({}), at).await;
        let error = json!({"code": code, "fields": {"provider": "openrouter"}});
        self.watch(session, "stopped", sequence, at, Some(error))
            .await;
    }

    /// The helper runs since `started` minutes ago; its last step began
    /// `step` minutes ago.
    async fn works(&self, started: i64, step: i64) {
        sqlx::query("UPDATE sessions SET status = 'active' WHERE id = $1")
            .bind(self.helper.uuid())
            .execute(self.slack.db.pool())
            .await
            .unwrap();
        let started = ago(started);
        let first = self
            .event(self.helper, "turn.started", json!({}), started)
            .await;
        self.watch(self.helper, "running", first, started, None)
            .await;
        let shell = json!({"tool_call": {"id": "c", "name": "shell", "arguments": {}},
                           "display_name": "Shell command"});
        self.event(self.helper, "tool.started", shell, ago(step))
            .await;
    }

    async fn sweep(&self) {
        super::sweep::sweep(&self.slack.state, &self.api.uri())
            .await
            .unwrap();
    }

    /// Look at every notice again now.
    async fn sweep_again(&self) {
        for table in ["stuck_agent_notices", "session_turn_watch"] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE {table} SET check_at = now() - interval '1 second' WHERE check_at IS NOT NULL"
            )))
            .execute(self.slack.db.pool())
            .await
            .unwrap();
        }
        self.sweep().await;
    }

    async fn sent(&self) -> Vec<(String, Value)> {
        provider_requests(&self.api)
            .await
            .iter()
            .map(|request| (request.url.path().to_string(), request.body_json().unwrap()))
            .collect()
    }

    async fn notice(&self) -> StuckNoticeRow {
        let id: Uuid = sqlx::query_scalar("SELECT id FROM stuck_agent_notices")
            .fetch_one(self.slack.db.pool())
            .await
            .unwrap();
        self.slack
            .db
            .stuck_notice(DEFAULT_ORG_ID, id)
            .await
            .unwrap()
            .unwrap()
    }

    /// Link the Slack user `subject` to an Everruns member with `role`.
    async fn link(&self, subject: &str, role: &str) -> Uuid {
        let db = &self.slack.db;
        let user = db.create_test_user(Uuid::now_v7()).await;
        sqlx::query("INSERT INTO organization_members (org_id, user_id, role) VALUES (1, $1, $2) ON CONFLICT (org_id, user_id) DO UPDATE SET role = $2")
            .bind(user)
            .bind(role)
            .execute(db.pool())
            .await
            .unwrap();
        let actor: Uuid = sqlx::query_scalar(
            "INSERT INTO actors (id, org_id, name, usage) VALUES ($1, 1, 'Ann', 'end_user') RETURNING id",
        )
        .bind(Uuid::now_v7())
        .fetch_one(db.pool())
        .await
        .unwrap();
        for (provider, realm, subject, user) in [
            ("slack", "T1", subject.to_string(), None),
            ("everruns", "1", user.to_string(), Some(user)),
        ] {
            sqlx::query("INSERT INTO actor_bindings (org_id, actor_id, provider, realm, subject, management_user_id) VALUES (1, $1, $2, $3, $4, $5)")
                .bind(actor)
                .bind(provider)
                .bind(realm)
                .bind(subject)
                .bind(user)
                .execute(db.pool())
                .await
                .unwrap();
        }
        user
    }

    async fn press(&self, value: &str, clicker: &str) -> Result<Option<Value>, String> {
        let channel = self.slack.channel.internal_id;
        handle(&self.slack.state, 1, channel, Some(ROOM), value, clicker).await
    }

    /// The turn a click started runs as the agent. As the person who clicked
    /// it would lose the agent's own connections.
    async fn works_as_itself(&self, session: SessionId) {
        let who: (Option<Uuid>, Option<Uuid>, Option<Uuid>) = sqlx::query_as(
            "SELECT actor_id, management_user_id, responder_agent_id FROM runtime_invocations \
             WHERE session_id = $1 ORDER BY input_message_id DESC LIMIT 1",
        )
        .bind(session.uuid())
        .fetch_one(self.slack.db.pool())
        .await
        .unwrap();
        assert_eq!((who.0, who.1), (None, None));
        assert!(who.2.is_some());
    }

    async fn messages(&self, session: SessionId) -> Vec<String> {
        crate::domains::sessions::events::list(
            &self.slack.db,
            session,
            None,
            None,
            &["input.message".to_string()],
            &[],
            None,
            None,
        )
        .await
        .unwrap()
        .iter()
        .map(|event| event.data.to_string())
        .collect()
    }
}

fn ago(minutes: i64) -> DateTime<Utc> {
    Utc::now() - Duration::minutes(minutes)
}

fn approval(reason: &str) -> Value {
    json!({"code": "tool_approval_required", "error": "Waiting", "tool_call_id": "1",
    "tool": "merge_github_branch", "arguments": {}, "fingerprint": "sha256:ab",
    "risk": "open_world", "mode": "normal", "asked_at": Utc::now().to_rfc3339(),
    "expires_at": (Utc::now() + Duration::hours(1)).to_rfc3339(),
    "permission": {
        "permission": "github.merge", "title": "Merge to main",
        "target": {"type": "github_repository", "id": "everruns/styk"},
        "reason": reason,
        "details": [{"type": "fields", "fields": [{"label": "Change", "value": "Updates 2 packages"}]}],
        "options": [{"permission": "github.merge", "title": "Merge to main",
                     "includes": ["github.merge"], "scopes": ["once", "chat"]}]
    }})
}

fn buttons(message: &Value) -> Vec<(String, Option<String>)> {
    message["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|block| block["type"] == "actions")
        .flat_map(|block| block["elements"].as_array().unwrap())
        .map(|button| {
            (
                button["text"]["text"].as_str().unwrap().to_string(),
                button["value"].as_str().map(str::to_string),
            )
        })
        .collect()
}

fn labels(message: &Value) -> Vec<String> {
    buttons(message)
        .into_iter()
        .map(|(label, _)| label)
        .collect()
}

fn value_of(message: &Value, label: &str) -> String {
    buttons(message)
        .into_iter()
        .find(|(have, _)| have == label)
        .and_then(|(_, value)| value)
        .unwrap()
}

#[tokio::test]
async fn a_helpers_permission_request_is_posted_once_where_the_work_was_asked_for() {
    let run = Run::new().await;
    run.asks().await;
    run.sweep().await;
    run.sweep_again().await;
    let sent = run.sent().await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    let (method, message) = &sent[0];
    assert_eq!(method, "/chat.postMessage");
    assert_eq!(message["channel"], ROOM);
    assert_eq!(message["thread_ts"], THREAD);
    let headline = message["blocks"][0]["text"]["text"].as_str().unwrap();
    assert!(headline.starts_with("<@U1> *"), "{headline}");
    assert!(headline.contains("is waiting for you.\n*Merge to main on everruns/styk*"));
    let all = message.to_string();
    assert!(all.contains("Updates 2 packages"));
    assert!(all.contains(&format!(
        "https://console.example/sessions/{}/chat|",
        run.helper
    )));
    // What agents write cannot call the channel.
    assert!(!all.contains("<!"), "{all}");
    assert_eq!(
        labels(message),
        ["Allow once", "Allow in this chat", "Don't allow", "Open"]
    );
}

#[tokio::test]
async fn an_answer_given_elsewhere_closes_the_message() {
    let run = Run::new().await;
    run.asks().await;
    run.sweep().await;
    run.event(
        run.helper,
        "tool.completed",
        json!({"tool_call_id": "tool_approval_1", "tool_name": "approve_tool_call", "success": true}),
        Utc::now(),
    )
    .await;
    run.sweep_again().await;
    run.sweep_again().await;
    let sent = run.sent().await;
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[1].0, "/chat.update");
    assert_eq!(sent[1].1["ts"], "1800000000.000200");
    assert!(sent[1].1.to_string().contains("Answered in Everruns."));
    assert!(buttons(&sent[1].1).is_empty());
    let watch = run.slack.db.turn_watch(run.helper.uuid()).await.unwrap();
    assert_eq!(watch.unwrap().state, "running");
}

#[tokio::test]
async fn allowing_in_slack_answers_the_helper() {
    let run = Run::new().await;
    run.asks().await;
    sqlx::query("UPDATE sessions SET status = 'waiting_for_tool_results' WHERE id = $1")
        .bind(run.helper.uuid())
        .execute(run.slack.db.pool())
        .await
        .unwrap();
    run.sweep().await;
    let message = run.sent().await.remove(0).1;
    let allow = value_of(&message, "Allow once");

    let refused = run.press(&allow, "U9").await.unwrap_err();
    assert!(refused.contains("link your Slack account"), "{refused}");
    assert_eq!(run.notice().await.state, "open");

    run.link("U1", "admin").await;
    let update = run.press(&allow, "U1").await.unwrap().unwrap();
    assert!(update.to_string().contains("Allowed once by <@U1>"));
    assert_eq!(update["channel"], ROOM);
    assert_eq!(run.notice().await.state, "resolved");
    assert_eq!(
        run.press(&allow, "U1").await.unwrap_err(),
        "This is already taken care of."
    );
    assert!(
        crate::domains::sessions::run_requests::open_request(&run.slack.db, run.helper)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_press_from_another_channel_or_org_does_nothing() {
    let run = Run::new().await;
    run.asks().await;
    run.sweep().await;
    run.link("U1", "admin").await;
    let allow = value_of(&run.sent().await[0].1, "Allow once");
    let state = &run.slack.state;
    let channel = run.slack.channel.internal_id;
    for (org, channel, room) in [
        (2, channel, ROOM),
        (1, Uuid::now_v7(), ROOM),
        (1, channel, "C0OTHER"),
    ] {
        let done = handle(state, org, channel, Some(room), &allow, "U1").await;
        assert_eq!(done, Ok(None));
    }
    assert_eq!(run.notice().await.state, "open");
}

#[tokio::test]
async fn a_stop_is_posted_and_continue_asks_the_agent_that_gave_out_the_work() {
    let run = Run::new().await;
    run.stops(run.helper, "provider_quota_exhausted").await;
    run.sweep().await;
    run.sweep_again().await;
    let sent = run.sent().await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    let message = &sent[0].1;
    let all = message.to_string();
    assert!(
        all.contains("stopped: OpenRouter is out of credits."),
        "{all}"
    );
    assert!(all.contains("After 12 minutes. The work so far is saved."));
    assert!(all.contains("Add credits at OpenRouter, then press Continue"));
    assert_eq!(labels(message), ["Continue", "Open"]);

    let go = value_of(message, "Continue");
    assert!(run.press(&go, "U1").await.is_err(), "nobody is linked yet");
    assert_eq!(run.notice().await.state, "open");
    run.link("U1", "member").await;
    let update = run.press(&go, "U1").await.unwrap().unwrap();
    assert!(update.to_string().contains("Continued by <@U1>."));
    let told = run.messages(run.root).await;
    assert!(told.last().unwrap().contains(&run.helper.to_string()));
    assert!(run.messages(run.helper).await.is_empty());
    run.works_as_itself(run.root).await;
}

#[tokio::test]
async fn a_stop_somebody_handles_stays_quiet() {
    let run = Run::new().await;
    // The agent decides about ordinary failures itself.
    run.stops(run.helper, "tool_failed").await;
    run.sweep().await;
    assert!(run.sent().await.is_empty());

    // It already told the person.
    let run = Run::new().await;
    run.stops(run.helper, "budget_exhausted").await;
    run.event(
        run.root,
        "tool.completed",
        json!({"tool_call_id": "c", "tool_name": "send_message", "success": true}),
        Utc::now(),
    )
    .await;
    run.sweep().await;
    assert!(run.sent().await.is_empty());

    // The Slack channel delivers this turn and shows its failure.
    let run = Run::new().await;
    run.target(run.root, "message_h").await;
    run.stops(run.root, "budget_exhausted").await;
    run.sweep().await;
    assert!(run.sent().await.is_empty());
}

#[tokio::test]
async fn an_agent_and_its_helper_that_stop_on_the_same_thing_get_one_message() {
    let run = Run::new().await;
    run.stops(run.helper, "provider_quota_exhausted").await;
    run.sweep().await;
    // The turn that heard of it stopped too; no person had written.
    run.stops(run.root, "provider_quota_exhausted").await;
    run.sweep().await;
    assert_eq!(run.sent().await.len(), 1);
}

#[tokio::test]
async fn a_silent_run_is_posted_without_calling_anybody_and_closes_when_it_moves() {
    let run = Run::new().await;
    run.works(50, 20).await;
    run.sweep_again().await;
    assert!(run.sent().await.is_empty(), "20 minutes are not silence");

    let run = Run::new().await;
    run.works(50, 31).await;
    run.sweep_again().await;
    run.sweep_again().await;
    let sent = run.sent().await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    let all = sent[0].1.to_string();
    assert!(all.contains("has done nothing for 31 minutes."), "{all}");
    assert!(all.contains("Shell command, started <!date^"), "{all}");
    assert!(!all.contains("<@"), "{all}");
    assert_eq!(labels(&sent[0].1), ["Stop and try again", "Open"]);

    run.event(run.helper, "tool.completed", json!({}), Utc::now())
        .await;
    run.sweep_again().await;
    let sent = run.sent().await;
    assert_eq!(sent.len(), 2);
    assert!(sent[1].1.to_string().contains("is working again."));
}

#[tokio::test]
async fn stop_and_try_again_starts_the_silent_run_again() {
    let run = Run::new().await;
    run.works(50, 31).await;
    run.sweep_again().await;
    let again = value_of(&run.sent().await[0].1, "Stop and try again");
    run.link("U1", "member").await;
    let update = run.press(&again, "U1").await.unwrap().unwrap();
    assert!(
        update
            .to_string()
            .contains("Stopped and started again by <@U1>.")
    );
    let told = run.messages(run.helper).await;
    assert!(
        told.last()
            .unwrap()
            .contains("Nothing happened for a long time")
    );
    run.works_as_itself(run.helper).await;
}

#[tokio::test]
async fn trying_again_is_told_after_the_stop_is_written() {
    let run = Run::new().await;
    run.works(50, 31).await;
    run.sweep_again().await;
    let again = value_of(&run.sent().await[0].1, "Stop and try again");
    run.link("U1", "member").await;
    // The worker that held the run writes its end after the cancel returned.
    sqlx::query("UPDATE sessions SET status = 'idle' WHERE id = $1")
        .bind(run.helper.uuid())
        .execute(run.slack.db.pool())
        .await
        .unwrap();
    let worker = async {
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        let note = everruns_core::RuntimeMessage::user("User requested to cancel the work.");
        run.event(
            run.helper,
            "input.message",
            json!({"message": note}),
            Utc::now(),
        )
        .await;
        run.event(run.helper, "session.idled", json!({}), Utc::now())
            .await;
    };
    let (pressed, ()) = tokio::join!(run.press(&again, "U1"), worker);
    pressed.unwrap().unwrap();
    let told = run.messages(run.helper).await;
    assert!(told[0].contains("User requested to cancel"), "{told:?}");
    assert!(
        told[1].contains("The work itself is not cancelled"),
        "{told:?}"
    );
}

#[tokio::test]
async fn a_run_waiting_for_its_helper_is_not_silent() {
    let run = Run::new().await;
    sqlx::query("UPDATE sessions SET status = 'active'")
        .execute(run.slack.db.pool())
        .await
        .unwrap();
    run.watch(run.root, "running", 1, ago(60), None).await;
    run.event(run.helper, "turn.started", json!({}), ago(5))
        .await;
    run.watch(run.helper, "running", 1, ago(5), None).await;
    run.sweep_again().await;
    assert!(run.sent().await.is_empty());
}

#[tokio::test]
async fn a_channel_can_turn_notices_off_and_a_private_one_shows_no_details() {
    let mut config = slack_config(SessionBinding::Coordinated);
    config.stuck_agent_notices = false;
    let run = Run::with(config).await;
    run.asks().await;
    run.sweep().await;
    assert!(run.sent().await.is_empty());

    let mut config = slack_config(SessionBinding::Coordinated);
    config.private_approvals = true;
    let run = Run::with(config).await;
    run.asks().await;
    run.sweep().await;
    let sent = run.sent().await;
    let all = sent[0].1.to_string();
    assert!(
        !all.contains("Merge to main") && !all.contains("Updates 2"),
        "{all}"
    );
    assert_eq!(labels(&sent[0].1), ["Open"]);
}

#[tokio::test]
async fn a_message_slack_may_have_posted_is_never_sent_twice() {
    let run = Run::new().await;
    run.api.reset().await;
    Mock::given(path("/auth.test"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"ok": true, "team_id": "T1", "user_id": "UBOT"})),
        )
        .mount(&run.api)
        .await;
    Mock::given(path("/chat.postMessage"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&run.api)
        .await;
    run.asks().await;
    run.sweep().await;
    let tried = run.sent().await.len();
    run.sweep_again().await;
    assert_eq!(run.sent().await.len(), tried);
    assert_eq!(run.notice().await.state, "failed");
}

#[tokio::test]
async fn a_run_without_a_slack_conversation_is_not_posted() {
    let run = Run::new().await;
    sqlx::query("DELETE FROM channel_bindings")
        .execute(run.slack.db.pool())
        .await
        .unwrap();
    run.asks().await;
    run.sweep().await;
    assert!(run.sent().await.is_empty());
}
