//! HTTP transport helpers and the Daytona v2 protocol dispatch.
use super::*;

impl DaytonaClient {
    pub(in crate::daytona) fn file_path(
        &self,
        sandbox_id: &str,
        workspace: &str,
        path: &str,
    ) -> String {
        if self.prefer_v2 && v2::is_sandbox_id(sandbox_id) && !path.starts_with('/') {
            format!("{}/{}", workspace.trim_end_matches('/'), path)
        } else {
            path.to_owned()
        }
    }

    pub(in crate::daytona) fn prefers_v2(&self) -> bool {
        self.prefer_v2
    }

    pub(in crate::daytona) async fn create_v2_sandbox(
        &self,
        body: &v2::CreateSandbox,
    ) -> Result<SandboxInfo, String> {
        let sandbox = self.v2()?.create(body).await?;
        if !v2::is_sandbox_id(&sandbox.id) {
            return Err("Daytona v2 returned an invalid sandbox identifier".to_string());
        }
        Ok(sandbox.info())
    }

    #[cfg(test)]
    pub(in crate::daytona) fn with_test_v2(mut self, api: String) -> Self {
        // Test override is limited to wiremock's numeric loopback URL.
        assert!(
            reqwest::Url::parse(&api)
                .is_ok_and(|url| url.scheme() == "http" && url.host_str() == Some("127.0.0.1"))
        );
        self.prefer_v2 = true;
        self.v2_test_api = Some(api);
        self
    }

    pub(in crate::daytona) fn v2(&self) -> Result<&v2::Client, String> {
        // Reuse the same authenticated HTTP pool across poll and lookup
        // calls, instead of opening a fresh TLS connection for each poll.
        self.v2_client
            .get_or_init(|| {
                #[cfg(test)]
                if let Some(api) = self.v2_test_api.as_deref() {
                    return v2::Client::with_api(self.api_key.clone(), api);
                }
                v2::Client::new(self.api_key.clone())
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    pub(super) async fn toolbox_url(&self, sandbox_id: &str) -> Result<String, String> {
        if !self.prefer_v2 || !v2::is_sandbox_id(sandbox_id) {
            return Ok(format!("{}/{sandbox_id}", self.toolbox_base));
        }
        if let Some(url) = self.v2_toolbox_urls.lock().await.get(sandbox_id).cloned() {
            return Ok(url);
        }
        let sandbox = self.v2()?.sandbox(sandbox_id).await?;
        let base = sandbox
            .toolbox_proxy_url
            .ok_or("Daytona v2 sandbox has no toolbox URL")?;
        #[cfg(test)]
        let test_proxy = self
            .v2_test_api
            .as_ref()
            .filter(|api| base == format!("{api}/toolbox"));
        #[cfg(test)]
        let url = if test_proxy.is_some() {
            format!("{base}/{sandbox_id}")
        } else {
            v2::toolbox_url(&base, sandbox_id)?.to_string()
        };
        #[cfg(not(test))]
        let url = v2::toolbox_url(&base, sandbox_id)?.to_string();
        self.v2_toolbox_urls
            .lock()
            .await
            .insert(sandbox_id.to_owned(), url.clone());
        Ok(url)
    }

    // --- Generic request helpers ---

    pub(super) async fn management_request(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, String> {
        let url = format!("{}{}", self.api_base, path);
        let mut req = self
            .toolbox_http
            .request(method, &url)
            .timeout(MANAGEMENT_TIMEOUT)
            .bearer_auth(&self.api_key)
            .header("Content-Type", "application/json");

        if let Some(b) = body {
            req = req.json(&b);
        }

        let resp = req
            .send()
            .await
            .map_err(|e| no_answer("Daytona", "Failed to connect to Daytona API", &e))?;

        let status = resp.status();
        let body_text = resp
            .text()
            .await
            .map_err(|e| format!("Failed to read response: {e}"))?;

        if !status.is_success() {
            return Err(format!("Daytona API error ({status}): {body_text}"));
        }

        if body_text.is_empty() {
            return Ok(json!({}));
        }

        serde_json::from_str(&body_text).map_err(|e| format!("Invalid JSON from Daytona: {e}"))
    }

    /// Make a request to the Toolbox API (in-sandbox HTTP REST API).
    pub(super) async fn toolbox_request(
        &self,
        method: reqwest::Method,
        sandbox_id: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, String> {
        let url = format!("{}{path}", self.toolbox_url(sandbox_id).await?);
        let mut req = self
            .toolbox_http
            .request(method, &url)
            .timeout(MANAGEMENT_TIMEOUT)
            .bearer_auth(&self.api_key)
            .header("Content-Type", "application/json");

        if let Some(b) = body {
            req = req.json(&b);
        }

        let mut resp = req
            .send()
            .await
            .map_err(|e| no_answer("The sandbox", "Failed to connect to sandbox", &e))?;

        let status = resp.status();
        if self.prefer_v2 && v2::is_sandbox_id(sandbox_id) {
            if !status.is_success() {
                return Err(format!("Sandbox API error ({status})"));
            }
            let max_bytes: usize = 16 * 1024 * 1024;
            let mut bytes = Vec::new();
            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|e| no_answer("The sandbox", "Failed to read sandbox response", &e))?
            {
                if chunk.len() > max_bytes.saturating_sub(bytes.len()) {
                    return Err("Sandbox JSON response exceeds the configured byte limit".into());
                }
                bytes.extend_from_slice(&chunk);
            }
            if bytes.is_empty() {
                return Ok(json!({}));
            }
            return serde_json::from_slice(&bytes)
                .map_err(|_| "Invalid Daytona v2 toolbox JSON".to_string());
        }
        let body_text = resp
            .text()
            .await
            .map_err(|e| no_answer("The sandbox", "Failed to read sandbox response", &e))?;

        if !status.is_success() {
            return Err(format!("Sandbox API error ({status}): {body_text}"));
        }

        if body_text.is_empty() {
            return Ok(json!({}));
        }

        serde_json::from_str(&body_text).map_err(|e| format!("Invalid JSON from sandbox: {e}"))
    }

    /// Raw toolbox GET that returns bytes (file download, command logs).
    pub(super) async fn toolbox_download(
        &self,
        sandbox_id: &str,
        path: &str,
    ) -> Result<Vec<u8>, String> {
        let url = format!("{}{path}", self.toolbox_url(sandbox_id).await?);
        let mut resp = self
            .http
            .get(&url)
            .bearer_auth(&self.api_key)
            .send()
            .await
            .map_err(|e| no_answer("The sandbox", "Failed to connect to sandbox", &e))?;

        let status = resp.status();
        if let Some(limit) = self.download_limit {
            let mut body = Vec::new();
            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|e| no_answer("The sandbox", "Failed to read sandbox output", &e))?
            {
                if chunk.len() > limit.saturating_sub(body.len()) {
                    return Err("Sandbox output exceeds the configured byte limit".into());
                }
                body.extend_from_slice(&chunk);
            }
            if !status.is_success() {
                return Err(format!("Sandbox API error ({status})"));
            }
            return Ok(body);
        }
        if !status.is_success() {
            let body_text = resp
                .text()
                .await
                .map_err(|e| format!("Failed to read response: {e}"))?;
            return Err(format!("Sandbox API error ({status}): {body_text}"));
        }

        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| no_answer("The sandbox", "Failed to read file bytes", &e))
    }

    /// Multipart file upload to the toolbox API (`UploadFile`, which creates
    /// missing parent directories). Hand-written: the generator has no
    /// multipart support.
    pub(super) async fn toolbox_upload(
        &self,
        sandbox_id: &str,
        remote_path: &str,
        content: &[u8],
        filename: &str,
    ) -> Result<(), String> {
        let url = format!(
            "{}/{}?path={}",
            self.toolbox_url(sandbox_id).await?,
            if self.prefer_v2 && v2::is_sandbox_id(sandbox_id) {
                "files/upload"
            } else {
                "files/upload-v2"
            },
            urlencoding::encode(remote_path)
        );

        let part = reqwest::multipart::Part::bytes(content.to_vec())
            .file_name(filename.to_string())
            .mime_str("application/octet-stream")
            .map_err(|e| format!("Failed to create multipart part: {e}"))?;

        let form = reqwest::multipart::Form::new().part("file", part);

        let resp = self
            .toolbox_http
            .post(&url)
            .timeout(self.limits.upload(content.len()))
            .bearer_auth(&self.api_key)
            .multipart(form)
            .send()
            .await
            .map_err(|e| no_answer("The sandbox", "Failed to upload file", &e))?;

        let status = resp.status();
        if !status.is_success() {
            let body_text = resp
                .text()
                .await
                .map_err(|e| format!("Failed to read response: {e}"))?;
            return Err(format!("File upload error ({status}): {body_text}"));
        }

        Ok(())
    }

    pub(super) async fn exec_v2<F>(
        &self,
        sandbox_id: &str,
        command: &str,
        cwd: Option<&str>,
        timeout_ms: Option<u64>,
        mut on_output: F,
    ) -> Result<ExecResult, String>
    where
        F: FnMut(ExecOutputChunk),
    {
        let timeout = timeout_ms.unwrap_or(crate::daytona::EXEC_TIMEOUT_MS);
        let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout);
        let command = format_exec_command(command, cwd);
        // v2 owns the process deadline, so an ambiguous request timeout is
        // not permission to replay the command.
        let process = tokio::time::timeout_at(
            deadline,
            self.toolbox_request(
                reqwest::Method::POST,
                sandbox_id,
                "/processes",
                Some(json!({
                    "kind": "exec", "shellCommand": command, "timeoutMs": timeout,
                    "keepLogs": "on_exit_ttl"
                })),
            ),
        )
        .await
        .map_err(|_| "Daytona v2 process create deadline exceeded; command may have started")??;
        let id = process
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| {
                !id.is_empty()
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
            .ok_or("Daytona v2 did not return a valid process ID")?;
        let status_path = format!("/processes/{id}");
        let mut cursor: Option<String> = None;
        let mut seen_cursors = std::collections::HashSet::new();
        let mut output = ExecResult {
            stdout: String::new(),
            stderr: String::new(),
            result: String::new(),
            exit_code: 0,
        };
        loop {
            if tokio::time::Instant::now() >= deadline {
                return Err(format!(
                    "Command timed out after {timeout}ms. Your next command will work. \
                     Increase the timeout parameter or break the command into smaller steps."
                ));
            }
            let mut path = format!("/processes/{id}/logs?limit=100&encoding=text");
            if let Some(ref cursor) = cursor {
                path.push_str("&cursor=");
                path.push_str(&urlencoding::encode(cursor));
            }
            let page: v2::LogPage = serde_json::from_value(
                tokio::time::timeout_at(
                    deadline,
                    self.toolbox_request(reqwest::Method::GET, sandbox_id, &path, None),
                )
                .await
                .map_err(|_| "Daytona v2 command deadline exceeded")??,
            )
            .map_err(|_| "Invalid Daytona v2 process log page")?;
            if page.truncated_head {
                return Err("Daytona v2 discarded process output before it was read".to_string());
            }
            for frame in page.frames {
                // Do not emit a replayed frame after an opaque cursor stalls.
                if frame.cursor.len() > 256
                    || seen_cursors.len() >= 100_000
                    || !seen_cursors.insert(frame.cursor)
                {
                    return Err("Daytona v2 repeated a process log frame".into());
                }
                if frame.data.len()
                    > self
                        .download_limit
                        .unwrap_or(8 * 1024 * 1024)
                        .saturating_sub(output.result.len())
                {
                    return Err("Sandbox output exceeds the configured byte limit".into());
                }
                let stream = match frame.channel.as_str() {
                    "stdout" => {
                        output.stdout.push_str(&frame.data);
                        ExecStream::Stdout
                    }
                    "stderr" => {
                        output.stderr.push_str(&frame.data);
                        ExecStream::Stderr
                    }
                    _ => return Err("Unknown Daytona v2 process log channel".to_string()),
                };
                output.result.push_str(&frame.data);
                on_output(ExecOutputChunk {
                    stream,
                    text: frame.data,
                });
            }
            let previous = cursor.clone();
            if let Some(next) = page.next_cursor {
                cursor = Some(next);
            }
            if page.eof {
                let status = self
                    .toolbox_request(reqwest::Method::GET, sandbox_id, &status_path, None)
                    .await?;
                let exit_code = status
                    .get("exitCode")
                    .and_then(Value::as_i64)
                    .and_then(|code| i32::try_from(code).ok())
                    .ok_or("Daytona v2 process terminated without an exit code")?;
                output.exit_code = exit_code;
                return Ok(output);
            }
            if cursor == previous {
                tokio::time::sleep(EXEC_POLL_INTERVAL).await;
            }
        }
    }
}
