use super::*;
use crate::kernel_imports::DEFAULT_ORG_ID;
use crate::storage::runtime_identity::VerifiedRuntimeIdentity;
use crate::storage::{CreateActorConnectionRow, CreateUserRow};

async fn person(db: &StorageBackend, email: &str) -> (Uuid, ActorId) {
    let user = db
        .create_user(CreateUserRow {
            email: email.into(),
            name: "Dana".into(),
            avatar_url: None,
            roles: vec![],
            password_hash: None,
            email_verified: true,
            auth_provider: None,
            auth_provider_id: None,
            external_id: None,
        })
        .await
        .unwrap()
        .id;
    db.add_organization_member(DEFAULT_ORG_ID, user, "member")
        .await
        .unwrap();
    let actor = db.default_actor(DEFAULT_ORG_ID, user).await.unwrap().id;
    (user, actor)
}

async fn slack_actor(db: &StorageBackend, subject: &str) -> ActorId {
    db.resolve_runtime_identity(VerifiedRuntimeIdentity {
        org_id: DEFAULT_ORG_ID,
        provider: "slack".into(),
        realm: "T-LINK".into(),
        subject: subject.into(),
        name: "dana in Slack".into(),
        avatar_url: None,
        management_user_id: None,
    })
    .await
    .unwrap()
    .id
}

/// Start a Slack link and prove it with the code, as the DM would.
async fn proved(db: &StorageBackend, user: Uuid, me: ActorId, subject: &str, code: &str) -> Uuid {
    let hash = link_code_hash(code);
    let request = db
        .create_actor_link_request(DEFAULT_ORG_ID, user, me, "slack", Some(hash.clone()))
        .await
        .unwrap();
    let proof = db
        .prove_actor_link_request(
            DEFAULT_ORG_ID,
            LinkProofKey::Code(&hash),
            "slack",
            "T-LINK",
            subject,
            "dana",
        )
        .await
        .unwrap()
        .expect("the code proves the pending request");
    assert_eq!(proof.id, request.id);
    request.id
}

#[tokio::test]
async fn linking_moves_the_slack_actor_to_the_person_and_unlinking_starts_it_fresh() {
    let db = StorageBackend::test_database();
    let (user, me) = person(&db, "link-merge@example.com").await;
    let old = slack_actor(&db, "ULINKMERGE").await;
    db.upsert_actor_connection(CreateActorConnectionRow {
        actor_id: old,
        provider: "linear".into(),
        connection_type: "api_key".into(),
        provider_user_id: None,
        provider_username: None,
        access_token_encrypted: None,
        refresh_token_encrypted: None,
        scopes: None,
        expires_at: None,
        installation_id: None,
        provider_metadata: None,
    })
    .await
    .unwrap();

    let request = proved(&db, user, me, "ULINKMERGE", "AAAA-BBBB").await;
    let preview = db
        .actor_link_preview(DEFAULT_ORG_ID, "slack", "T-LINK", "ULINKMERGE")
        .await
        .unwrap();
    assert_eq!(preview.existing_actor_id, Some(old));
    assert_eq!(preview.connections, 1);

    let outcome = db
        .confirm_actor_link(DEFAULT_ORG_ID, user, request)
        .await
        .unwrap();
    let LinkOutcome::Linked {
        binding_id,
        merged_actor_id,
    } = outcome
    else {
        panic!("expected a link, got {outcome:?}");
    };
    assert_eq!(merged_actor_id, Some(old));
    // The Slack account now resolves to the person.
    assert_eq!(slack_actor(&db, "ULINKMERGE").await, me);
    // Connections never change owner: the person connects again.
    assert!(
        db.get_actor_connection(me, "linear")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        db.get_actor_connection(old, "linear")
            .await
            .unwrap()
            .is_some()
    );
    let archived = db.get_actor(DEFAULT_ORG_ID, old).await.unwrap().unwrap();
    assert_eq!(archived.status, "archived");
    let linked = db.list_actor_bindings(DEFAULT_ORG_ID, me).await.unwrap();
    assert!(
        linked
            .iter()
            .any(|b| b.id == binding_id && b.linked_at.is_some())
    );
    // A proof links once.
    assert_eq!(
        db.confirm_actor_link(DEFAULT_ORG_ID, user, request)
            .await
            .unwrap(),
        LinkOutcome::Refused(LinkRefusal::NotProved)
    );

    let fresh = db
        .unlink_actor_binding(DEFAULT_ORG_ID, me, binding_id)
        .await
        .unwrap()
        .expect("a linked binding unlinks");
    assert_ne!(fresh, me);
    assert_eq!(slack_actor(&db, "ULINKMERGE").await, fresh);
    // What it brought stays with the person.
    assert!(
        !db.list_actor_bindings(DEFAULT_ORG_ID, me)
            .await
            .unwrap()
            .iter()
            .any(|b| b.subject == "ULINKMERGE")
    );
    // The console default binding never unlinks.
    let own = db
        .list_actor_bindings(DEFAULT_ORG_ID, me)
        .await
        .unwrap()
        .into_iter()
        .find(|b| b.management_user_id.is_some())
        .unwrap();
    assert!(
        db.unlink_actor_binding(DEFAULT_ORG_ID, me, own.id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_new_account_links_without_a_merge_and_another_persons_cannot() {
    let db = StorageBackend::test_database();
    let (user, me) = person(&db, "link-new@example.com").await;
    let request = proved(&db, user, me, "ULINKNEW1", "CCCC-DDDD").await;
    assert!(matches!(
        db.confirm_actor_link(DEFAULT_ORG_ID, user, request)
            .await
            .unwrap(),
        LinkOutcome::Linked {
            merged_actor_id: None,
            ..
        }
    ));
    assert_eq!(slack_actor(&db, "ULINKNEW1").await, me);

    // Someone else cannot take it over: the account is now this person's.
    let (other, other_actor) = person(&db, "link-other@example.com").await;
    let steal = proved(&db, other, other_actor, "ULINKNEW1", "EEEE-FFFF").await;
    assert_eq!(
        db.confirm_actor_link(DEFAULT_ORG_ID, other, steal)
            .await
            .unwrap(),
        LinkOutcome::Refused(LinkRefusal::AnotherPerson)
    );
    // Nor can anyone confirm a request that is not theirs.
    assert_eq!(
        db.confirm_actor_link(DEFAULT_ORG_ID, user, steal)
            .await
            .unwrap(),
        LinkOutcome::Refused(LinkRefusal::NotFound)
    );
}

#[tokio::test]
async fn a_wrong_or_used_code_proves_nothing() {
    let db = StorageBackend::test_database();
    let (user, me) = person(&db, "link-code@example.com").await;
    let hash = link_code_hash("WXYZ-2345");
    db.create_actor_link_request(DEFAULT_ORG_ID, user, me, "slack", Some(hash.clone()))
        .await
        .unwrap();
    async fn prove(db: &StorageBackend, hash: Vec<u8>) -> Option<ActorLinkRequestRow> {
        db.prove_actor_link_request(
            DEFAULT_ORG_ID,
            LinkProofKey::Code(&hash),
            "slack",
            "T-LINK",
            "ULINKCODE",
            "dana",
        )
        .await
        .unwrap()
    }
    assert!(prove(&db, link_code_hash("WXYZ-2346")).await.is_none());
    assert!(prove(&db, link_code_hash("wxyz 2345")).await.is_some());
    assert!(prove(&db, hash).await.is_none(), "a code proves once");
}

#[tokio::test]
async fn linking_brings_what_the_person_set_up_with_an_agent() {
    let db = StorageBackend::test_database();
    let (user, me) = person(&db, "link-setup@example.com").await;
    let old = slack_actor(&db, "ULINKSETUP").await;
    let agent = db.create_test_agent(DEFAULT_ORG_ID, Uuid::now_v7()).await;
    let both = db.create_test_agent(DEFAULT_ORG_ID, Uuid::now_v7()).await;
    let pool = db.pool();
    for (agent, actor, text) in [
        (agent, old, "from Slack"),
        (both, old, "from Slack"),
        (both, me, "from the console"),
    ] {
        sqlx::query("INSERT INTO agent_personal_setups (org_id,agent_id,actor_id,instructions) VALUES ($1,$2,$3,$4)")
            .bind(DEFAULT_ORG_ID)
            .bind(agent)
            .bind(actor)
            .bind(text)
            .execute(pool)
            .await
            .unwrap();
    }
    let browser = Uuid::now_v7();
    sqlx::query("INSERT INTO personal_browsers (id,org_id,actor_id,name) VALUES ($1,$2,$3,'mac')")
        .bind(browser)
        .bind(DEFAULT_ORG_ID)
        .bind(old)
        .execute(pool)
        .await
        .unwrap();

    let notes = db.ensure_actor_memory(DEFAULT_ORG_ID, old).await.unwrap();

    let request = proved(&db, user, me, "ULINKSETUP", "GGGG-HHHH").await;
    db.confirm_actor_link(DEFAULT_ORG_ID, user, request)
        .await
        .unwrap();

    let mine: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT agent_id, instructions FROM agent_personal_setups WHERE actor_id=$1",
    )
    .bind(me)
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(mine.len(), 2, "{mine:?}");
    assert!(mine.contains(&(agent, "from Slack".into())), "{mine:?}");
    // A setup the person already has with an agent wins.
    assert!(
        mine.contains(&(both, "from the console".into())),
        "{mine:?}"
    );
    let owner: ActorId = sqlx::query_scalar("SELECT actor_id FROM personal_browsers WHERE id=$1")
        .bind(browser)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(owner, me);
    let kept = db
        .get_memory_by_scope_owner(DEFAULT_ORG_ID, "user", None, Some(user))
        .await
        .unwrap()
        .expect("the notes are the person's now");
    assert_eq!(kept.id, notes.id);
}
