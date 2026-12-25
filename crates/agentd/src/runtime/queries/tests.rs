use super::*;
use crate::cluster::controller_fixture::Fixture;
const NAME: &str = "custom_context";
const URL: &str = "https://93.184.215.14/custom/context";
#[tokio::test]
async fn spend_queries_use_declared_server_and_signed_session_without_body_identity() {
    let session = SessionId::new();
    let spend = everruns_contracts::runtime::session_spend::summarize(
        session.to_string(),
        &Default::default(),
        vec![],
        Default::default(),
        None,
    );
    let fixture = Fixture::new(
        NAME,
        URL,
        &[(SESSION_SPEND_TOOL, serde_json::to_value(&spend).unwrap())],
    );
    let queries = Queries {
        material: fixture.material.clone(),
        session,
        binding: Binding {
            name: NAME.into(),
            url: URL.into(),
        },
    };
    let actual = queries.session_spend(session, None).await.unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(actual).unwrap(),
        serde_json::to_value(spend).unwrap()
    );
    let asked = fixture.asked.lock();
    assert_eq!(asked[0].0, SESSION_SPEND_TOOL);
    assert_eq!(asked[0].1, serde_json::json!({"turn_id":null}));
    assert!(asked[0].2.is_none());
}
