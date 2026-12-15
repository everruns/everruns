//! Organization administrators using interactive sessions can manage their own
//! workload identity. No API accepts an issuer or private key.
use super::*;
use crate::auth::middleware::{AuthMethod, AuthState, AuthUser, OrgAdmin};
use axum::{
    Extension, Router,
    extract::{DefaultBodyLimit, Query},
    routing::{delete, get, post},
};

#[derive(Clone)]
struct Admin {
    state: Arc<InjectedCapabilities>,
    db: Arc<StorageBackend>,
}

pub(crate) fn routes(
    auth: AuthState,
    state: Arc<InjectedCapabilities>,
    db: Arc<StorageBackend>,
) -> Router {
    Router::new()
        .route("/v1/platform/orgs/{org}/workload", get(view).post(approve))
        .route("/v1/platform/orgs/{org}/workload/rotate", post(rotate))
        .route("/v1/platform/orgs/{org}/workload/{agent}", delete(revoke))
        .layer(DefaultBodyLimit::max(16384))
        .layer(Extension(Admin { state, db }))
        .with_state(auth)
}

type Response<T> = Result<T, StatusCode>;

impl Admin {
    async fn tenant(&self, org: &OrgAdmin, user: &AuthUser) -> Response<Option<Managed>> {
        if !matches!(user.auth_method, AuthMethod::Jwt) {
            return Err(StatusCode::FORBIDDEN);
        }
        let id: OrgId = org.0.public_id.parse().map_err(|_| StatusCode::NOT_FOUND)?;
        let tenant = self.state.workloads.resolve(id);
        let Some(Tenant::Managed(m)) = tenant.as_deref() else {
            return Ok(None);
        };
        // A valid login may predate a demotion or removal from this organization.
        if m.org != org.0.org_id
            || !self
                .db
                .get_organization_member(m.org, user.id)
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                .and_then(|row| row.role.parse::<everruns_core::OrgRole>().ok())
                .is_some_and(|role| role.has_permission(everruns_core::OrgRole::Admin))
        {
            return Err(StatusCode::FORBIDDEN);
        }
        Ok(Some(m.clone()))
    }
    async fn required(&self, org: &OrgAdmin, user: &AuthUser) -> Response<Managed> {
        self.tenant(org, user).await?.ok_or(StatusCode::NOT_FOUND)
    }
}

#[derive(Deserialize)]
struct Filter {
    search: Option<String>,
}

async fn view(
    Extension(admin): Extension<Admin>,
    org: OrgAdmin,
    user: AuthUser,
    Query(filter): Query<Filter>,
) -> Response<Json<Value>> {
    let Some(m) = admin.tenant(&org, &user).await? else {
        return Ok(Json(json!({"enabled":false})));
    };
    let bindings: Vec<Value> =
        sqlx::query_scalar("SELECT policy FROM workload_bindings WHERE org_id=$1 ORDER BY agent")
            .bind(m.org)
            .fetch_all(&m.pool)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let events: Vec<Value> = sqlx::query_scalar(
        "SELECT to_jsonb(e)-'org_id' FROM workload_events e WHERE org_id=$1
        AND strpos(lower(concat_ws(' ',event,agent,session_id,user_id,tool)),lower($2))>0 ORDER BY id DESC LIMIT 50",
    )
    .bind(m.org)
    .bind(filter.search.unwrap_or_default())
    .fetch_all(&m.pool)
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let keys = m
        .keys()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(Json(
        json!({"enabled":true,"issuer":m.issuer,"keys":keys,"bindings":bindings,"events":events}),
    ))
}

async fn rotate(
    Extension(admin): Extension<Admin>,
    org: OrgAdmin,
    user: AuthUser,
) -> Response<StatusCode> {
    admin
        .required(&org, &user)
        .await?
        .signer(Some(user.id))
        .await
        .map_err(|_| StatusCode::CONFLICT)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn approve(
    Extension(admin): Extension<Admin>,
    org: OrgAdmin,
    user: AuthUser,
    Json(rule): Json<Rule>,
) -> Response<StatusCode> {
    let m = admin.required(&org, &user).await?;
    if rule.revision < 1
        || rule.tools.is_empty()
        || rule
            .tools
            .iter()
            .any(|t| t.trim().is_empty() || t.trim() != t)
        || !matches!(rule.source.as_str(), "api" | "schedule")
        || (rule.source == "api" && rule.trigger_id.is_some())
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let id = rule.agent.to_string();
    let row = admin
        .db
        .get_agent_by_public_id(m.org, &id)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    if row.actor_id != Some(rule.actor)
        || row.archived_at.is_some()
        || row.deleted_at.is_some()
        || row.status != "active"
        || row.exposures_suspended
        || !admin
            .db
            .get_actor(m.org, rule.actor)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
            .is_some_and(|a| a.status == "active" && a.usage == "service")
        || admin
            .db
            .latest_entity_revision(m.org, "agent", &id)
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
            != Some(rule.revision)
    {
        return Err(StatusCode::CONFLICT);
    }
    rule.binding(m.signer(None).await.map_err(|_| StatusCode::CONFLICT)?)
        .validate()
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    m.change(rule.agent, Some(&rule), user.id)
        .await
        .map_err(|_| StatusCode::CONFLICT)?;
    Ok(StatusCode::CREATED)
}

async fn revoke(
    Extension(admin): Extension<Admin>,
    org: OrgAdmin,
    user: AuthUser,
    Path((_, agent)): Path<(String, String)>,
) -> Response<StatusCode> {
    let m = admin.required(&org, &user).await?;
    m.change(
        agent.parse().map_err(|_| StatusCode::BAD_REQUEST)?,
        None,
        user.id,
    )
    .await
    .map_err(|_| StatusCode::CONFLICT)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::auth::middleware::OrgContext;
    use everruns_core::{DEFAULT_ORG_ID, OrgRole};

    pub(in crate::injected::workload) async fn exercise_management(
        db: Arc<StorageBackend>,
        registry: Registry,
        rule: Rule,
        user_id: Uuid,
    ) {
        let id = super::super::tests::default_org();
        let mut state = InjectedCapabilities::new("https://example.com/api/v1", None);
        state.workloads = registry;
        let admin = Admin {
            state: Arc::new(state),
            db: db.clone(),
        };
        let org = || {
            OrgAdmin(OrgContext {
                org_id: DEFAULT_ORG_ID,
                public_id: id.to_string(),
                name: "test".into(),
                role: OrgRole::Admin,
            })
        };
        let mut user = AuthUser::anonymous();
        user.id = db.create_test_user(user_id).await;
        db.add_organization_member(DEFAULT_ORG_ID, user.id, "admin")
            .await
            .unwrap();
        assert!(matches!(
            admin.required(&org(), &user).await,
            Err(StatusCode::FORBIDDEN)
        ));
        user.auth_method = AuthMethod::Jwt;
        assert_eq!(
            rotate(Extension(admin.clone()), org(), user.clone()).await,
            Ok(StatusCode::NO_CONTENT)
        );
        let Json(result) = view(
            Extension(admin.clone()),
            org(),
            user.clone(),
            Query(Filter {
                search: Some("key".into()),
            }),
        )
        .await
        .unwrap();
        assert_eq!(result["events"][0]["event"], "key_created");
        assert!(result["keys"][0].get("d").is_none());
        let mut stale = rule.clone();
        stale.revision += 1;
        assert_eq!(
            approve(Extension(admin.clone()), org(), user.clone(), Json(stale)).await,
            Err(StatusCode::CONFLICT)
        );
        let mut invalid = rule.clone();
        invalid.resource = "http://example.org".into();
        assert_eq!(
            approve(Extension(admin.clone()), org(), user.clone(), Json(invalid)).await,
            Err(StatusCode::BAD_REQUEST)
        );
        assert_eq!(
            approve(
                Extension(admin.clone()),
                org(),
                user.clone(),
                Json(rule.clone())
            )
            .await,
            Ok(StatusCode::CREATED)
        );
        let path = || Path((id.to_string(), rule.agent.to_string()));
        assert_eq!(
            revoke(Extension(admin.clone()), org(), user.clone(), path()).await,
            Ok(StatusCode::NO_CONTENT)
        );
        assert_eq!(
            approve(
                Extension(admin.clone()),
                org(),
                user.clone(),
                Json(rule.clone())
            )
            .await,
            Ok(StatusCode::CREATED)
        );
        db.update_organization_member_role(DEFAULT_ORG_ID, user.id, "member")
            .await
            .unwrap();
        assert_eq!(
            revoke(Extension(admin), org(), user, path()).await,
            Err(StatusCode::FORBIDDEN)
        );
    }
}
