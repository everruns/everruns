use crate::domains::common::{CommandError, CommandErrorKind, Ctx, dispatch};
use crate::storage::StorageBackend;
use everruns_core::organization::OrgRole;
use everruns_core::{Caller, DEFAULT_ORG_ID};
use serde_json::{Value, json};
use std::sync::Arc;

const DEFAULT_ORG: &str = "org_00000000000000000000000000000001";

fn caller(role: OrgRole) -> Caller {
    Caller {
        org_id: DEFAULT_ORG_ID,
        org_public_id: DEFAULT_ORG.to_string(),
        user_id: Some(uuid::Uuid::now_v7()),
        role,
        is_platform_user: false,
        is_internal: false,
        read_only: false,
    }
}

fn ctx(db: &Arc<StorageBackend>, role: OrgRole) -> Ctx {
    Ctx::minimal_for_test(caller(role), db.clone(), None)
}

async fn run(ctx: &Ctx, name: &str, params: Value) -> Result<Value, CommandError> {
    dispatch(name, params, ctx)
        .await
        .map(|json| serde_json::from_str(&json).unwrap())
}

#[tokio::test]
async fn the_catalogue_is_empty_now_that_coding_is_built_in() {
    let db = Arc::new(StorageBackend::test_database());
    let examples = run(
        &ctx(&db, OrgRole::Member),
        "list_harness_examples",
        json!({}),
    )
    .await
    .expect("members list harness examples");
    assert_eq!(examples, json!([]));
    assert!(super::offered_harness_examples(true, &|_| true).is_empty());
}

#[tokio::test]
async fn an_unknown_example_is_not_found_and_creates_nothing() {
    let db = Arc::new(StorageBackend::test_database());
    let admin = ctx(&db, OrgRole::Admin);
    let before = db.count_harnesses_for_org(DEFAULT_ORG_ID).await.unwrap();

    for name in ["coding", "data-analyst", "no-such-example", "  "] {
        let error = run(&admin, "adopt_harness_example", json!({ "name": name }))
            .await
            .expect_err("unknown or empty example");
        assert!(
            matches!(
                error.kind,
                CommandErrorKind::NotFound(_) | CommandErrorKind::BadRequest(_)
            ),
            "{error:?}"
        );
    }
    assert_eq!(
        db.count_harnesses_for_org(DEFAULT_ORG_ID).await.unwrap(),
        before
    );
}

#[tokio::test]
async fn a_read_only_caller_cannot_adopt() {
    let db = Arc::new(StorageBackend::test_database());

    let mut read_only = caller(OrgRole::Admin);
    read_only.read_only = true;
    let read_only = Ctx::minimal_for_test(read_only, db.clone(), None);
    let error = run(
        &read_only,
        "adopt_harness_example",
        json!({ "name": "coding" }),
    )
    .await
    .expect_err("read-only token cannot adopt");
    assert!(
        matches!(error.kind, CommandErrorKind::Forbidden(_)),
        "{error:?}"
    );
}
