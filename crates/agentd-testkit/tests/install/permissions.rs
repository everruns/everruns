//! A tool that needs a person's say pauses the turn; the answer, the grant it
//! leaves and taking it back all go through the public API.
use super::*;
use reqwest::Method;

/// What the paused turn of `session` asks for.
async fn asked(client: &Client, session: &str) -> Value {
    for _ in 0..120 {
        let path = format!("/v1/sessions/{session}/permission-requests");
        let (status, reply) = client.call(Method::GET, &path, None).await;
        if status == 200
            && let Some(first) = reply["data"].get(0)
        {
            return first.clone();
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    panic!("nothing was asked");
}

/// The events once `count` turns finished.
async fn until_turns(client: &Client, session: &str, count: usize) -> Vec<Value> {
    let mut seen = Vec::new();
    for _ in 0..120 {
        let path = format!("/v1/sessions/{session}/events");
        let (_, reply) = client.call(Method::GET, &path, None).await;
        let events = reply["data"]
            .as_array()
            .or(reply["events"].as_array())
            .or(reply.as_array())
            .cloned()
            .unwrap_or_default();
        let done = events
            .iter()
            .filter(|e| e["type"] == "turn.completed")
            .count();
        if done >= count {
            return events;
        }
        seen = events;
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let types: Vec<_> = seen.iter().map(|e| e["type"].as_str()).collect();
    panic!("turn {count} did not finish: {types:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_yes_for_the_chat_is_kept_and_can_be_taken_back() {
    let data = tempfile::tempdir().unwrap();
    let served = start(
        config(data.path(), true, Auth::open()),
        Arc::new(everruns_agentd_testkit::host()),
    )
    .await
    .unwrap();
    let client = Client::new(&served, None);
    for version in 2..=6 {
        client
            .ready(
                Method::POST,
                "/v1/shards/0/protocol/finalize",
                json!({ "version": version }),
            )
            .await;
    }
    // Calls `note` twice a turn, then answers.
    let mut agent = everruns_agentd_testkit::definition("gate").unwrap();
    agent["capabilities"] = json!([{
        "ref": "permissions",
        "config": { "permissions": { "tool.note": "ask" } }
    }]);
    client.ready(Method::PUT, "/v1/agents/gate", agent).await;
    let created = client
        .ready(
            Method::POST,
            "/v1/sessions",
            json!({ "agent_id": "gate", "labels": { "org": "permissions" } }),
        )
        .await;
    let session = created["id"].as_str().unwrap();
    let say = |text: &'static str| {
        let path = format!("/v1/sessions/{session}/messages");
        let client = &client;
        async move {
            client
                .ready(Method::POST, &path, json!({ "text": text }))
                .await
        }
    };
    let grants = format!("/v1/sessions/{session}/grants");

    say("change it").await;
    let request = asked(&client, session).await;
    assert_eq!(request["tool"], "note", "{request}");
    assert_eq!(request["request"]["permission"], "tool.note");
    let answer = |id: &Value| {
        format!(
            "/v1/sessions/{session}/permission-requests/{}/answer",
            id.as_str().unwrap()
        )
    };
    // Something the card did not offer is refused, and the turn stays paused.
    let (status, refused) = client
        .call(
            Method::POST,
            &answer(&request["id"]),
            Some(json!({ "decision": "allow", "permission": "github.pull_request.merge" })),
        )
        .await;
    assert!((400..500).contains(&status), "{status} {refused}");
    let (status, reply) = client
        .call(
            Method::POST,
            &answer(&request["id"]),
            Some(json!({ "decision": "allow", "scope": "chat" })),
        )
        .await;
    assert_eq!(status, 200, "{reply}");
    until_turns(&client, session, 1).await;

    // The next one runs without asking.
    say("again").await;
    until_turns(&client, session, 2).await;
    let (status, kept) = client.call(Method::GET, &grants, None).await;
    assert_eq!(status, 200, "{kept}");
    assert_eq!(kept["data"].as_array().unwrap().len(), 1, "{kept}");
    assert_eq!(kept["data"][0]["scope"], "chat");

    // Taken back, it asks again, and a no reaches the agent with its note.
    let id = kept["data"][0]["id"].as_str().unwrap().replace('/', "%2F");
    let one = format!("{grants}/{id}");
    assert_eq!(client.call(Method::DELETE, &one, None).await.0, 204);
    assert_eq!(client.call(Method::DELETE, &one, None).await.0, 404);
    say("once more").await;
    let request = asked(&client, session).await;
    let (status, reply) = client
        .call(
            Method::POST,
            &answer(&request["id"]),
            Some(json!({ "decision": "deny", "note": "not today" })),
        )
        .await;
    assert_eq!(status, 200, "{reply}");
    let events = until_turns(&client, session, 3).await;
    assert!(
        serde_json::to_string(&events)
            .unwrap()
            .contains("not today"),
        "the agent hears why"
    );
}
