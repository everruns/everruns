//! Generic domain command transport.
//!
//! Handler bodies for the `WorkerService` RPCs in this group. The trait impl in
//! `super::super::worker_service_impl` is a delegation layer only: a trait impl
//! cannot span modules, so the work lives here and the trait forwards to it.

use super::support::*;
use crate::worker_link::grpc_service::*;

/// Commands that create, replace or remove an agent's saved scripts.
const AGENT_SCRIPT_WRITES: &[&str] = &[
    "create_agent_script",
    "update_agent_script",
    "delete_agent_script",
];

impl WorkerServiceImpl {
    pub(crate) async fn handle_execute_command(
        &self,
        request: Request<ExecuteCommandRequest>,
    ) -> Result<Response<ExecuteCommandResponse>, Status> {
        let req = request.into_inner();

        if req.api_version != COMMAND_API_VERSION_V1 {
            return Err(Status::invalid_argument(format!(
                "Unsupported command api_version: {}",
                req.api_version
            )));
        }

        // The file adapter sends base64 for binary artifacts. Keep ordinary
        // commands at 1 MiB and leave storage quotas to the file service.
        let max_params_bytes = match req.name.as_str() {
            // A 1 MiB interpreter snapshot expands in base64; still bounded
            // independently at the private command boundary.
            "worker_code_execution" => 2 * 1024 * 1024 + 4096,
            "create_workspace_file" | "update_workspace_file"
                if req.acting_for_session_id.is_some() && req.platform_session_id.is_none() =>
            {
                12 * 1024 * 1024
            }
            _ => MAX_EXECUTE_COMMAND_PARAMS_BYTES,
        };
        if req.params_json.len() > max_params_bytes {
            return Err(Status::resource_exhausted(format!(
                "Command params payload too large: size exceeds {} byte limit",
                max_params_bytes
            )));
        }

        let params = if req.params_json.is_empty() {
            serde_json::json!({})
        } else {
            serde_json::from_slice::<serde_json::Value>(&req.params_json)
                .map_err(|e| Status::invalid_argument(format!("Invalid params_json: {e}")))?
        };

        let Some(_) = params.as_object() else {
            return Err(Status::invalid_argument(
                "Command params must be a JSON object",
            ));
        };

        let consumer_messages = self.runner.as_ref().map(|runner| {
            crate::domains::messages::MessageService::new(
                self.db.clone(),
                runner.clone(),
                self.event_service.event_delivery().clone(),
            )
        });
        if (req.runtime_view || matches!(req.name.as_str(), "create_message" | "list_messages"))
            && let (Some(session), Some(message)) = (
                req.platform_session_id.as_ref(),
                req.input_message_id.as_ref(),
            )
        {
            let output = crate::worker_link::consumer_delegation::dispatch(
                &self.db,
                &self.session_service,
                self.encryption.as_ref(),
                consumer_messages.as_ref(),
                req.org_id,
                everruns_contracts::typed_id::SessionId::from_uuid(parse_uuid(Some(session))?),
                parse_uuid(Some(message))?,
                &req.name,
                &params,
            )
            .await
            .map_err(|error| {
                tracing::warn!(
                    org_id = %req.org_id,
                    command = %req.name,
                    error = %error,
                    "consumer delegation refused"
                );
                // A refusal the agent can act on (a missing capability, an
                // agent it may not start) names its reason; an internal
                // failure stays generic and its cause stays in our logs.
                if matches!(
                    error.kind,
                    crate::domains::common::CommandErrorKind::Internal(_)
                ) {
                    Status::permission_denied("Consumer delegation refused")
                } else {
                    Status::permission_denied(format!(
                        "Consumer delegation refused: {}",
                        error.message()
                    ))
                }
            })?;
            if let Some(output) = output {
                return Ok(Response::new(ExecuteCommandResponse {
                    result: Some(proto::execute_command_response::Result::OkJson(
                        output.into_bytes(),
                    )),
                }));
            }
        }

        // A saved script is code that later runs in org members' sessions and
        // in triggers. The worker writes it for a turn, so the write must be
        // bound to that turn (`platform_session_id` + `input_message_id`) and
        // run as its management user under AGENT_MANAGE, below. Unbound, it
        // would run as `Caller::internal`, which skips the policy and let any
        // channel, consumer or anonymous turn replace a script (TM-TOOL-067).
        if AGENT_SCRIPT_WRITES.contains(&req.name.as_str()) && req.platform_session_id.is_none() {
            return Err(Status::permission_denied(
                "Saved-script writes require a management-authorized invocation",
            ));
        }

        // gRPC ExecuteCommand is the auth boundary for worker-driven platform
        // tools. Respect the provided user_id; do not silently upgrade to
        // Caller::internal for user-owned sessions.
        let caller = if let Some(session) = req.platform_session_id.as_ref() {
            let session =
                everruns_contracts::typed_id::SessionId::from_uuid(parse_uuid(Some(session))?);
            let message = parse_uuid(req.input_message_id.as_ref())?;
            self.db
                .get_session(req.org_id, session)
                .await
                .map_err(|_| Status::internal("Session unavailable"))?
                .ok_or_else(|| Status::not_found("Session"))?;
            let user = self
                .db
                .runtime_invocation_management_user(session, message)
                .await
                .map_err(|_| Status::internal("Invocation unavailable"))?
                .ok_or_else(|| Status::permission_denied(crate::worker_link::NO_PERSON_REFUSAL))?;
            crate::auth::caller_resolution::caller_for_user(&self.db, req.org_id, user)
                .await
                .map_err(|_| Status::permission_denied("Management authority revoked"))?
        } else {
            match req.user_id.as_deref() {
                Some(user_id) => {
                    let user_id = user_id
                        .parse()
                        .map_err(|e| Status::invalid_argument(format!("Invalid user_id: {e}")))?;
                    crate::auth::caller_resolution::caller_for_user(&self.db, req.org_id, user_id)
                        .await
                        .map_err(|e| {
                            tracing::warn!(error = %e, "Failed to resolve worker command caller");
                            Status::permission_denied(
                                "The person behind this run no longer has access",
                            )
                        })?
                }
                None => everruns_core::Caller::internal(req.org_id),
            }
        };
        let mut ctx = self.org_domain_ctx_for_caller(caller).await?;

        // The caller may state which session's agent runtime it is. That does
        // not change who it is — it scopes the one entitlement keyed on the
        // relationship rather than on identity: the session's private
        // user-memory mount. See `session_files::queries::verify_session`.
        if let Some(session) = req.acting_for_session_id.as_ref() {
            ctx = ctx.acting_for_session(everruns_contracts::typed_id::SessionId::from_uuid(
                parse_uuid(Some(session))?,
            ));
        }
        // Who the change came through: the session the caller acts as or for.
        // `reason` is the caller's text; everything else is derived here.
        let via_session = req
            .platform_session_id
            .as_ref()
            .or(req.acting_for_session_id.as_ref());
        let mut intent = match via_session {
            Some(session) => {
                crate::domains::change_history::agent_session_intent(
                    &self.db,
                    req.org_id,
                    everruns_contracts::typed_id::SessionId::from_uuid(parse_uuid(Some(session))?),
                    crate::domains::change_history::ChangeSurface::Worker,
                )
                .await
            }
            None => crate::domains::change_history::ChangeIntent::on(
                crate::domains::change_history::ChangeSurface::Worker,
            ),
        };
        intent.reason = req.reason.clone();
        intent.context_revision = req.context_revision;
        intent.idempotency_key = req.idempotency_key.clone();
        ctx = ctx.with_change_intent(intent);
        let result = if req.runtime_view {
            crate::worker_link::runtime_command_view::dispatch_runtime_view(&req.name, params, &ctx)
                .await
        } else {
            crate::domains::common::dispatch(&req.name, params, &ctx).await
        };
        let response = match result {
            Ok(ok_json) => ExecuteCommandResponse {
                result: Some(proto::execute_command_response::Result::OkJson(
                    ok_json.into_bytes(),
                )),
            },
            Err(error) => ExecuteCommandResponse {
                result: Some(proto::execute_command_response::Result::Error(
                    command_error_to_proto(error),
                )),
            },
        };

        Ok(Response::new(response))
    }

    pub(crate) async fn handle_list_commands(
        &self,
        _request: Request<ListCommandsRequest>,
    ) -> Result<Response<ListCommandsResponse>, Status> {
        let mut commands: Vec<CommandCatalogEntry> =
            inventory::iter::<crate::domains::common::CommandDescriptor>
                .into_iter()
                .map(|desc| {
                    let meta = (desc.meta)();
                    let positional_arg = (desc.positional_arg)();
                    CommandCatalogEntry {
                        name: meta.name.to_string(),
                        api_version: COMMAND_API_VERSION_V1.to_string(),
                        category: meta.category.to_string(),
                        description: meta.description.to_string(),
                        method: meta.method.to_string(),
                        path: meta.path.to_string(),
                        schema_hash: command_schema_hash(&meta, positional_arg),
                        positional_arg: positional_arg.map(str::to_string),
                    }
                })
                .collect();

        commands.sort_by(|a, b| a.name.cmp(&b.name));

        Ok(Response::new(ListCommandsResponse { commands }))
    }

    /// Whether the session's effective capability set carries `platform`.
    ///
    /// Resolves exactly as the worker does when it decides to install the
    /// catalog command source: fold harness -> agent -> session, then expand
    /// dependencies and canonicalise aliases. Any cheaper approximation (the
    /// union of the three declared lists, say) drifts from the worker, and a
    /// gate that disagrees with the surface it guards is worse than none.
    async fn session_has_platform_capability(
        &self,
        org_id: i64,
        session: &crate::domains::sessions::record::Session,
    ) -> Result<bool, Status> {
        crate::worker_link::platform_command_surface::session_has_platform_capability(
            &self.db,
            self.capability_service.registry(),
            org_id,
            session,
        )
        .await
        .map_err(|error| internal_status("Failed to resolve the session's capabilities", error))
    }

    pub(crate) async fn handle_invoke_platform_command_surface(
        &self,
        request: Request<InvokePlatformCommandSurfaceRequest>,
    ) -> Result<Response<InvokePlatformCommandSurfaceResponse>, Status> {
        // THREAT[TM-AGENT-017]: The worker supplies only the bound session and
        // org. Reload the session and resolve its persisted owner server-side;
        // never accept a caller identity across this trust boundary.
        let req = request.into_inner();
        if req.arguments_json.len() > MAX_EXECUTE_COMMAND_PARAMS_BYTES {
            return Err(Status::resource_exhausted(format!(
                "Platform command arguments exceed {} byte limit",
                MAX_EXECUTE_COMMAND_PARAMS_BYTES
            )));
        }
        let session_id = parse_uuid(req.session_id.as_ref())?;
        let session = self
            .session_service
            .get(
                &everruns_core::Caller::internal(req.org_id),
                session_id,
                None,
            )
            .await
            .map_err(|error| {
                tracing::error!(%error, %session_id, org_id = req.org_id, "Failed to load Platform command session");
                Status::internal("Failed to load Platform command session")
            })?
            .ok_or_else(|| session_not_found_status(session_id))?;

        // This RPC is a worker trust boundary, not merely an RBAC boundary: the
        // worker installs the catalog only for sessions holding `platform`, but
        // a compromised worker can call this endpoint without going through
        // Bash at all. Re-derive the capability server-side.
        //
        // Resolved, not declared. `resolve_runtime_capabilities` folds
        // harness -> agent -> session and then expands dependencies and
        // canonicalises aliases, so `platform` can be present in the effective
        // set without appearing in any layer's declared list. Testing the
        // declared lists instead would deny the RPC for a session whose shell
        // legitimately carries the `everruns` builtin -- the two sides must
        // answer this question the same way, and this is the function the
        // worker-side answer comes from too.
        if !self
            .session_has_platform_capability(req.org_id, &session)
            .await?
        {
            return Err(Status::permission_denied(
                "Platform command execution requires the platform capability",
            ));
        }
        let message = parse_uuid(req.input_message_id.as_ref())?;
        let user_id = self
            .db
            .runtime_invocation_management_user(session.id, message)
            .await
            .map_err(|_| Status::internal("Invocation unavailable"))?
            .ok_or_else(|| Status::permission_denied(crate::worker_link::NO_PERSON_REFUSAL))?;
        let caller = crate::auth::caller_resolution::caller_for_user(&self.db, req.org_id, user_id)
            .await
            .map_err(|error| {
                tracing::warn!(%error, %session_id, org_id = req.org_id, %user_id, "Failed to resolve Platform command caller");
                Status::permission_denied("Failed to resolve Platform command caller")
            })?;
        let operation = match PlatformCommandSurfaceOperation::try_from(req.operation) {
            Ok(PlatformCommandSurfaceOperation::Discover) => {
                crate::worker_link::platform_command_surface::Operation::Discover
            }
            Ok(PlatformCommandSurfaceOperation::Query) => {
                crate::worker_link::platform_command_surface::Operation::Query
            }
            Ok(PlatformCommandSurfaceOperation::Execute) => {
                crate::worker_link::platform_command_surface::Operation::Execute
            }
            Ok(PlatformCommandSurfaceOperation::Run) => {
                crate::worker_link::platform_command_surface::Operation::Run
            }
            _ => {
                return Err(Status::invalid_argument(
                    "Invalid platform command operation",
                ));
            }
        };
        let arguments = if req.arguments_json.is_empty() {
            serde_json::json!({})
        } else {
            serde_json::from_slice::<serde_json::Value>(&req.arguments_json).map_err(|error| {
                Status::invalid_argument(format!("Invalid arguments_json: {error}"))
            })?
        };
        if !arguments.is_object() {
            return Err(Status::invalid_argument(
                "Platform command arguments must be a JSON object",
            ));
        }

        // Same public base the in-process worker links with.
        let ui_base = everruns_core::config::env_string_any(
            &["PUBLIC_APP_URL", "FRONTEND_URL", "APP_URL"],
            "http://localhost:9300",
        );
        let api_base = ui_base.clone();
        let feature_flags = crate::services::org_feature_flags::resolve_org_feature_flags(
            &self.db,
            req.org_id,
            &crate::records::FeatureFlagPolicy::current(),
        )
        .await
        .map_err(|error| {
            tracing::error!(%error, org_id = req.org_id, "Failed to resolve Platform command feature flags");
            Status::internal("Failed to resolve organization feature flags")
        })?;
        let intent = crate::domains::change_history::ChangeIntent {
            via_session_id: Some(session.id.uuid()),
            via_agent_id: session.agent_id.map(|agent| agent.to_string()),
            ..crate::domains::change_history::ChangeIntent::on(
                crate::domains::change_history::ChangeSurface::Platform,
            )
        };
        let context = crate::api::mcp_endpoint::catalog::CatalogContext {
            domain_ctx: self
                .domain_ctx_for_caller(caller)
                .with_feature_flags(feature_flags)
                .with_change_intent(intent),
            link_builder: crate::api::common::UrlBuilder::new(&api_base, &ui_base),
        };
        let result =
            crate::worker_link::platform_command_surface::invoke(operation, &arguments, context)
                .await;
        let result = match result {
            Ok(output) => {
                Some(proto::invoke_platform_command_surface_response::Result::Output(output))
            }
            Err(error) => {
                Some(proto::invoke_platform_command_surface_response::Result::Error(error))
            }
        };
        Ok(Response::new(InvokePlatformCommandSurfaceResponse {
            result,
        }))
    }
}

/// Helpers for driving registered commands over this module's RPC from tests in
/// the rest of `grpc_service`. It lives beside the handler it exercises so the
/// shared gRPC test file does not accumulate transport plumbing.
#[cfg(test)]
pub(crate) mod test_support {
    use crate::worker_link::grpc_service::tests::trusted_request;
    use crate::worker_link::grpc_service::*;

    /// Run one registered command over the gRPC command transport and return its
    /// JSON result, failing the test on a domain error rather than swallowing it.
    pub(crate) async fn execute_test_command(
        service: &WorkerServiceImpl,
        name: &str,
        params: serde_json::Value,
    ) -> serde_json::Value {
        let response = service
            .execute_command(trusted_request(ExecuteCommandRequest {
                runtime_view: false,
                input_message_id: None,
                platform_session_id: None,
                acting_for_session_id: None,

                name: name.to_string(),
                api_version: "v1".to_string(),
                params_json: serde_json::to_vec(&params).expect("serialize params"),
                org_id: everruns_core::DEFAULT_ORG_ID,
                user_id: None,
                idempotency_key: None,
                metadata: std::collections::HashMap::new(),
                reason: None,
                context_revision: None,
            }))
            .await
            .unwrap_or_else(|status| panic!("{name} transport failure: {status:?}"))
            .into_inner();

        match response.result.expect("command result") {
            proto::execute_command_response::Result::OkJson(ok) => {
                serde_json::from_slice(&ok).expect("command output is json")
            }
            proto::execute_command_response::Result::Error(error) => {
                panic!("{name} failed: {error:?}")
            }
        }
    }
}
