//! Routing a coordinated channel's message to the coordinator or one of its
//! threads, with the same decision model the relevance check uses
//! (`channel_conversation`).
//!
//! Decisions:
//! - One Choice decision per message, asked only when the conversation has
//!   linked work. The options are the work threads by title, and the
//!   coordinator as "new or other work".
//! - Fail toward the coordinator: no decision model (deployment or org), a
//!   timeout, an error, or a low-confidence answer all route to the
//!   coordinator, which can forward with `message_thread`. Unlike the
//!   relevance check there is no agent-model fallback: a wrong guess costs a
//!   forward, not a missed message, so it is not worth a turn of the agent's
//!   model.

use everruns_contracts::runtime::channel_conversation::{ConversationRoute, RouteChoice};
use everruns_core::{DecisionAnswer, DecisionQuestion, DecisionRequest};

use super::*;

/// The option naming the coordinator.
const COORDINATOR_OPTION: &str = "coordinator";
/// Below this the router's pick is a guess, and the coordinator takes it.
const MIN_CONFIDENCE: f64 = 0.35;

const INSTRUCTIONS: &str = "A person wrote a new message in a chat conversation that an AI agent handles. The agent runs each piece of work in its own thread. Pick the thread this message continues: a follow-up, an answer to a question the thread asked, a correction or a status question about that work. Pick coordinator when the message starts new or different work, is small talk, addresses the agent in general, or does not clearly continue one thread.";

impl RelevanceChecker {
    /// Which session of a coordinated channel takes a message.
    pub async fn route_conversation(
        &self,
        org_id: i64,
        route: &ConversationRoute<'_>,
    ) -> RouteChoice {
        match self.ask_route(org_id, route).await {
            Ok(choice) => choice,
            Err(error) => {
                tracing::debug!(org_id, error = %error.with_causes(), "coordinated route: the coordinator takes the message");
                RouteChoice::Coordinator
            }
        }
    }

    async fn ask_route(
        &self,
        org_id: i64,
        route: &ConversationRoute<'_>,
    ) -> anyhow::Result<RouteChoice> {
        let (state, options) = route_question(route);
        let request = DecisionRequest::new(state)
            .ask(
                "route",
                DecisionQuestion::Choice {
                    instructions: INSTRUCTIONS.into(),
                    options,
                },
            )
            .with_metadata("source", "channel_route");
        let outcome = match self.source(org_id, None).await? {
            Source::Organization(binding) => {
                tokio::time::timeout(DECISION_TIMEOUT, self.ask_org(binding, None, request))
                    .await
                    .map_err(|_| anyhow::anyhow!("route decision timed out"))??
            }
            Source::Deployment => {
                tokio::time::timeout(DECISION_TIMEOUT, self.deployment.evaluate(request))
                    .await
                    .map_err(|_| anyhow::anyhow!("route decision timed out"))??
            }
            Source::Missing(reason) => anyhow::bail!("no decision model: {reason}"),
        };
        Ok(choice_of(route, outcome.answers.get("route")))
    }
}

/// The decision's state and options: one option per linked thread.
fn route_question(route: &ConversationRoute<'_>) -> (Value, Vec<(String, Option<String>)>) {
    let mut options = vec![(
        COORDINATOR_OPTION.to_string(),
        Some("New or other work, or the agent in general".to_string()),
    )];
    for (index, work) in route.record.work.iter().enumerate() {
        options.push((
            format!("thread_{}", index + 1),
            Some(
                work.title
                    .clone()
                    .unwrap_or_else(|| "Untitled thread".into()),
            ),
        ));
    }
    let recent: Vec<Value> = route
        .record
        .log
        .iter()
        .rev()
        .take(8)
        .rev()
        .map(|entry| {
            let to = entry.session_id.as_deref().and_then(|session| {
                route
                    .record
                    .work
                    .iter()
                    .position(|work| work.session_id == session)
                    .map(|index| format!("thread_{}", index + 1))
            });
            json!({
                "author": entry.author,
                "text": entry.text,
                "handled_by": to.unwrap_or_else(|| COORDINATOR_OPTION.to_string()),
            })
        })
        .collect();
    let owner = route.record.owner.as_deref().and_then(|owner| {
        route
            .record
            .work
            .iter()
            .position(|work| work.session_id == owner)
            .map(|index| format!("thread_{}", index + 1))
    });
    let state = json!({
        "message": {"author": route.author, "text": route.text},
        "recent_messages": recent,
        "last_thread_to_speak": owner,
    });
    (state, options)
}

fn choice_of(route: &ConversationRoute<'_>, answer: Option<&DecisionAnswer>) -> RouteChoice {
    let Some(DecisionAnswer::Choice {
        selected,
        confidence,
        ..
    }) = answer
    else {
        return RouteChoice::Coordinator;
    };
    if *confidence < MIN_CONFIDENCE {
        return RouteChoice::Coordinator;
    }
    selected
        .strip_prefix("thread_")
        .and_then(|n| n.parse::<usize>().ok())
        .and_then(|n| n.checked_sub(1))
        .and_then(|index| route.record.work.get(index))
        .map(|work| RouteChoice::Work(work.session_id.clone()))
        .unwrap_or(RouteChoice::Coordinator)
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_contracts::runtime::channel_conversation::ConversationRecord;

    fn record() -> ConversationRecord {
        let mut record = ConversationRecord::new("slack:conv:C1:1.2");
        record.append("Ann", "please fix CI", Some("coord"), None);
        record.link("t1", Some("Fix CI"), true);
        record.append("Ann", "thanks", Some("t1"), None);
        record.link("t2", Some("Weekly report"), false);
        record
    }

    fn route(record: &ConversationRecord) -> ConversationRoute<'_> {
        ConversationRoute {
            coordinator: "coord",
            record,
            text: "is CI green?",
            author: "Ann",
        }
    }

    fn answer(selected: &str, confidence: f64) -> DecisionAnswer {
        DecisionAnswer::Choice {
            selected: selected.into(),
            probabilities: Default::default(),
            confidence,
        }
    }

    #[test]
    fn options_name_each_thread_and_the_coordinator() {
        let record = record();
        let (state, options) = route_question(&route(&record));
        let names: Vec<&str> = options.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, vec!["coordinator", "thread_1", "thread_2"]);
        assert_eq!(options[2].1.as_deref(), Some("Fix CI"));
        assert_eq!(state["last_thread_to_speak"], "thread_2");
        assert_eq!(state["recent_messages"][0]["handled_by"], "coordinator");
        assert_eq!(state["recent_messages"][1]["handled_by"], "thread_2");
        assert!(
            !state.to_string().contains("\"t1\""),
            "session ids stay out of the decision"
        );
    }

    #[test]
    fn a_confident_pick_routes_to_that_thread() {
        let record = record();
        assert_eq!(
            choice_of(&route(&record), Some(&answer("thread_2", 0.9))),
            RouteChoice::Work("t1".into())
        );
    }

    #[test]
    fn unsure_unknown_or_missing_answers_go_to_the_coordinator() {
        let record = record();
        let route = route(&record);
        for answer in [
            Some(answer("thread_2", 0.1)),
            Some(answer("thread_9", 0.9)),
            Some(answer("thread_0", 0.9)),
            Some(answer("coordinator", 0.9)),
            Some(DecisionAnswer::Noul { probability: 1.0 }),
            None,
        ] {
            assert_eq!(
                choice_of(&route, answer.as_ref()),
                RouteChoice::Coordinator,
                "{answer:?}"
            );
        }
    }
}
