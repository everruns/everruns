// Minimal in-process stand-in for the session filesystem API, for tests that
// must observe exactly which bytes the CLI uploads.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Stored file: (text content, updated_at).
type StubFiles = Arc<Mutex<BTreeMap<String, (String, String)>>>;

/// Records every upload (POST/PUT) request body. `start()` keeps listings
/// empty; `start_stateful()` stores writes and serves them back the way the
/// production API does: `content_hash` null, `updated_at` bumped per write.
pub struct FsApiStub {
    pub url: String,
    uploads: Arc<Mutex<Vec<(String, String)>>>,
    files: StubFiles,
}

impl FsApiStub {
    pub async fn start() -> Self {
        Self::spawn(false).await
    }

    pub async fn start_stateful() -> Self {
        Self::spawn(true).await
    }

    async fn spawn(stateful: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let uploads = Arc::new(Mutex::new(Vec::new()));
        let recorded = uploads.clone();
        let files: StubFiles = Arc::new(Mutex::new(BTreeMap::new()));
        let stored = files.clone();
        let clock = Arc::new(Mutex::new(0u64));
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let recorded = recorded.clone();
                let stored = stored.clone();
                let clock = clock.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    // Read headers, then Content-Length bytes of body.
                    let (head_end, content_len) = loop {
                        let n = sock.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..pos]).to_lowercase();
                            let len = head
                                .lines()
                                .find_map(|l| l.strip_prefix("content-length:"))
                                .and_then(|v| v.trim().parse::<usize>().ok())
                                .unwrap_or(0);
                            break (pos + 4, len);
                        }
                    };
                    while buf.len() < head_end + content_len {
                        let n = sock.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                    let request_line = head.lines().next().unwrap_or_default().to_string();
                    let mut parts = request_line.split_whitespace();
                    let method = parts.next().unwrap_or_default().to_string();
                    let path = parts.next().unwrap_or_default().to_string();
                    let file_path = path
                        .split('?')
                        .next()
                        .unwrap_or_default()
                        .split_once("/fs")
                        .map(|(_, rest)| rest.to_string())
                        .unwrap_or_default();
                    let body = if method == "GET" {
                        let files = stored.lock().unwrap();
                        match files.get(&file_path) {
                            Some((content, updated_at)) => serde_json::json!({
                                "path": file_path, "content": content, "encoding": "text",
                                "content_hash": null, "updated_at": updated_at,
                            })
                            .to_string(),
                            None => {
                                let data: Vec<_> = files
                                    .iter()
                                    .map(|(p, (_, updated_at))| {
                                        serde_json::json!({
                                            "path": p, "is_directory": false,
                                            "content_hash": null, "updated_at": updated_at,
                                        })
                                    })
                                    .collect();
                                serde_json::json!({ "data": data }).to_string()
                            }
                        }
                    } else {
                        let sent = String::from_utf8_lossy(&buf[head_end..]).to_string();
                        recorded.lock().unwrap().push((path, sent.clone()));
                        if stateful {
                            let content = serde_json::from_str::<serde_json::Value>(&sent)
                                .ok()
                                .and_then(|v| v["content"].as_str().map(str::to_string))
                                .unwrap_or_default();
                            let updated_at = {
                                let mut t = clock.lock().unwrap();
                                *t += 1;
                                format!("2026-01-01T00:00:{:02}Z", *t)
                            };
                            stored
                                .lock()
                                .unwrap()
                                .insert(file_path.clone(), (content, updated_at.clone()));
                            serde_json::json!({
                                "path": file_path, "is_directory": false,
                                "content_hash": null, "updated_at": updated_at,
                            })
                            .to_string()
                        } else {
                            "{}".to_string()
                        }
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        Self {
            url,
            uploads,
            files,
        }
    }

    /// Server-side write of a file (as an agent or another client would).
    pub fn put_remote(&self, path: &str, content: &str, updated_at: &str) {
        self.files.lock().unwrap().insert(
            path.to_string(),
            (content.to_string(), updated_at.to_string()),
        );
    }

    /// (request path, raw JSON body) for every upload received so far.
    pub fn uploads(&self) -> Vec<(String, String)> {
        self.uploads.lock().unwrap().clone()
    }
}
