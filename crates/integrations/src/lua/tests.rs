use super::*;

// Metadata/tool-list constants covered by builtin_capabilities_satisfy_registry_invariants.

// Path normalization is the shared `session_path::to_session_path` (tested
// there); LuaVfs no longer carries its own copy and delegates resolution to
// the store (MountFs in production).

#[tokio::test]
async fn execute_without_context_errors() {
    let result = LuaTool.execute(json!({"script": "return 1"})).await;
    assert!(
        matches!(result, ToolExecutionResult::ToolError(msg) if msg.contains("requires context"))
    );
}

#[tokio::test]
async fn execute_missing_script_errors() {
    let ctx = ToolContext::new(SessionId::new());
    let result = LuaTool.execute_with_context(json!({}), &ctx).await;
    assert!(
        matches!(result, ToolExecutionResult::ToolError(msg) if msg.contains("Missing required parameter"))
    );
}

#[tokio::test]
async fn execute_without_file_store_errors() {
    let ctx = ToolContext::new(SessionId::new());
    let result = LuaTool
        .execute_with_context(json!({"script": "return 1"}), &ctx)
        .await;
    assert!(matches!(result, ToolExecutionResult::ToolError(msg) if msg.contains("not available")));
}

/// Minimal file store used by engine tests.
pub(crate) struct EmptyFileStore;

#[async_trait]
impl SessionFileSystem for EmptyFileStore {
    fn is_mount_resolver(&self) -> bool {
        false
    }

    async fn read_file(
        &self,
        _session_id: SessionId,
        _path: &str,
    ) -> everruns_contracts::error::Result<Option<SessionFile>> {
        Ok(None)
    }

    async fn write_file(
        &self,
        session_id: SessionId,
        path: &str,
        content: &str,
        encoding: &str,
    ) -> everruns_contracts::error::Result<SessionFile> {
        Ok(SessionFile {
            id: uuid::Uuid::new_v4(),
            session_id: session_id.into(),
            path: path.to_string(),
            name: path.rsplit('/').next().unwrap_or("").to_string(),
            is_directory: false,
            is_readonly: false,
            content: Some(content.to_string()),
            encoding: encoding.to_string(),
            size_bytes: content.len() as i64,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        })
    }

    async fn delete_file(
        &self,
        _session_id: SessionId,
        _path: &str,
        _recursive: bool,
    ) -> everruns_contracts::error::Result<bool> {
        Ok(false)
    }

    async fn list_directory(
        &self,
        _session_id: SessionId,
        _path: &str,
    ) -> everruns_contracts::error::Result<Vec<self::session_file::FileInfo>> {
        Ok(vec![])
    }

    async fn stat_file(
        &self,
        _session_id: SessionId,
        _path: &str,
    ) -> everruns_contracts::error::Result<Option<self::FileStat>> {
        Ok(None)
    }

    async fn grep_files(
        &self,
        _session_id: SessionId,
        _pattern: &str,
        _path_pattern: Option<&str>,
    ) -> everruns_contracts::error::Result<Vec<self::GrepMatch>> {
        Ok(vec![])
    }

    async fn create_directory(
        &self,
        session_id: SessionId,
        path: &str,
    ) -> everruns_contracts::error::Result<self::session_file::FileInfo> {
        Ok(self::session_file::FileInfo {
            id: uuid::Uuid::new_v4(),
            session_id: session_id.into(),
            path: path.to_string(),
            name: path.rsplit('/').next().unwrap_or("").to_string(),
            is_directory: true,
            is_readonly: false,
            size_bytes: 0,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        })
    }
}

// ========================================================================
// End-to-end engine tests (run for whichever engine feature is enabled).
// ========================================================================

mod engine_tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    async fn run(script: &str, store: Arc<dyn SessionFileSystem>) -> Value {
        let mut ctx = ToolContext::new(SessionId::new());
        ctx.file_store = Some(store);
        match LuaTool
            .execute_with_context(json!({ "script": script }), &ctx)
            .await
        {
            ToolExecutionResult::Success(v) => v,
            other => panic!("expected success, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn runs_logic_and_math() {
        let v = run("return 2 + 3 * 4", Arc::new(EmptyFileStore)).await;
        assert_eq!(v["result"], json!(14));
        assert_eq!(v["success"], json!(true));
    }

    #[tokio::test]
    async fn captures_print_output() {
        let v = run("print('hello'); print('world')", Arc::new(EmptyFileStore)).await;
        assert_eq!(v["stdout"], json!("hello\nworld\n"));
    }

    #[tokio::test]
    async fn sandbox_blocks_dangerous_globals() {
        // No filesystem/process/dynamic-code escape hatches (TM-LUA-001/006).
        // Both engines guarantee these globals are nil.
        let script = r#"
            return {
                io = io == nil,
                package = package == nil,
                require = require == nil,
                load = load == nil,
                dofile = dofile == nil,
            }
        "#;
        let v = run(script, Arc::new(EmptyFileStore)).await;
        for key in ["io", "package", "require", "load", "dofile"] {
            assert_eq!(v["result"][key], json!(true), "{key} should be nil");
        }
    }

    // The sandbox retains the safe os.* subset.
    #[tokio::test]
    async fn safe_os_subset_available() {
        let v = run("return type(os.time())", Arc::new(EmptyFileStore)).await;
        assert_eq!(v["result"], json!("number"));
    }

    #[tokio::test]
    async fn fs_write_read_roundtrip() {
        let store = Arc::new(MapFileStore::default());
        let v = run(
            r#"
            fs.write("/workspace/a.txt", "hello")
            return fs.read("/workspace/a.txt")
            "#,
            store,
        )
        .await;
        assert_eq!(v["result"], json!("hello"));
    }

    #[tokio::test]
    async fn json_roundtrip_through_vfs() {
        let store = Arc::new(MapFileStore::default());
        let v = run(
            r#"
            fs.write("/workspace/d.json", json.encode({ n = 42, name = "x" }))
            local t = json.decode(fs.read("/workspace/d.json"))
            return t.n
            "#,
            store,
        )
        .await;
        assert_eq!(v["result"], json!(42));
    }

    #[tokio::test]
    async fn tonumber_shim_works() {
        let v = run(r#"return tonumber("41") + 1"#, Arc::new(EmptyFileStore)).await;
        assert_eq!(v["result"], json!(42));
    }

    #[tokio::test]
    async fn base64_roundtrip() {
        let v = run(
            r#"return base64.decode(base64.encode("hello"))"#,
            Arc::new(EmptyFileStore),
        )
        .await;
        assert_eq!(v["result"], json!("hello"));
    }

    // ---- Phase 4: http (egress) + code mode (tools) ----

    #[tokio::test]
    async fn http_and_tools_disabled_by_default() {
        // No egress service, no allow-list, no tool registry → both nil.
        let v = run(
            "return { http = http == nil, tools = tools == nil }",
            Arc::new(EmptyFileStore),
        )
        .await;
        assert_eq!(v["result"]["http"], json!(true));
        assert_eq!(v["result"]["tools"], json!(true));
    }

    #[tokio::test]
    async fn http_get_through_egress_allowlist() {
        let mut ctx = ToolContext::new(SessionId::new());
        ctx.file_store = Some(Arc::new(EmptyFileStore));
        ctx.egress_service = Some(Arc::new(MockEgress));
        ctx.network_access = Some(self::network_access::NetworkAccessList::allow_only([
            "93.184.216.34",
        ]));
        let v = match LuaTool
            .execute_with_context(
                json!({ "script": r#"local r = http.get("http://93.184.216.34/x"); return { s = r.status, b = r.body }"# }),
                &ctx,
            )
            .await
        {
            ToolExecutionResult::Success(v) => v,
            other => panic!("expected success, got {other:?}"),
        };
        assert_eq!(v["result"]["s"], json!(200));
        assert_eq!(v["result"]["b"], json!("pong"));
    }

    #[tokio::test]
    async fn http_fails_closed_when_injected_egress_is_disabled() {
        let mut ctx = ToolContext::new(SessionId::new());
        ctx.file_store = Some(Arc::new(EmptyFileStore));
        ctx.egress_service = Some(Arc::new(everruns_contracts::runtime::DisabledEgressService));
        ctx.network_access = Some(self::network_access::NetworkAccessList::allow_only([
            "127.0.0.1",
        ]));
        let result = LuaTool
            .execute_with_context(
                json!({ "script": r#"return http.get("http://127.0.0.1/latest/meta-data").status"# }),
                &ctx,
            )
            .await;
        assert!(
            matches!(result, ToolExecutionResult::ToolError(ref msg) if msg.contains("outbound egress service is disabled")),
            "expected disabled egress denial, got {result:?}"
        );
    }

    #[tokio::test]
    async fn http_denied_when_not_in_allowlist() {
        let mut ctx = ToolContext::new(SessionId::new());
        ctx.file_store = Some(Arc::new(EmptyFileStore));
        ctx.egress_service = Some(Arc::new(MockEgress));
        ctx.network_access = Some(self::network_access::NetworkAccessList::allow_only([
            "allowed.com",
        ]));
        let result = LuaTool
            .execute_with_context(
                json!({ "script": r#"return http.get("https://evil.com/x").status"# }),
                &ctx,
            )
            .await;
        assert!(
            matches!(result, ToolExecutionResult::ToolError(msg) if msg.contains("egress denied"))
        );
    }

    #[tokio::test]
    async fn code_mode_calls_a_sibling_tool() {
        let mut registry = self::tools::ToolRegistry::new();
        registry.register(EchoTool);
        let mut ctx = ToolContext::new(SessionId::new());
        ctx.file_store = Some(Arc::new(EmptyFileStore));
        ctx.tool_registry = Some(Arc::new(registry));
        ctx = ctx.with_nested_tool_policy(super::nested_tool::tests::ScriptedPolicy::blocking(
            "nothing",
        ));
        let v = match LuaTool
            .execute_with_context(
                json!({ "script": r#"return tools.echo({ n = 5 }).n"# }),
                &ctx,
            )
            .await
        {
            ToolExecutionResult::Success(v) => v,
            other => panic!("expected success, got {other:?}"),
        };
        assert_eq!(v["result"], json!(5));
    }

    #[tokio::test]
    async fn code_mode_excludes_execution_tools() {
        // The `lua` tool itself must never be exposed via code mode.
        let mut registry = self::tools::ToolRegistry::new();
        registry.register(EchoTool);
        registry.register(LuaTool);
        let mut ctx = ToolContext::new(SessionId::new());
        ctx.file_store = Some(Arc::new(EmptyFileStore));
        ctx.tool_registry = Some(Arc::new(registry));
        let v = run_with_ctx(
            "return { lua = tools.lua == nil, echo = tools.echo ~= nil }",
            &ctx,
        )
        .await;
        assert_eq!(
            v["result"]["lua"],
            json!(true),
            "lua tool must not be exposed"
        );
        assert_eq!(v["result"]["echo"], json!(true));
    }

    async fn run_with_ctx(script: &str, ctx: &ToolContext) -> Value {
        match LuaTool
            .execute_with_context(json!({ "script": script }), ctx)
            .await
        {
            ToolExecutionResult::Success(v) => v,
            other => panic!("expected success, got {other:?}"),
        }
    }

    /// Echoes its JSON argument back as the result.
    struct EchoTool;

    #[async_trait]
    impl Tool for EchoTool {
        fn name(&self) -> &str {
            "echo"
        }
        fn description(&self) -> &str {
            "Echo the argument."
        }
        fn parameters_schema(&self) -> Value {
            json!({ "type": "object" })
        }
        async fn execute(&self, arguments: Value) -> ToolExecutionResult {
            ToolExecutionResult::success(arguments)
        }
    }

    /// Minimal egress service that returns a canned 200 response.
    struct MockEgress;

    #[async_trait]
    impl super::egress::EgressService for MockEgress {
        async fn send(
            &self,
            request: super::egress::EgressRequest,
        ) -> super::egress::EgressResult<super::egress::EgressResponse> {
            if !request.dns_pinning_required {
                return Err(super::egress::EgressError::InvalidRequest(
                    "missing DNS-pinned validation request".to_string(),
                ));
            }
            Ok(super::egress::EgressResponse {
                status: 200,
                headers: std::collections::BTreeMap::new(),
                body: b"pong".to_vec(),
            })
        }

        async fn send_stream(
            &self,
            _request: super::egress::EgressRequest,
        ) -> super::egress::EgressResult<super::egress::EgressStreamResponse> {
            Err(super::egress::EgressError::Transport(
                "streaming not supported in mock".to_string(),
            ))
        }
    }

    #[tokio::test]
    async fn fs_addresses_paths_outside_workspace() {
        // The store (MountFs) resolves any path into the session-scoped
        // backend — `/workspace` is just the default cwd, the root mount
        // makes everything addressable (still contained by the backend; the
        // session scope is the tenant boundary). A path outside /workspace
        // round-trips rather than being rejected.
        let store = Arc::new(MapFileStore::default());
        let v = run(
            r#"
            fs.write("/tmp/note.txt", "hi")
            return fs.read("/tmp/note.txt")
            "#,
            store,
        )
        .await;
        assert_eq!(v["result"], json!("hi"));
    }

    #[tokio::test]
    async fn instruction_budget_terminates_infinite_loop() {
        // A tight infinite loop must be interrupted by the hook, not hang.
        let result = LuaTool
            .execute_with_context(
                json!({ "script": "while true do end", "timeout_ms": 1000 }),
                &{
                    let mut ctx = ToolContext::new(SessionId::new());
                    ctx.file_store = Some(Arc::new(EmptyFileStore));
                    ctx
                },
            )
            .await;
        assert!(matches!(result, ToolExecutionResult::ToolError(_)));
    }

    /// HashMap-backed store (normalized session paths) for fs round-trips.
    #[derive(Default)]
    struct MapFileStore {
        files: Mutex<HashMap<String, String>>,
    }

    #[async_trait]
    impl SessionFileSystem for MapFileStore {
        fn is_mount_resolver(&self) -> bool {
            false
        }

        async fn read_file(
            &self,
            session_id: SessionId,
            path: &str,
        ) -> everruns_contracts::error::Result<Option<SessionFile>> {
            let files = self.files.lock().unwrap();
            Ok(files.get(path).map(|content| SessionFile {
                id: uuid::Uuid::new_v4(),
                session_id: session_id.into(),
                path: path.to_string(),
                name: path.rsplit('/').next().unwrap_or("").to_string(),
                is_directory: false,
                is_readonly: false,
                content: Some(content.clone()),
                encoding: "text".to_string(),
                size_bytes: content.len() as i64,
                created_at: chrono::Utc::now(),
                updated_at: chrono::Utc::now(),
            }))
        }

        async fn write_file(
            &self,
            session_id: SessionId,
            path: &str,
            content: &str,
            encoding: &str,
        ) -> everruns_contracts::error::Result<SessionFile> {
            self.files
                .lock()
                .unwrap()
                .insert(path.to_string(), content.to_string());
            Ok(SessionFile {
                id: uuid::Uuid::new_v4(),
                session_id: session_id.into(),
                path: path.to_string(),
                name: path.rsplit('/').next().unwrap_or("").to_string(),
                is_directory: false,
                is_readonly: false,
                content: Some(content.to_string()),
                encoding: encoding.to_string(),
                size_bytes: content.len() as i64,
                created_at: chrono::Utc::now(),
                updated_at: chrono::Utc::now(),
            })
        }

        async fn delete_file(
            &self,
            _session_id: SessionId,
            path: &str,
            _recursive: bool,
        ) -> everruns_contracts::error::Result<bool> {
            Ok(self.files.lock().unwrap().remove(path).is_some())
        }

        async fn list_directory(
            &self,
            session_id: SessionId,
            path: &str,
        ) -> everruns_contracts::error::Result<Vec<self::session_file::FileInfo>> {
            let prefix = if path == "/" {
                "/".to_string()
            } else {
                format!("{path}/")
            };
            let files = self.files.lock().unwrap();
            Ok(files
                .iter()
                .filter(|(p, _)| p.starts_with(&prefix))
                .map(|(p, c)| self::session_file::FileInfo {
                    id: uuid::Uuid::new_v4(),
                    session_id: session_id.into(),
                    path: p.clone(),
                    name: p.rsplit('/').next().unwrap_or("").to_string(),
                    is_directory: false,
                    is_readonly: false,
                    size_bytes: c.len() as i64,
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                })
                .collect())
        }

        async fn stat_file(
            &self,
            _session_id: SessionId,
            path: &str,
        ) -> everruns_contracts::error::Result<Option<self::FileStat>> {
            let files = self.files.lock().unwrap();
            Ok(files.get(path).map(|c| self::FileStat {
                path: path.to_string(),
                name: path.rsplit('/').next().unwrap_or("").to_string(),
                is_directory: false,
                is_readonly: false,
                size_bytes: c.len() as i64,
                created_at: chrono::Utc::now(),
                updated_at: chrono::Utc::now(),
            }))
        }

        async fn grep_files(
            &self,
            _session_id: SessionId,
            pattern: &str,
            path_pattern: Option<&str>,
        ) -> everruns_contracts::error::Result<Vec<self::GrepMatch>> {
            let re = regex::Regex::new(pattern)
                .map_err(|e| self::error::AgentLoopError::store(e.to_string()))?;
            let files = self.files.lock().unwrap();
            let mut out = Vec::new();
            for (p, c) in files.iter() {
                if let Some(pp) = path_pattern
                    && !p.starts_with(pp)
                {
                    continue;
                }
                for (i, line) in c.lines().enumerate() {
                    if re.is_match(line) {
                        out.push(self::GrepMatch {
                            path: p.clone(),
                            line_number: i + 1,
                            line: line.to_string(),
                        });
                    }
                }
            }
            Ok(out)
        }

        async fn create_directory(
            &self,
            session_id: SessionId,
            path: &str,
        ) -> everruns_contracts::error::Result<self::session_file::FileInfo> {
            Ok(self::session_file::FileInfo {
                id: uuid::Uuid::new_v4(),
                session_id: session_id.into(),
                path: path.to_string(),
                name: path.rsplit('/').next().unwrap_or("").to_string(),
                is_directory: true,
                is_readonly: false,
                size_bytes: 0,
                created_at: chrono::Utc::now(),
                updated_at: chrono::Utc::now(),
            })
        }
    }
}
