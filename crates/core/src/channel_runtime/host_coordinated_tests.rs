//! Coordinated channels: routing a conversation's messages between the
//! coordinator and its threads.

use super::*;
use everruns_contracts::runtime::channel_conversation::{
    COORDINATOR_INBOX_KEY, ConversationRecord, conversation_key,
};

fn context(f: &Fixture, index: usize) -> Value {
    f.port.state().sent[index]
        .1
        .metadata
        .as_ref()
        .unwrap()
        .get("conversation")
        .cloned()
        .unwrap_or(Value::Null)
}

async fn link(f: &Fixture, thread: &str, session: &str, title: &str) {
    let key = conversation_key("test", &DeliveryTarget::new("C1", thread));
    let mut record = f
        .store
        .conversation("support", &key)
        .await
        .unwrap()
        .unwrap_or_else(|| ConversationRecord::new(&key));
    record.link(session, Some(title), true);
    f.store.save_conversation("support", &record).await.unwrap();
}

#[tokio::test]
async fn every_thread_of_the_channel_reaches_one_coordinator() {
    let f = fixture(SessionBinding::Coordinated);
    f.host.handle("support", &message("one", "t1", "m1")).await;
    f.host.handle("support", &message("two", "t2", "m2")).await;
    let state = f.port.state();
    assert_eq!(state.created.len(), 1, "one coordinator for the channel");
    let sessions: Vec<&str> = state.sent.iter().map(|(s, _)| s.as_str()).collect();
    assert_eq!(sessions, vec!["session_1", "session_1"]);
    drop(state);
    assert_eq!(context(&f, 0)["role"], "coordinator");
    assert_eq!(context(&f, 1)["thread_ts"], "t2");
}

#[tokio::test]
async fn a_conversation_owned_by_a_thread_goes_to_that_thread_and_its_reply_to_the_conversation() {
    let f = fixture(SessionBinding::Coordinated);
    f.host
        .handle("support", &message("please fix CI", "t1", "m1"))
        .await;
    link(&f, "t1", "thread_9", "Fix CI").await;

    let response = f
        .host
        .handle("support", &message("is it green yet?", "t1", "m2"))
        .await;
    assert_eq!(response.body["session_id"], "thread_9");
    assert_eq!(response.body["coordinator_session_id"], "session_1");
    assert_eq!(f.port.state().sent[1].0, "thread_9");
    let routed = context(&f, 1);
    assert_eq!(routed["role"], "thread");
    assert_eq!(
        routed["missed"],
        json!([{"author": "u1", "text": "please fix CI"}]),
        "the thread hears what the coordinator was told before it took over"
    );

    f.port.reply("thread_9", "turn_2", "green now");
    eventually("the thread's reply in the conversation", || {
        f.driver.posts() == vec![("t1".into(), "green now".into())]
    })
    .await;
}

#[tokio::test]
async fn the_coordinator_learns_of_routed_messages_on_its_next_input_without_being_woken() {
    let f = fixture(SessionBinding::Coordinated);
    f.host
        .handle("support", &message("start", "t1", "m1"))
        .await;
    link(&f, "t1", "thread_9", "Fix CI").await;
    f.host
        .handle("support", &message("status?", "t1", "m2"))
        .await;
    assert_eq!(f.port.state().sent.len(), 2, "no turn for the coordinator");
    let inbox = f
        .store
        .conversation("support", COORDINATOR_INBOX_KEY)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(inbox.log.len(), 1);
    assert!(
        inbox.log[0].text.contains("Fix CI: status?"),
        "{:?}",
        inbox.log
    );

    f.host
        .handle("support", &message("new topic", "t2", "m3"))
        .await;
    let next = context(&f, 2);
    assert_eq!(f.port.state().sent[2].0, "session_1");
    assert_eq!(next["notices"].as_array().unwrap().len(), 1);
    let drained = f
        .store
        .conversation("support", COORDINATOR_INBOX_KEY)
        .await
        .unwrap()
        .unwrap();
    assert!(drained.log.is_empty(), "notices are delivered once");
}

#[tokio::test]
async fn unlinked_work_no_longer_takes_its_conversation() {
    let f = fixture(SessionBinding::Coordinated);
    f.host
        .handle("support", &message("start", "t1", "m1"))
        .await;
    link(&f, "t1", "thread_9", "Fix CI").await;
    let key = conversation_key("test", &DeliveryTarget::new("C1", "t1"));
    let mut record = f
        .store
        .conversation("support", &key)
        .await
        .unwrap()
        .unwrap();
    record.unlink("thread_9");
    f.store.save_conversation("support", &record).await.unwrap();
    let response = f
        .host
        .handle("support", &message("anyone?", "t1", "m2"))
        .await;
    assert_eq!(response.body["session_id"], "session_1");
    assert!(response.body.get("coordinator_session_id").is_none());
}

#[tokio::test]
async fn other_bindings_carry_no_conversation_context() {
    let f = fixture(SessionBinding::Conversation);
    f.host.handle("support", &message("one", "t1", "m1")).await;
    assert_eq!(context(&f, 0), Value::Null);
}
