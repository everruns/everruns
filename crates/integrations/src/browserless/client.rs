//! Browserless API client.
//!
//! Decision: REST-only approach. Each API call spins up a fresh browser, performs one
//! operation, and tears down. No persistent browser sessions to leak.
//! Decision: /function endpoint for interactions (click, type) since Browserless
//! REST APIs don't expose standalone click/type endpoints.

use serde_json::{Value, json};
use tracing::debug;

// ============================================================================
// BrowserlessClient - HTTP client for Browserless REST APIs
// ============================================================================

pub struct BrowserlessClient {
    http: reqwest::Client,
    api_token: String,
    api_base: String,
}

impl BrowserlessClient {
    pub fn new(api_token: String) -> Self {
        Self::with_base_url(api_token, crate::browserless::browserless_api_base())
    }

    pub fn with_base_url(api_token: String, api_base: String) -> Self {
        Self {
            http: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(10))
                .read_timeout(std::time::Duration::from_secs(60))
                .build()
                .unwrap_or_default(),
            api_token,
            api_base,
        }
    }

    /// Build URL with token query parameter.
    fn endpoint(&self, path: &str) -> String {
        format!("{}{}?token={}", self.api_base, path, self.api_token)
    }

    // --- Screenshot API ---

    /// Take a screenshot of a URL. Returns PNG bytes.
    pub async fn screenshot(
        &self,
        url: &str,
        full_page: bool,
        selector: Option<&str>,
        wait_for_selector: Option<&str>,
        wait_for_timeout: Option<u64>,
        cookies: &[Value],
    ) -> Result<Vec<u8>, String> {
        self.screenshot_with_policy(
            url,
            full_page,
            selector,
            wait_for_selector,
            wait_for_timeout,
            cookies,
            &[],
        )
        .await
    }

    /// Take a screenshot, aborting requests that match `reject_patterns`.
    ///
    /// Browserless applies these patterns to the document, redirects, and
    /// subresources (`url.match(pattern)`), then aborts the match.
    #[allow(clippy::too_many_arguments)] // `screenshot`'s arguments plus the session rejection patterns
    pub async fn screenshot_with_policy(
        &self,
        url: &str,
        full_page: bool,
        selector: Option<&str>,
        wait_for_selector: Option<&str>,
        wait_for_timeout: Option<u64>,
        cookies: &[Value],
        reject_patterns: &[String],
    ) -> Result<Vec<u8>, String> {
        let mut body = json!({
            "url": url,
            "options": {
                "fullPage": full_page,
                "type": "png"
            }
        });

        if let Some(sel) = selector {
            body["selector"] = json!(sel);
        }
        if let Some(wfs) = wait_for_selector {
            body["waitForSelector"] = json!({"selector": wfs, "timeout": 30000});
        }
        if let Some(timeout) = wait_for_timeout {
            body["waitForTimeout"] = json!(timeout);
        }
        if !cookies.is_empty() {
            body["cookies"] = json!(cookies);
        }
        apply_reject_patterns(&mut body, reject_patterns);

        debug!("Browserless screenshot: {url}");

        let resp = self
            .http
            .post(self.endpoint("/screenshot"))
            .json(&body)
            .send()
            .await
            .map_err(|_| "Failed to connect to Browserless API".to_string())?;

        let status = resp.status();
        // THREAT[TM-FW-001]: upstream errors must never echo service credentials.
        if !status.is_success() {
            return Err(format!("Browserless API error ({status})"));
        }

        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|_| "Failed to read screenshot bytes".to_string())
    }

    /// Render an HTML document (no URL) and screenshot one element. Used for
    /// pictures of MCP App views in channels without a browser.
    pub async fn screenshot_html(
        &self,
        html: &str,
        selector: &str,
        viewport: (u32, u32),
        wait_for_timeout_ms: u64,
    ) -> Result<Vec<u8>, String> {
        let body = json!({
            "html": html,
            "options": {"type": "png"},
            "selector": selector,
            "viewport": {"width": viewport.0, "height": viewport.1, "deviceScaleFactor": 2},
            "waitForTimeout": wait_for_timeout_ms,
        });
        debug!("Browserless HTML screenshot");
        let resp = self
            .http
            .post(self.endpoint("/screenshot"))
            .json(&body)
            .send()
            .await
            .map_err(|_| "Failed to connect to Browserless API".to_string())?;
        let status = resp.status();
        // THREAT[TM-FW-001]: upstream errors must never echo service credentials.
        if !status.is_success() {
            return Err(format!("Browserless API error ({status})"));
        }
        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|_| "Failed to read screenshot bytes".to_string())
    }

    // --- Content API ---

    /// Get fully rendered HTML content of a URL.
    pub async fn content(
        &self,
        url: &str,
        wait_for_selector: Option<&str>,
        wait_for_timeout: Option<u64>,
        best_attempt: bool,
        cookies: &[Value],
    ) -> Result<String, String> {
        self.content_with_policy(
            url,
            wait_for_selector,
            wait_for_timeout,
            best_attempt,
            cookies,
            &[],
        )
        .await
    }

    /// Get rendered HTML, aborting requests that match `reject_patterns`.
    pub async fn content_with_policy(
        &self,
        url: &str,
        wait_for_selector: Option<&str>,
        wait_for_timeout: Option<u64>,
        best_attempt: bool,
        cookies: &[Value],
        reject_patterns: &[String],
    ) -> Result<String, String> {
        let mut body = json!({ "url": url });

        if let Some(wfs) = wait_for_selector {
            body["waitForSelector"] = json!({"selector": wfs, "timeout": 30000});
        }
        if let Some(timeout) = wait_for_timeout {
            body["waitForTimeout"] = json!(timeout);
        }
        if best_attempt {
            body["bestAttempt"] = json!(true);
        }
        if !cookies.is_empty() {
            body["cookies"] = json!(cookies);
        }
        apply_reject_patterns(&mut body, reject_patterns);

        debug!("Browserless content: {url}");

        let resp = self
            .http
            .post(self.endpoint("/content"))
            .json(&body)
            .send()
            .await
            .map_err(|_| "Failed to connect to Browserless API".to_string())?;

        let status = resp.status();
        let body_text = resp
            .text()
            .await
            .map_err(|_| "Failed to read response".to_string())?;

        if !status.is_success() {
            return Err(format!("Browserless API error ({status})"));
        }

        Ok(body_text)
    }

    // --- Scrape API ---

    /// Scrape structured data from a URL using CSS selectors.
    pub async fn scrape(
        &self,
        url: &str,
        elements: &[Value],
        wait_for_selector: Option<&str>,
        wait_for_timeout: Option<u64>,
        cookies: &[Value],
    ) -> Result<Value, String> {
        self.scrape_with_policy(
            url,
            elements,
            wait_for_selector,
            wait_for_timeout,
            cookies,
            &[],
        )
        .await
    }

    /// Scrape structured data, aborting requests that match `reject_patterns`.
    pub async fn scrape_with_policy(
        &self,
        url: &str,
        elements: &[Value],
        wait_for_selector: Option<&str>,
        wait_for_timeout: Option<u64>,
        cookies: &[Value],
        reject_patterns: &[String],
    ) -> Result<Value, String> {
        let mut body = json!({
            "url": url,
            "elements": elements
        });

        if let Some(wfs) = wait_for_selector {
            body["waitForSelector"] = json!({"selector": wfs, "timeout": 30000});
        }
        if let Some(timeout) = wait_for_timeout {
            body["waitForTimeout"] = json!(timeout);
        }
        if !cookies.is_empty() {
            body["cookies"] = json!(cookies);
        }
        apply_reject_patterns(&mut body, reject_patterns);

        debug!("Browserless scrape: {url}");

        let resp = self
            .http
            .post(self.endpoint("/scrape"))
            .json(&body)
            .send()
            .await
            .map_err(|_| "Failed to connect to Browserless API".to_string())?;

        let status = resp.status();
        let body_text = resp
            .text()
            .await
            .map_err(|_| "Failed to read response".to_string())?;

        if !status.is_success() {
            return Err(format!("Browserless API error ({status})"));
        }

        serde_json::from_str(&body_text).map_err(|_| "Invalid JSON from Browserless".to_string())
    }

    // --- Function API ---

    /// Execute custom Puppeteer code. Used for multi-step interactions
    /// (click, type, keyboard, mouse, touch, then screenshot/read DOM).
    pub async fn function(&self, code: &str, context: Option<&Value>) -> Result<Value, String> {
        let mut body = json!({ "code": code });
        if let Some(ctx) = context {
            body["context"] = ctx.clone();
        }

        debug!("Browserless function call");

        let resp = self
            .http
            .post(self.endpoint("/function"))
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await
            .map_err(|_| "Failed to connect to Browserless API".to_string())?;

        let status = resp.status();
        let body_text = resp
            .text()
            .await
            .map_err(|_| "Failed to read response".to_string())?;

        if !status.is_success() {
            return Err(format!("Browserless API error ({status})"));
        }

        if body_text.is_empty() {
            return Ok(json!({}));
        }

        serde_json::from_str(&body_text).map_err(|_| "Invalid JSON from Browserless".to_string())
    }
}

fn apply_reject_patterns(body: &mut Value, reject_patterns: &[String]) {
    if !reject_patterns.is_empty() {
        body["rejectRequestPattern"] = json!(reject_patterns);
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn test_client_screenshot() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/screenshot"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"PNG_BYTES".to_vec()))
            .mount(&mock_server)
            .await;

        let client = BrowserlessClient::with_base_url("test_token".to_string(), mock_server.uri());
        let result = client
            .screenshot("https://example.com", true, None, None, None, &[])
            .await;
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), b"PNG_BYTES");
    }

    #[tokio::test]
    async fn test_client_content() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/content"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string("<html><body>Hello</body></html>"),
            )
            .mount(&mock_server)
            .await;

        let client = BrowserlessClient::with_base_url("test_token".to_string(), mock_server.uri());
        let result = client
            .content("https://example.com", None, None, false, &[])
            .await;
        assert!(result.is_ok());
        assert!(result.unwrap().contains("Hello"));
    }

    #[tokio::test]
    async fn test_client_screenshot_error() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/screenshot"))
            .respond_with(ResponseTemplate::new(400).set_body_string("Bad Request"))
            .mount(&mock_server)
            .await;

        let client = BrowserlessClient::with_base_url("test_token".to_string(), mock_server.uri());
        let result = client
            .screenshot("https://example.com", false, None, None, None, &[])
            .await;
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("400"));
    }

    #[tokio::test]
    async fn test_client_content_error() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/content"))
            .respond_with(ResponseTemplate::new(401).set_body_string("Unauthorized"))
            .mount(&mock_server)
            .await;

        let client = BrowserlessClient::with_base_url("bad_token".to_string(), mock_server.uri());
        let result = client
            .content("https://example.com", None, None, false, &[])
            .await;
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("401"));
    }

    #[tokio::test]
    async fn test_client_scrape_error() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/scrape"))
            .respond_with(ResponseTemplate::new(500).set_body_string("Internal Error"))
            .mount(&mock_server)
            .await;

        let client = BrowserlessClient::with_base_url("test_token".to_string(), mock_server.uri());
        let result = client
            .scrape("https://example.com", &[], None, None, &[])
            .await;
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("500"));
    }

    #[tokio::test]
    async fn test_client_function_error() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/function"))
            .respond_with(ResponseTemplate::new(500).set_body_string("Script error"))
            .mount(&mock_server)
            .await;

        let client = BrowserlessClient::with_base_url("test_token".to_string(), mock_server.uri());
        let result = client.function("bad code", None).await;
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("500"));
    }

    #[tokio::test]
    async fn test_client_function_empty_response() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/function"))
            .respond_with(ResponseTemplate::new(200).set_body_string(""))
            .mount(&mock_server)
            .await;

        let client = BrowserlessClient::with_base_url("test_token".to_string(), mock_server.uri());
        let result = client
            .function("export default async ({ page }) => {}", None)
            .await;
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), json!({}));
    }

    #[tokio::test]
    async fn test_client_scrape_malformed_json() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/scrape"))
            .respond_with(ResponseTemplate::new(200).set_body_string("not valid json"))
            .mount(&mock_server)
            .await;

        let client = BrowserlessClient::with_base_url("test_token".to_string(), mock_server.uri());
        let result = client
            .scrape("https://example.com", &[], None, None, &[])
            .await;
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("Invalid JSON"));
    }

    #[tokio::test]
    async fn test_client_screenshot_with_cookies() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/screenshot"))
            .and(wiremock::matchers::body_json(json!({
                "url": "https://example.com",
                "options": {"fullPage": true, "type": "png"},
                "cookies": [{"name": "sid", "value": "abc", "domain": "example.com"}]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"PNG".to_vec()))
            .expect(1)
            .mount(&mock_server)
            .await;

        let cookies = vec![json!({"name": "sid", "value": "abc", "domain": "example.com"})];
        let client = BrowserlessClient::with_base_url("test_token".to_string(), mock_server.uri());
        let result = client
            .screenshot("https://example.com", true, None, None, None, &cookies)
            .await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_client_content_with_cookies() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/content"))
            .and(wiremock::matchers::body_json(json!({
                "url": "https://example.com",
                "cookies": [{"name": "sid", "value": "abc", "domain": "example.com"}]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_string("<html></html>"))
            .expect(1)
            .mount(&mock_server)
            .await;

        let cookies = vec![json!({"name": "sid", "value": "abc", "domain": "example.com"})];
        let client = BrowserlessClient::with_base_url("test_token".to_string(), mock_server.uri());
        let result = client
            .content("https://example.com", None, None, false, &cookies)
            .await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_client_scrape_with_cookies() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/scrape"))
            .and(wiremock::matchers::body_json(json!({
                "url": "https://example.com",
                "elements": [{"selector": "h1"}],
                "cookies": [{"name": "sid", "value": "abc", "domain": "example.com"}]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": []})))
            .expect(1)
            .mount(&mock_server)
            .await;

        let cookies = vec![json!({"name": "sid", "value": "abc", "domain": "example.com"})];
        let client = BrowserlessClient::with_base_url("test_token".to_string(), mock_server.uri());
        let result = client
            .scrape(
                "https://example.com",
                &[json!({"selector": "h1"})],
                None,
                None,
                &cookies,
            )
            .await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_client_screenshot_sends_reject_patterns() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/screenshot"))
            .and(wiremock::matchers::body_json(json!({
                "url": "https://example.com/",
                "options": {"fullPage": true, "type": "png"},
                "rejectRequestPattern": ["^https?://evil\\.test"]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"PNG".to_vec()))
            .expect(1)
            .mount(&mock_server)
            .await;

        let client = BrowserlessClient::with_base_url("test_token".to_string(), mock_server.uri());
        let result = client
            .screenshot_with_policy(
                "https://example.com/",
                true,
                None,
                None,
                None,
                &[],
                &["^https?://evil\\.test".to_string()],
            )
            .await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn credential_errors_omit_upstream_bodies_and_transport_urls() {
        let secret = "browserless-secret-sentinel";
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/function"))
            .respond_with(ResponseTemplate::new(403).set_body_string(secret))
            .mount(&server)
            .await;
        let client = BrowserlessClient::with_base_url(secret.into(), server.uri());
        let error = client
            .function("export default () => 1", None)
            .await
            .unwrap_err();
        assert!(error.contains("403"));
        assert!(!error.contains(secret));
        let disconnected =
            BrowserlessClient::with_base_url(secret.into(), "http://127.0.0.1:0".into());
        let error = disconnected
            .function("export default () => 1", None)
            .await
            .unwrap_err();
        assert!(!error.contains(secret));
        assert!(!error.contains("token="));
    }
}
