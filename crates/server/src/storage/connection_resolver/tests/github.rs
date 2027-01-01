// GitHub tokens for one declared use (knowledge/integrations/github-model.md,
// D4): the identity comes only from `acts_as`, and the token is minted down to
// the repositories and permissions the use asked for.

use super::*;
use everruns_contracts::runtime::GitHubAccess;
use wiremock::matchers::{body_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const AGENT_INSTALLATION: i64 = 4242;
/// A shared Everruns App installation, as an org link or an agent's choice.
const SHARED_INSTALLATION: i64 = 777;

fn test_key() -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/test-server-key.pem",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

/// The agent has its own App installed; the person has their own GitHub token
/// (D1), which holds no installation.
async fn github_setup(owner_kind: &str) -> (McpFixture, MockServer) {
    let fixture = mcp_setup(owner_kind, false, false).await;
    let github = MockServer::start().await;
    let scoped = serde_json::json!({
        "repositories": ["app"],
        "permissions": {"pull_requests": "read"},
    });
    for (installation, token) in [
        (AGENT_INSTALLATION, "ghs_agent"),
        (SHARED_INSTALLATION, "ghs_shared"),
    ] {
        Mock::given(method("POST"))
            .and(path(format!(
                "/app/installations/{installation}/access_tokens"
            )))
            .and(body_json(&scoped))
            .respond_with(
                ResponseTemplate::new(201).set_body_json(serde_json::json!({ "token": token })),
            )
            .mount(&github)
            .await;
    }
    fixture
        .db
        .create_github_app(crate::storage::CreateGitHubAppRow {
            id: Uuid::now_v7(),
            org_id: DEFAULT_ORG_ID,
            actor_id: fixture.identity_id,
            app_id: 99,
            slug: "pr-bot".to_string(),
            name: "pr-bot".to_string(),
            html_url: "https://github.com/apps/pr-bot".to_string(),
            owner_login: None,
            client_id: None,
            client_secret_encrypted: None,
            private_key_encrypted: fixture.encryption.encrypt_string(&test_key()).unwrap(),
            webhook_secret_encrypted: None,
            created_by_user_id: None,
        })
        .await
        .unwrap();
    for (owner, connection_type, installation, token) in [
        (
            fixture.identity_id,
            "github_app",
            Some(AGENT_INSTALLATION),
            None,
        ),
        (
            ActorId::from_uuid(fixture.user_id),
            "oauth",
            None,
            Some(fixture.encryption.encrypt_string("gho_person").unwrap()),
        ),
    ] {
        fixture
            .db
            .upsert_actor_connection(CreateActorConnectionRow {
                actor_id: owner,
                provider: "github".to_string(),
                connection_type: connection_type.to_string(),
                provider_user_id: None,
                provider_username: Some("acme".to_string()),
                access_token_encrypted: token,
                refresh_token_encrypted: None,
                scopes: None,
                expires_at: None,
                installation_id: installation,
                provider_metadata: None,
            })
            .await
            .unwrap();
    }
    (fixture, github)
}

fn github_resolver(fixture: &McpFixture, github: &MockServer) -> DbConnectionResolver {
    let shared = GitHubAppTokenMinter::new("5".to_string(), test_key()).with_user_client(
        crate::github_user_token::GitHubUserClient::new(Some("Iv1.test"), Some("secret")),
    );
    DbConnectionResolver::with_oauth_refresh(
        fixture.db.clone(),
        fixture.encryption.clone(),
        Some(shared),
        Arc::new(FakeRefreshExchange {
            calls: AtomicUsize::new(0),
            delay: StdDuration::ZERO,
            result: FakeRefreshResult::Success,
        }),
    )
    .with_github_apps_api(crate::github_apps::GitHubAppApi::new(
        crate::github_apps::GitHubEndpoints {
            api_url: github.uri(),
            web_url: github.uri(),
        },
    ))
    .bound_to_input_message(INPUT_MESSAGE)
}

fn access(acts_as: McpServerActsAs) -> GitHubAccess {
    GitHubAccess::new(acts_as, &[("pull_requests", "read")]).for_repository("acme/app")
}

async fn resolve(
    fixture: &McpFixture,
    github: &MockServer,
    acts_as: McpServerActsAs,
) -> Option<(String, McpServerActsAs)> {
    github_resolver(fixture, github)
        .get_github_token(fixture.session_id, &access(acts_as))
        .await
        .unwrap()
        .map(|credential| (credential.token, credential.acted_as))
}

/// THREAT[TM-GITHUB-006]: a person's turn does not make the agent use the
/// person's connection, and the reverse; each token is narrowed.
#[tokio::test]
async fn each_identity_answers_only_for_itself_with_a_narrowed_token() {
    let (fixture, github) = github_setup(ATTENDED).await;
    assert_eq!(
        resolve(&fixture, &github, McpServerActsAs::Service).await,
        Some(("ghs_agent".to_string(), McpServerActsAs::Service))
    );
    assert_eq!(
        resolve(&fixture, &github, McpServerActsAs::User).await,
        Some(("gho_person".to_string(), McpServerActsAs::User))
    );
    assert_eq!(
        resolve(&fixture, &github, McpServerActsAs::UserOrService).await,
        Some(("gho_person".to_string(), McpServerActsAs::User))
    );
    assert_eq!(
        resolve(&fixture, &github, McpServerActsAs::None).await,
        None
    );
}

/// Expire the person's token and give it a refresh token.
async fn expire_person_token(fixture: &McpFixture) {
    let person = ActorId::from_uuid(fixture.user_id);
    let row = fixture
        .db
        .get_actor_connection(person, "github")
        .await
        .unwrap()
        .unwrap();
    fixture
        .db
        .upsert_actor_connection(CreateActorConnectionRow {
            actor_id: person,
            provider: row.provider,
            connection_type: row.connection_type,
            provider_user_id: row.provider_user_id,
            provider_username: row.provider_username,
            access_token_encrypted: row.access_token_encrypted,
            refresh_token_encrypted: Some(fixture.encryption.encrypt_string("ghr_old").unwrap()),
            scopes: None,
            expires_at: Some(Utc::now() - chrono::Duration::minutes(1)),
            installation_id: None,
            provider_metadata: None,
        })
        .await
        .unwrap();
}

/// THREAT[TM-GITHUB-008]: an expired person token is refreshed through the
/// App's OAuth client and stored rotated; a refused refresh yields no token
/// rather than the stale one.
#[tokio::test]
async fn an_expired_person_token_is_refreshed_and_a_refused_refresh_yields_none() {
    let (fixture, github) = github_setup(ATTENDED).await;
    expire_person_token(&fixture).await;
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .and(wiremock::matchers::body_partial_json(serde_json::json!({
            "client_id": "Iv1.test",
            "grant_type": "refresh_token",
            "refresh_token": "ghr_old",
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "ghu_new", "expires_in": 28800, "refresh_token": "ghr_new",
        })))
        .up_to_n_times(1)
        .mount(&github)
        .await;
    assert_eq!(
        resolve(&fixture, &github, McpServerActsAs::User).await,
        Some(("ghu_new".to_string(), McpServerActsAs::User))
    );
    let row = fixture
        .db
        .get_actor_connection(ActorId::from_uuid(fixture.user_id), "github")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        fixture
            .encryption
            .decrypt_to_string(row.refresh_token_encrypted.as_deref().unwrap())
            .unwrap(),
        "ghr_new"
    );
    assert!(row.expires_at.unwrap() > Utc::now() + chrono::Duration::hours(7));
    // The fresh token is used as is, without another refresh.
    assert_eq!(
        resolve(&fixture, &github, McpServerActsAs::User).await,
        Some(("ghu_new".to_string(), McpServerActsAs::User))
    );

    expire_person_token(&fixture).await;
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "error": "bad_refresh_token" })),
        )
        .mount(&github)
        .await;
    assert_eq!(
        resolve(&fixture, &github, McpServerActsAs::User).await,
        None
    );
}

/// In a Slack channel the person's own sign-in is refused with the reason,
/// not reported as missing: they did connect it.
#[tokio::test]
async fn a_shared_place_refuses_the_persons_sign_in_and_says_so() {
    let (fixture, github) = github_setup(ATTENDED).await;
    sqlx::query("UPDATE sessions SET source='slack' WHERE id=$1")
        .bind(fixture.session_id)
        .execute(fixture.db.pool())
        .await
        .unwrap();
    let error = github_resolver(&fixture, &github)
        .get_github_token(fixture.session_id, &access(McpServerActsAs::User))
        .await
        .unwrap_err();
    assert!(
        matches!(&error, AgentLoopError::Refused(why) if why.contains("direct message")),
        "{error}"
    );
    // An agent that may also act as itself still does.
    assert_eq!(
        resolve(&fixture, &github, McpServerActsAs::UserOrService).await,
        Some(("ghs_agent".to_string(), McpServerActsAs::Service))
    );
}

#[tokio::test]
async fn an_unattended_run_has_no_person() {
    let (fixture, github) = github_setup(UNATTENDED).await;
    assert_eq!(
        resolve(&fixture, &github, McpServerActsAs::User).await,
        None
    );
    assert_eq!(
        resolve(&fixture, &github, McpServerActsAs::UserOrService).await,
        Some(("ghs_agent".to_string(), McpServerActsAs::Service))
    );
}

#[tokio::test]
async fn a_token_cannot_span_owners() {
    let (fixture, github) = github_setup(ATTENDED).await;
    let mut access = access(McpServerActsAs::Service);
    access.repositories = vec!["acme/app".to_string(), "other/app".to_string()];
    assert!(
        github_resolver(&fixture, &github)
            .get_github_token(fixture.session_id, &access)
            .await
            .is_err()
    );
}

/// A source sync acts as the source's owner, with read access to the one
/// repository it syncs, whichever App owns that owner's installation.
#[tokio::test]
async fn a_source_sync_gets_a_read_token_for_its_owner_and_repository() {
    let (fixture, github) = github_setup(UNATTENDED).await;
    for (installation, token) in [
        (AGENT_INSTALLATION, "ghs_agent_sync"),
        (SHARED_INSTALLATION, "ghs_shared_sync"),
    ] {
        Mock::given(method("POST"))
            .and(path(format!(
                "/app/installations/{installation}/access_tokens"
            )))
            .and(body_json(serde_json::json!({
                "repositories": ["app"],
                "permissions": {"contents": "read"},
            })))
            .respond_with(
                ResponseTemplate::new(201).set_body_json(serde_json::json!({ "token": token })),
            )
            .mount(&github)
            .await;
    }
    let resolver = github_resolver(&fixture, &github);
    let read = crate::domains::git_sources::github_read_access("acme/app");
    assert_eq!(
        resolver
            .get_github_token_for_owner(DEFAULT_ORG_ID, fixture.identity_id.uuid(), &read)
            .await
            .unwrap()
            .as_deref(),
        Some("ghs_agent_sync")
    );
    assert_eq!(
        resolver
            .get_github_token_for_owner(DEFAULT_ORG_ID, fixture.user_id, &read)
            .await
            .unwrap()
            .as_deref(),
        Some("gho_person")
    );
    assert_eq!(
        resolver
            .get_github_token_for_owner(DEFAULT_ORG_ID, Uuid::now_v7(), &read)
            .await
            .unwrap(),
        None
    );

    // A sync is a service use on the org identity (D3): an owner without a
    // connection of their own reads through the org's link for the
    // repository's account, and only that account's.
    fixture
        .db
        .create_organization_connection(crate::storage::CreateOrganizationConnectionRow {
            org_id: DEFAULT_ORG_ID,
            name: "Acme".to_string(),
            provider: "github".to_string(),
            connection_type: Some(crate::github_apps::EVERRUNS_APP_CONNECTION_TYPE.to_string()),
            provider_username: Some("Acme".to_string()),
            installation_id: Some(SHARED_INSTALLATION),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        resolver
            .get_github_token_for_owner(DEFAULT_ORG_ID, Uuid::now_v7(), &read)
            .await
            .unwrap()
            .as_deref(),
        Some("ghs_shared_sync")
    );
    let elsewhere = crate::domains::git_sources::github_read_access("other/app");
    assert_eq!(
        resolver
            .get_github_token_for_owner(DEFAULT_ORG_ID, Uuid::now_v7(), &elsewhere)
            .await
            .unwrap(),
        None
    );
}

/// An installation stored as an agent App's mints only with that App's key: a
/// person connection marked `github_app` has no App behind it, so it gets no
/// token rather than one minted by the shared App.
#[tokio::test]
async fn an_agent_app_installation_never_mints_with_the_shared_app() {
    let (fixture, github) = github_setup(ATTENDED).await;
    fixture
        .db
        .upsert_actor_connection(CreateActorConnectionRow {
            actor_id: ActorId::from_uuid(fixture.user_id),
            provider: "github".to_string(),
            connection_type: "github_app".to_string(),
            provider_user_id: None,
            provider_username: Some("acme".to_string()),
            access_token_encrypted: None,
            refresh_token_encrypted: None,
            scopes: None,
            expires_at: None,
            installation_id: Some(SHARED_INSTALLATION),
            provider_metadata: None,
        })
        .await
        .unwrap();
    assert_eq!(
        resolve(&fixture, &github, McpServerActsAs::User).await,
        None
    );
    assert_eq!(
        resolve(&fixture, &github, McpServerActsAs::Service).await,
        Some(("ghs_agent".to_string(), McpServerActsAs::Service))
    );
}

/// An agent that chose the org's shared App link (`everruns_app`, D3) mints
/// with the deployment's shared key, never with an App of its own, and gets
/// nothing when the deployment has no shared App configured.
#[tokio::test]
async fn an_everruns_app_row_mints_with_the_shared_key_only() {
    let (fixture, github) = github_setup(ATTENDED).await;
    let app = fixture
        .db
        .get_github_app_for_identity(DEFAULT_ORG_ID, fixture.identity_id)
        .await
        .unwrap()
        .unwrap();
    fixture.db.delete_github_app(app.id).await.unwrap();
    let link = fixture
        .db
        .create_organization_connection(crate::storage::CreateOrganizationConnectionRow {
            org_id: DEFAULT_ORG_ID,
            name: "Shared App".into(),
            provider: "github".into(),
            connection_type: Some(crate::github_apps::EVERRUNS_APP_CONNECTION_TYPE.into()),
            provider_username: Some("acme".into()),
            installation_id: Some(SHARED_INSTALLATION),
            ..Default::default()
        })
        .await
        .unwrap();
    fixture
        .db
        .upsert_actor_connection(CreateActorConnectionRow {
            actor_id: fixture.identity_id,
            provider: "github".to_string(),
            connection_type: crate::github_apps::EVERRUNS_APP_CONNECTION_TYPE.to_string(),
            provider_user_id: None,
            provider_username: Some("acme".to_string()),
            access_token_encrypted: None,
            refresh_token_encrypted: None,
            scopes: None,
            expires_at: None,
            installation_id: Some(SHARED_INSTALLATION),
            provider_metadata: Some(serde_json::json!({ "org_connection_id": link.id })),
        })
        .await
        .unwrap();
    assert_eq!(
        resolve(&fixture, &github, McpServerActsAs::Service).await,
        Some(("ghs_shared".to_string(), McpServerActsAs::Service))
    );

    let without_shared_app = DbConnectionResolver::with_oauth_refresh(
        fixture.db.clone(),
        fixture.encryption.clone(),
        None,
        Arc::new(FakeRefreshExchange {
            calls: AtomicUsize::new(0),
            delay: StdDuration::ZERO,
            result: FakeRefreshResult::Success,
        }),
    )
    .with_github_apps_api(crate::github_apps::GitHubAppApi::new(
        crate::github_apps::GitHubEndpoints {
            api_url: github.uri(),
            web_url: "https://github.com".to_string(),
        },
    ))
    .bound_to_input_message(INPUT_MESSAGE);
    assert!(
        without_shared_app
            .get_github_token(fixture.session_id, &access(McpServerActsAs::Service))
            .await
            .unwrap()
            .is_none()
    );
    sqlx::query("UPDATE resource_grants SET revoked_at=now(),revision=revision+1 WHERE resource_id=$1 AND consumer_agent_id=$2").bind(link.id).bind(fixture.agent_id).execute(fixture.db.pool()).await.unwrap();
    assert!(
        resolve(&fixture, &github, McpServerActsAs::Service)
            .await
            .is_none(),
        "a revoked organization link grant cannot mint another token"
    );
}

#[tokio::test]
async fn common_resource_revocation_blocks_the_next_native_github_mint() {
    let (fixture, github) = github_setup(ATTENDED).await;
    let resolver = github_resolver(&fixture, &github);
    let access = GitHubAccess {
        acts_as: everruns_core::McpServerActsAs::Service,
        repositories: vec!["acme/app".into()],
        permissions: std::collections::BTreeMap::from([("pull_requests".into(), "read".into())]),
        under_permission: None,
    };
    let row = fixture
        .db
        .get_actor_connection(fixture.identity_id, "github")
        .await
        .unwrap()
        .unwrap();
    sqlx::query("UPDATE resource_access SET revoked_at=now(),revision=revision+1 WHERE id=$1")
        .bind(row.id)
        .execute(fixture.db.pool())
        .await
        .unwrap();
    assert!(
        resolver
            .get_github_token(fixture.session_id, &access)
            .await
            .unwrap()
            .is_none()
    );
    assert!(github.received_requests().await.unwrap().is_empty());
}

/// A helper agent started by the fixture's agent: its own service account,
/// no GitHub connection, answering `INPUT_MESSAGE` in a session whose parent
/// is `parent` (or a top-level session when `None`). Returns the session and
/// its input, since an input message id belongs to one session only.
pub(super) async fn helper_session(
    fixture: &McpFixture,
    parent: Option<SessionId>,
    identity: ActorId,
) -> (SessionId, Uuid) {
    seed_runtime_user(&fixture.db, identity, "service").await;
    let agent = fixture
        .db
        .create_agent(
            DEFAULT_ORG_ID,
            crate::storage::CreateAgentRow {
                completion_check: Default::default(),
                localizations: Default::default(),
                public_id: everruns_contracts::typed_id::AgentId::new().to_string(),
                name: format!("Helper {}", Uuid::now_v7()),
                display_name: None,
                description: None,
                intro_markdown: None,
                short_description: None,
                starters: serde_json::json!([]),
                system_prompt: "".into(),
                default_model_id: None,
                harness_id: everruns_contracts::typed_id::HarnessId::from_seed(1),
                tags: vec![],
                initial_files: serde_json::json!([]),
                tools: serde_json::json!([]),
                mcp_servers: serde_json::json!({}),
                network_access: None,
                max_iterations: None,
                parallel_tool_calls: None,
                max_output_tokens: None,
                communication: Default::default(),
                environments: None,
                is_built_in: false,
            },
        )
        .await
        .unwrap();
    fixture
        .db
        .set_actor_id(DEFAULT_ORG_ID, agent.id, identity)
        .await
        .unwrap();
    let mut input = session_input(None);
    input.actor_id = Some(identity);
    input.agent_id = Some(agent.id);
    input.parent_session_id = parent;
    let session = fixture.db.create_session(input).await.unwrap();
    let message = Uuid::now_v7();
    fixture
        .db
        .record_runtime_invocation(
            DEFAULT_ORG_ID,
            session.id,
            message,
            None,
            None,
            Some(agent.id.uuid()),
        )
        .await
        .unwrap();
    (session.id, message)
}

async fn resolve_in(
    fixture: &McpFixture,
    github: &MockServer,
    (session, message): (SessionId, Uuid),
    acts_as: McpServerActsAs,
) -> Option<(String, McpServerActsAs)> {
    github_resolver(fixture, github)
        .bound_to_input_message(message)
        .get_github_token(session, &access(acts_as))
        .await
        .unwrap()
        .map(|credential| (credential.token, credential.acted_as))
}

/// THREAT[TM-GITHUB-010]: a helper session whose agent has no GitHub of its own acts through the
/// App of the agent that started it; started by nobody, it gets nothing, and
/// a person's use never reaches the lent App.
#[tokio::test]
async fn a_helper_without_github_borrows_its_parents_agent_app() {
    let (fixture, github) = github_setup(ATTENDED).await;
    let helper = helper_session(&fixture, Some(fixture.session_id), ActorId::from_seed(8)).await;
    assert_eq!(
        resolve_in(&fixture, &github, helper, McpServerActsAs::Service).await,
        Some(("ghs_agent".to_string(), McpServerActsAs::Service))
    );
    assert_eq!(
        resolve_in(&fixture, &github, helper, McpServerActsAs::User).await,
        None
    );
    let alone = helper_session(&fixture, None, ActorId::from_seed(9)).await;
    assert_eq!(
        resolve_in(&fixture, &github, alone, McpServerActsAs::Service).await,
        None
    );
}

async fn shared_link(fixture: &McpFixture, actor: ActorId) {
    fixture
        .db
        .upsert_actor_connection(CreateActorConnectionRow {
            actor_id: actor,
            provider: "github".to_string(),
            connection_type: crate::github_apps::EVERRUNS_APP_CONNECTION_TYPE.to_string(),
            provider_user_id: None,
            provider_username: Some("acme".to_string()),
            access_token_encrypted: None,
            refresh_token_encrypted: None,
            scopes: None,
            expires_at: None,
            installation_id: Some(SHARED_INSTALLATION),
            provider_metadata: None,
        })
        .await
        .unwrap();
}

async fn set_as_helper(fixture: &McpFixture, session: SessionId, mode: &str) {
    let agent = fixture
        .db
        .get_session_unscoped(session)
        .await
        .unwrap()
        .unwrap()
        .agent_id
        .unwrap();
    fixture
        .db
        .set_agent_github_as_helper(DEFAULT_ORG_ID, agent.uuid(), mode)
        .await
        .unwrap();
}

/// THREAT[TM-GITHUB-010]: inheriting is the default even for a helper with a
/// connection of its own; `own` keeps the helper on its own connection, and a
/// helper set to `own` without one gets nothing from its parent.
#[tokio::test]
async fn a_helper_inherits_by_default_and_own_keeps_its_own_connection() {
    let (fixture, github) = github_setup(ATTENDED).await;
    let helper = helper_session(&fixture, Some(fixture.session_id), ActorId::from_seed(8)).await;
    shared_link(&fixture, ActorId::from_seed(8)).await;
    assert_eq!(
        resolve_in(&fixture, &github, helper, McpServerActsAs::Service).await,
        Some(("ghs_agent".to_string(), McpServerActsAs::Service))
    );
    set_as_helper(&fixture, helper.0, "own").await;
    assert_ne!(
        resolve_in(&fixture, &github, helper, McpServerActsAs::Service).await,
        Some(("ghs_agent".to_string(), McpServerActsAs::Service))
    );

    let bare = helper_session(&fixture, Some(fixture.session_id), ActorId::from_seed(9)).await;
    set_as_helper(&fixture, bare.0, "own").await;
    assert_eq!(
        resolve_in(&fixture, &github, bare, McpServerActsAs::Service).await,
        None
    );
}

/// A parent lends only its own agent App: a parent whose GitHub is a shared
/// App link lends nothing, so the helper falls back to its own connection.
#[tokio::test]
async fn only_an_agent_app_is_lent() {
    let (fixture, github) = github_setup(ATTENDED).await;
    shared_link(&fixture, fixture.identity_id).await;
    let helper = helper_session(&fixture, Some(fixture.session_id), ActorId::from_seed(8)).await;
    assert_eq!(
        resolve_in(&fixture, &github, helper, McpServerActsAs::Service).await,
        None
    );
}

/// A helper of a helper inherits through the chain: the grandparent's App
/// reaches it while the middle agent inherits, and stops at a middle agent
/// set to `own`, which lends its own App instead (or nothing without one).
#[tokio::test]
async fn inheritance_follows_the_chain_of_helpers() {
    let (fixture, github) = github_setup(ATTENDED).await;
    let middle = helper_session(&fixture, Some(fixture.session_id), ActorId::from_seed(8)).await;
    let leaf = helper_session(&fixture, Some(middle.0), ActorId::from_seed(9)).await;
    assert_eq!(
        resolve_in(&fixture, &github, leaf, McpServerActsAs::Service).await,
        Some(("ghs_agent".to_string(), McpServerActsAs::Service))
    );
    set_as_helper(&fixture, middle.0, "own").await;
    assert_eq!(
        resolve_in(&fixture, &github, leaf, McpServerActsAs::Service).await,
        None
    );
}

/// THREAT[TM-GITHUB-010]: the GitHub MCP server of a helper acts through the
/// lent App like the helper's other GitHub tools, not through the helper's own
/// shared App link, and its token holds only what the helper's agent needs.
#[tokio::test]
async fn a_helpers_github_mcp_acts_through_the_lent_app() {
    let (fixture, github) = github_setup(ATTENDED).await;
    let link = fixture
        .db
        .get_actor_connection(fixture.identity_id, "github")
        .await
        .unwrap()
        .unwrap();
    fixture
        .db
        .upsert_actor_connection(CreateActorConnectionRow {
            actor_id: fixture.identity_id,
            provider: link.provider,
            connection_type: link.connection_type,
            provider_user_id: None,
            provider_username: link.provider_username,
            access_token_encrypted: None,
            refresh_token_encrypted: None,
            scopes: Some("actions:write,contents:write,metadata:read".to_string()),
            expires_at: None,
            installation_id: link.installation_id,
            provider_metadata: None,
        })
        .await
        .unwrap();
    Mock::given(method("POST"))
        .and(path(format!(
            "/app/installations/{AGENT_INSTALLATION}/access_tokens"
        )))
        .and(body_json(serde_json::json!({
            "permissions": {"actions": "read", "contents": "read", "metadata": "read"},
        })))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(serde_json::json!({ "token": "ghs_lent" })),
        )
        .mount(&github)
        .await;
    Mock::given(method("POST"))
        .and(path(format!(
            "/app/installations/{SHARED_INSTALLATION}/access_tokens"
        )))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(serde_json::json!({ "token": "ghs_own" })),
        )
        .mount(&github)
        .await;
    let provider = super::user_or_service::github_backed_preset_row(
        &fixture,
        "https://api.githubcopilot.com/mcp/",
    )
    .await;
    let helper = helper_session(&fixture, Some(fixture.session_id), ActorId::from_seed(8)).await;
    shared_link(&fixture, ActorId::from_seed(8)).await;
    let token = async || {
        github_resolver(&fixture, &github)
            .bound_to_input_message(helper.1)
            .get_mcp_connection_token(helper.0, &provider, McpServerActsAs::Service)
            .await
            .unwrap()
    };
    assert_eq!(token().await.as_deref(), Some("ghs_lent"));
    set_as_helper(&fixture, helper.0, "own").await;
    assert_ne!(token().await.as_deref(), Some("ghs_lent"));
}
