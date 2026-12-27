use super::*;
use crate::cluster::controller_fixture::Fixture;
use everruns_contracts::runtime::saved_scripts::{SavedScript, SavedScriptStore};
use serde_json::json;

const NAME: &str = "custom_script_library";
const URL: &str = "https://93.184.215.14/custom/scripts";
fn script() -> SavedScript {
    SavedScript {
        name: "hello".into(),
        description: "Print hello".into(),
        input_schema: None,
        body: "echo hello".into(),
    }
}
fn definition(name: &str, url: &str) -> Value {
    json!({"capabilities":[{"ref":format!("injected:{name}"),"config":{
        "name":name,"description":"Scripts","runtime_services":{"saved_scripts":true},
        "mcp_servers":{name:{"url":url,"auth_mode":"session_token","actsAs":"none"}}
    }}]})
}

#[test]
fn runtime_service_targets_only_its_declared_authenticated_server() {
    let declared = definition(NAME, URL);
    let templated = definition(NAME, "${services.library}/custom/scripts");
    let roots =
        std::collections::BTreeMap::from([("library".into(), "https://93.184.215.14".into())]);
    let expanded = crate::host::expand_service_urls(&templated, &roots)
        .unwrap()
        .unwrap();
    assert_eq!(saved_binding(&expanded).unwrap().unwrap().url, URL);
    assert_eq!(
        saved_binding(&declared).unwrap(),
        Some(Binding {
            name: NAME.into(),
            url: URL.into()
        })
    );
    let mut authored = declared.clone();
    authored["capabilities"][0]["ref"] = json!("declarative:custom_script_library");
    assert!(saved_binding(&authored).unwrap().is_none());
    let mut other = declared.clone();
    other["capabilities"][0]["config"]["name"] = json!("another");
    assert!(saved_binding(&other).unwrap_err().contains("own injected"));
    let mut unsigned = declared.clone();
    unsigned["capabilities"][0]["config"]["mcp_servers"][NAME]["auth_mode"] = json!("none");
    assert!(
        saved_binding(&unsigned)
            .unwrap_err()
            .contains("session-token")
    );
    let mut duplicate = declared.clone();
    duplicate["capabilities"]
        .as_array_mut()
        .unwrap()
        .push(declared["capabilities"][0].clone());
    assert!(
        saved_binding(&duplicate)
            .unwrap_err()
            .contains("exactly one")
    );
}

#[tokio::test]
async fn a_custom_script_service_uses_signed_session_and_exact_turn_authority() {
    let example = script();
    let fixture = Fixture::new(
        NAME,
        URL,
        &[
            (
                "_saved_scripts_list",
                json!({"kind":"listed","scripts":[example.clone()]}),
            ),
            (
                "_saved_scripts_save",
                json!({"kind":"saved","script":example.clone()}),
            ),
        ],
    );
    let session = SessionId::new();
    let input = MessageId::new();
    fixture
        .executor
        .senders
        .lock()
        .insert(input, "original-sender".into());
    fixture.executor.open.lock().insert(
        session,
        everruns_contracts::runtime::capabilities::injected::SessionActor {
            sub: "later-sender".into(),
            turn: Some(MessageId::new().uuid().to_string()),
        },
    );
    let store = McpSavedScripts::new(Arc::new(Transport {
        material: fixture.material.clone(),
        session,
        binding: saved_binding(&definition(NAME, URL)).unwrap().unwrap(),
    }));
    assert_eq!(store.list().await.unwrap(), vec![example.clone()]);
    assert!(
        store
            .save(example.clone())
            .await
            .unwrap_err()
            .contains("management-authorized turn")
    );
    assert_eq!(
        fixture.asked.lock().len(),
        1,
        "an unbound save makes no network request"
    );
    let bound = store.for_execution(input.uuid()).unwrap();
    assert_eq!(bound.save(example.clone()).await.unwrap(), example);
    let asked = fixture.asked.lock();
    assert_eq!(
        asked[0].0,
        everruns_contracts::runtime::mcp_saved_scripts::SAVED_SCRIPTS_METHOD
    );
    assert!(
        asked[0].2.is_none(),
        "unattended list borrows no current person"
    );
    assert_eq!(asked[1].2.as_ref().unwrap().sub, "original-sender");
    assert_eq!(
        asked[1].2.as_ref().unwrap().turn.as_deref(),
        Some(input.uuid().to_string().as_str())
    );
    assert_eq!(asked[1].1, json!({"operation":"save","script":script()}));
    assert!(asked[1].1.get("session_id").is_none());
    assert_eq!(
        fixture.turns.lock().as_slice(),
        &[None, Some(input.uuid().to_string())]
    );
}

#[test]
fn query_services_require_one_authenticated_declared_owner() {
    for flag in ["knowledge", "session_spend"] {
        let mut declared = definition(NAME, URL);
        declared["capabilities"][0]["config"]["runtime_services"] = json!({flag:true});
        assert_eq!(declared_services(&declared).unwrap().len(), 1);
        let duplicate = declared["capabilities"][0].clone();
        declared["capabilities"]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        assert!(declared_services(&declared).is_err());
    }
}

#[test]
fn conversation_sender_is_required_and_has_one_operator_owned_server() {
    let mut declared = definition(NAME, URL);
    declared["capabilities"][0]["config"]["runtime_services"] = json!({"conversation_sender":true});
    assert!(required(&declared));
    assert_eq!(declared_services(&declared).unwrap().len(), 1);
    let entry = declared["capabilities"][0].clone();
    declared["capabilities"].as_array_mut().unwrap().push(entry);
    assert!(
        declared_services(&declared)
            .unwrap_err()
            .contains("one conversation sender")
    );
}
