//! An org's settings pushed to its data plane (`org_settings.rs`): each
//! setting an `org_setting` connection, each search account's key a sealed
//! secret, synced whole and only when something changed.

use everruns_contracts::dataplane::{
    EGRESS_SETTING, ORG_SETTING, TOOL_APPROVAL_SETTING, WEB_SEARCH_SETTING, web_search_key_secret,
};

use super::*;
use crate::domains::data_plane::org_settings;

async fn setting(cp: &ControlPlane, id: &str) -> Option<(i64, dp::Connection)> {
    let item = cp.db.dp_item(ORG, "connection", id).await.unwrap()?;
    let Some(dp::ConfigChange::Connection(connection)) = dp::ConfigChange::parse(&item.body?)
    else {
        panic!("{id} is a connection");
    };
    Some((item.revision, connection))
}

async fn key(cp: &ControlPlane, account: uuid::Uuid) -> Option<Vec<u8>> {
    crate::domains::data_plane::providers::sealed_key(cp, ORG, &web_search_key_secret(account))
        .await
        .unwrap()
}

#[tokio::test]
async fn an_orgs_settings_and_search_keys_travel_with_its_config() {
    let (cp, _, _) = control_plane().await;
    cp.db
        .set_org_egress_grants(ORG, Some(true), Some(false))
        .await
        .unwrap();
    cp.db
        .set_org_egress_allowlist_patterns(ORG, &["api.example.com".to_owned()])
        .await
        .unwrap();
    let encrypted = cp.encryption().unwrap().encrypt_string("bs-key-1").unwrap();
    let account = cp
        .db
        .create_organization_connection(crate::storage::CreateOrganizationConnectionRow {
            org_id: ORG,
            name: "Search".into(),
            provider: "brave_search".into(),
            access_token_encrypted: Some(encrypted),
            ..Default::default()
        })
        .await
        .unwrap()
        .id;
    // Not a search account: its key never travels.
    let sandbox = cp
        .db
        .create_organization_connection(crate::storage::CreateOrganizationConnectionRow {
            org_id: ORG,
            name: "Sandbox".into(),
            provider: "daytona".into(),
            access_token_encrypted: Some(cp.encryption().unwrap().encrypt_string("dtn").unwrap()),
            ..Default::default()
        })
        .await
        .unwrap()
        .id;

    org_settings::sync(&cp, ORG).await.unwrap();

    let (_, web_search) = setting(&cp, WEB_SEARCH_SETTING).await.expect("pushed");
    assert_eq!(web_search.kind, ORG_SETTING);
    assert_eq!(web_search.token_secret_id, "");
    assert_eq!(
        web_search.settings["accounts"][0]["id"],
        json!(account.to_string())
    );
    let (_, egress) = setting(&cp, EGRESS_SETTING).await.expect("pushed");
    assert_eq!(
        egress.settings,
        json!({ "patterns": ["api.example.com"], "open": false })
    );
    let (approval_revision, _) = setting(&cp, TOOL_APPROVAL_SETTING).await.expect("pushed");
    assert_eq!(key(&cp, account).await.as_deref(), Some(&b"bs-key-1"[..]));
    assert_eq!(key(&cp, sandbox).await, None);

    // Nothing changed: nothing is written again.
    org_settings::sync(&cp, ORG).await.unwrap();
    assert_eq!(
        setting(&cp, TOOL_APPROVAL_SETTING).await.unwrap().0,
        approval_revision
    );

    // A revoked grant pushes no patterns; a removed account loses its key.
    cp.db
        .set_org_egress_grants(ORG, Some(false), None)
        .await
        .unwrap();
    assert!(
        cp.db
            .delete_organization_connection(ORG, account)
            .await
            .unwrap()
    );
    org_settings::sync(&cp, ORG).await.unwrap();
    assert_eq!(
        setting(&cp, EGRESS_SETTING).await.unwrap().1.settings,
        json!({ "patterns": [], "open": false })
    );
    assert_eq!(key(&cp, account).await, None);
    assert_eq!(
        setting(&cp, WEB_SEARCH_SETTING).await.unwrap().1.settings["accounts"],
        json!([])
    );
}

#[tokio::test]
async fn a_v1_org_gets_no_settings() {
    let (cp, _, _) = control_plane().await;
    org_settings::sync(&cp, 3).await.unwrap();
    assert!(cp.db.dp_items_live(3).await.unwrap().is_empty());
}

/// Review fix: a settings change counts in the same transaction, so a sync
/// that failed after it is caught up by the dispatcher instead of leaving
/// the old policy (open egress) on the shards.
#[tokio::test]
async fn a_settings_change_is_owed_a_sync_until_one_covers_it() {
    let (cp, _, _) = control_plane().await;
    org_settings::sync(&cp, ORG).await.unwrap();
    assert!(cp.db.dp_orgs_settings_behind(64).await.unwrap().is_empty());

    // Open egress, and its sync "fails": nothing pushed, but it is owed.
    cp.db
        .set_org_egress_grants(ORG, None, Some(true))
        .await
        .unwrap();
    let behind = cp.db.dp_orgs_settings_behind(64).await.unwrap();
    assert_eq!(behind.iter().map(|b| b.0).collect::<Vec<_>>(), vec![ORG]);
    let (_, egress) = setting(&cp, EGRESS_SETTING).await.unwrap();
    assert_eq!(egress.settings["open"], json!(false), "not pushed yet");

    // The dispatcher's pass syncs it, then nothing is owed.
    assert_eq!(org_settings::sync_owed(&cp).await.unwrap(), 1);
    let (_, egress) = setting(&cp, EGRESS_SETTING).await.unwrap();
    assert_eq!(egress.settings["open"], json!(true));
    assert!(cp.db.dp_orgs_settings_behind(64).await.unwrap().is_empty());
    assert_eq!(org_settings::sync_owed(&cp).await.unwrap(), 0);

    // A change to one of the org's connections is owed a sync too.
    cp.db
        .create_organization_connection(crate::storage::CreateOrganizationConnectionRow {
            org_id: ORG,
            name: "Search".into(),
            provider: "brave_search".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(cp.db.dp_orgs_settings_behind(64).await.unwrap().len(), 1);
}

/// Review fix: two syncs of one org never overlap, so one that read the
/// tables before a revocation cannot publish after the revocation's own
/// sync. A sync waits for the one holding the org's lock, then reads the
/// tables as they are by then.
#[tokio::test]
async fn an_orgs_syncs_run_one_at_a_time_and_read_after_the_one_before() {
    let (cp, _, _) = control_plane().await;
    cp.db
        .set_org_egress_grants(ORG, None, Some(true))
        .await
        .unwrap();
    // Another server's sync holds the org.
    let held = cp
        .db
        .advisory_xact_lock_polling(
            "dp-org-settings-sync",
            &ORG.to_string(),
            std::time::Duration::from_secs(5),
        )
        .await
        .unwrap();
    let waiting = tokio::spawn({
        let cp = cp.clone();
        async move { org_settings::sync(&cp, ORG).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!waiting.is_finished(), "waits for the sync before it");
    // Revoked while it waits: it reads the tables after, not before.
    cp.db
        .set_org_egress_grants(ORG, None, Some(false))
        .await
        .unwrap();
    drop(held);
    waiting.await.unwrap().unwrap();
    assert_eq!(
        setting(&cp, EGRESS_SETTING).await.unwrap().1.settings["open"],
        json!(false)
    );
    assert!(cp.db.dp_orgs_settings_behind(64).await.unwrap().is_empty());
}

#[tokio::test]
async fn typed_runtime_policy_waits_for_negotiation_and_bootstraps_before_definitions() {
    let (cp, seen, _) = control_plane().await;
    org_settings::sync(&cp, ORG).await.unwrap();
    assert!(
        cp.db
            .dp_item(ORG, "policy", "runtime")
            .await
            .unwrap()
            .is_none()
    );
    // A fresh plane lookup after all voters finalize enables the typed producer.
    let mut capabilities = dp::LinkCapabilities::data_plane();
    capabilities
        .features
        .insert(dp::INJECTED_RUNTIME_SERVICES.into());
    seen.lock().capabilities = Some(capabilities);
    cp.db
        .set_org_egress_grants(ORG, None, Some(true))
        .await
        .unwrap();
    org_settings::ensure_runtime_policy(&cp, ORG).await.unwrap();
    let item = cp
        .db
        .dp_item(ORG, "policy", "runtime")
        .await
        .unwrap()
        .unwrap();
    let Some(dp::ConfigChange::RuntimePolicy(policy)) =
        dp::ConfigChange::parse(item.body.as_ref().unwrap())
    else {
        panic!("typed runtime policy")
    };
    assert!(policy.egress.open);
    assert!(seen.lock().updates.iter().any(|(_, update)| {
        update
            .changes
            .iter()
            .any(|change| change["kind"] == "RuntimePolicy")
    }));
    cp.db
        .set_org_egress_grants(ORG, None, Some(false))
        .await
        .unwrap();
    org_settings::ensure_runtime_policy(&cp, ORG).await.unwrap();
    let item = cp
        .db
        .dp_item(ORG, "policy", "runtime")
        .await
        .unwrap()
        .unwrap();
    let Some(dp::ConfigChange::RuntimePolicy(policy)) =
        dp::ConfigChange::parse(item.body.as_ref().unwrap())
    else {
        panic!("typed runtime policy")
    };
    assert!(!policy.egress.open);

    // Nothing changed since: an agent publish neither re-syncs the settings
    // nor pushes config again (the publish sweep runs this for every key).
    let pushes = seen.lock().updates.len();
    let revision = item.revision;
    for _ in 0..3 {
        org_settings::ensure_runtime_policy(&cp, ORG).await.unwrap();
    }
    assert_eq!(seen.lock().updates.len(), pushes);
    assert_eq!(
        cp.db
            .dp_item(ORG, "policy", "runtime")
            .await
            .unwrap()
            .unwrap()
            .revision,
        revision
    );
    // A settings change still reaches the policy on the next publish.
    cp.db
        .set_org_egress_grants(ORG, None, Some(true))
        .await
        .unwrap();
    org_settings::ensure_runtime_policy(&cp, ORG).await.unwrap();
    let dp::ConfigChange::RuntimePolicy(policy) = runtime_policy(&cp).await else {
        panic!("typed policy")
    };
    assert!(policy.egress.open);
    assert!(seen.lock().updates.len() > pushes);
}

async fn runtime_policy(cp: &ControlPlane) -> dp::ConfigChange {
    let item = cp
        .db
        .dp_item(ORG, "policy", "runtime")
        .await
        .unwrap()
        .unwrap();
    dp::ConfigChange::parse(item.body.as_ref().unwrap()).unwrap()
}

#[tokio::test]
async fn typed_policy_revocation_is_delivered_after_executor_readiness_disappears() {
    let (cp, seen, _) = control_plane().await;
    let mut capabilities = dp::LinkCapabilities::data_plane();
    capabilities
        .features
        .insert(dp::INJECTED_RUNTIME_SERVICES.into());
    seen.lock().capabilities = Some(capabilities);
    cp.db
        .set_org_egress_grants(ORG, None, Some(true))
        .await
        .unwrap();
    org_settings::ensure_runtime_policy(&cp, ORG).await.unwrap();
    let placement = cp.db.dp_org(ORG).await.unwrap().unwrap();
    assert_eq!(
        cp.db
            .dp_runtime_protocol_floor(&placement.data_plane_id)
            .await
            .unwrap(),
        5
    );
    let reads = seen.lock().capability_reads;
    let before = seen.lock().updates.len();
    // Even a refused capability endpoint cannot erase the established decode
    // floor or block delivery of a restrictive replacement policy.
    seen.lock().capabilities_refused = true;
    cp.db
        .set_org_egress_grants(ORG, None, Some(false))
        .await
        .unwrap();
    assert_eq!(org_settings::sync_owed(&cp).await.unwrap(), 1);
    let row = cp.db.dp_org(ORG).await.unwrap().unwrap();
    super::super::outbox::deliver(&cp, &row, cp.db.dp_epoch().await.unwrap())
        .await
        .unwrap();
    let dp::ConfigChange::RuntimePolicy(policy) = runtime_policy(&cp).await else {
        panic!("typed policy")
    };
    assert!(!policy.egress.open);
    assert!(cp.db.dp_orgs_settings_behind(64).await.unwrap().is_empty());
    assert_eq!(
        seen.lock().capability_reads,
        reads,
        "policy production/delivery use durable proof"
    );
    assert!(seen.lock().updates[before..].iter().any(|(_, update)| {
        update.changes.iter().any(|change| {
            matches!(dp::ConfigChange::parse(change),
            Some(dp::ConfigChange::RuntimePolicy(policy)) if !policy.egress.open)
        })
    }));
    // New declarations still require current executor capacity, despite floor5.
    assert!(
        crate::injected::attach_for_data_plane(&cp, ORG, &mut json!({"capabilities":[]}))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_trusted_prior_policy_converts_a_pre_floor_controller_without_reopening_egress() {
    let (cp, seen, _) = control_plane().await;
    let placement = cp.db.dp_org(ORG).await.unwrap().unwrap();
    assert_eq!(
        cp.db
            .dp_runtime_protocol_floor(&placement.data_plane_id)
            .await
            .unwrap(),
        0
    );
    // Seed the exact CP-owned row as an earlier negotiated producer did before
    // it recorded floors. A user org_setting connection is not this receipt.
    let mut prior = everruns_contracts::runtime::runtime_policy::RuntimePolicy::default();
    prior.egress.open = true;
    let body = dp::ConfigChange::RuntimePolicy(prior).to_value();
    cp.db
        .dp_put_item(ORG, "policy", "runtime", 1, Some(&body))
        .await
        .unwrap();
    seen.lock().capabilities = Some(dp::LinkCapabilities::data_plane());
    cp.db
        .set_org_egress_grants(ORG, None, Some(false))
        .await
        .unwrap();
    assert!(org_settings::sync(&cp, ORG).await.is_err());
    assert_eq!(
        cp.db
            .dp_runtime_protocol_floor(&placement.data_plane_id)
            .await
            .unwrap(),
        0
    );
    assert!(
        !cp.db.dp_orgs_settings_behind(64).await.unwrap().is_empty(),
        "an old policy is not destination proof; revocation stays owed"
    );
    let dp::ConfigChange::RuntimePolicy(policy) = runtime_policy(&cp).await else {
        panic!("typed policy")
    };
    assert!(
        policy.egress.open,
        "the rejected conversion did not falsely claim delivery"
    );
    let mut capabilities = dp::LinkCapabilities::data_plane();
    capabilities
        .features
        .insert(dp::INJECTED_RUNTIME_SERVICES.into());
    seen.lock().capabilities = Some(capabilities);
    org_settings::ensure_runtime_policy(&cp, ORG).await.unwrap();
    assert_eq!(
        cp.db
            .dp_runtime_protocol_floor(&placement.data_plane_id)
            .await
            .unwrap(),
        5
    );
    let dp::ConfigChange::RuntimePolicy(policy) = runtime_policy(&cp).await else {
        panic!("typed policy")
    };
    assert!(!policy.egress.open);
    assert!(cp.db.dp_orgs_settings_behind(64).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_runtime_shaped_user_setting_cannot_bootstrap_a_legacy_fleet() {
    let (cp, seen, _) = control_plane().await;
    seen.lock().capabilities = Some(dp::LinkCapabilities::data_plane());
    let fake = dp::ConfigChange::RuntimePolicy(Default::default()).to_value();
    put_connection(
        &cp.db,
        ORG,
        dp::Connection {
            connection_id: "runtime".into(),
            kind: ORG_SETTING.into(),
            settings: fake,
            token_secret_id: String::new(),
            refresh_owner: dp::RefreshOwner::ControlPlane,
        },
    )
    .await
    .unwrap();
    org_settings::sync(&cp, ORG).await.unwrap();
    assert!(
        cp.db
            .dp_item(ORG, "policy", "runtime")
            .await
            .unwrap()
            .is_none()
    );
    let placement = cp.db.dp_org(ORG).await.unwrap().unwrap();
    assert_eq!(
        cp.db
            .dp_runtime_protocol_floor(&placement.data_plane_id)
            .await
            .unwrap(),
        0
    );
    assert!(org_settings::ensure_runtime_policy(&cp, ORG).await.is_err());
    assert!(seen.lock().updates.iter().all(|(_, update)| {
        update
            .changes
            .iter()
            .all(|change| change.get("kind").and_then(Value::as_str) != Some("RuntimePolicy"))
    }));
}
