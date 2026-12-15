//! The file service as the mount sees it: its routes under `/v1/fsd`.

use std::time::Duration;

use bytes::Bytes;
use serde::Deserialize;

/// One entry of the session's list.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TreeEntry {
    pub path: String,
    #[serde(default)]
    pub dir: bool,
    #[serde(default)]
    pub readonly: bool,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub version: u64,
    #[serde(default)]
    pub updated_ms: i64,
}

impl TreeEntry {
    /// A folder the list implies by a file under it.
    pub fn folder(path: &str) -> Self {
        Self {
            path: path.to_owned(),
            dir: true,
            readonly: false,
            size: 0,
            version: 0,
            updated_ms: 0,
        }
    }
}

/// Why a call failed: the service's status, or none when it did not
/// answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteError {
    pub status: Option<u16>,
    pub message: String,
}

impl RemoteError {
    /// The errno a file system call reports for it.
    pub fn errno(&self) -> crate::Errno {
        let message = self.message.to_ascii_lowercase();
        match self.status {
            Some(404) => libc::ENOENT,
            Some(401) | Some(403) => libc::EACCES,
            Some(409) | Some(412) => libc::EBUSY,
            Some(413) => libc::EFBIG,
            _ if message.contains("read-only") => libc::EROFS,
            _ if message.contains("full") || message.contains("quota") => libc::ENOSPC,
            _ if message.contains("at most") => libc::EFBIG,
            _ if message.contains("already exists") => libc::EEXIST,
            _ if message.contains("not a directory") => libc::ENOTDIR,
            Some(400) => libc::EINVAL,
            _ => libc::EIO,
        }
    }
}

/// What the mount needs of the file service.
pub trait Remote: Send + Sync + 'static {
    fn tree(&self) -> Result<Vec<TreeEntry>, RemoteError>;
    fn read(&self, path: &str) -> Result<Bytes, RemoteError>;
    fn write(&self, path: &str, bytes: Bytes) -> Result<(), RemoteError>;
    fn delete(&self, path: &str, recursive: bool) -> Result<(), RemoteError>;
    fn mkdir(&self, path: &str) -> Result<(), RemoteError>;
    fn rename(&self, from: &str, to: &str, no_replace: bool) -> Result<(), RemoteError>;
}

/// Where the bearer token comes from.
#[derive(Debug, Clone)]
pub enum Token {
    Static(String),
    /// Read again on every request: the executor writes a fresh token into
    /// the file before the old one expires, and the mount keeps working.
    File(std::path::PathBuf),
}

impl Token {
    fn get(&self) -> String {
        match self {
            Token::Static(token) => token.clone(),
            Token::File(path) => std::fs::read_to_string(path)
                .map(|t| t.trim().to_owned())
                .unwrap_or_default(),
        }
    }
}

/// The file service over HTTP(S).
pub struct Http {
    base: String,
    token: Token,
    client: reqwest::blocking::Client,
}

impl Http {
    /// `base` is the service's origin (`https://fsd.example.com`).
    pub fn new(base: &str, token: &str) -> Result<Self, RemoteError> {
        Self::with_token(base, Token::Static(token.to_owned()))
    }

    /// [`Http::new`] with the token from `token`.
    pub fn with_token(base: &str, token: Token) -> Result<Self, RemoteError> {
        let client = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            // Long enough for a 256 MiB file on a slow link, short enough
            // that a dead service fails a call instead of hanging a shell.
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|e| RemoteError {
                status: None,
                message: e.to_string(),
            })?;
        Ok(Self {
            base: base.trim_end_matches('/').to_owned(),
            token,
            client,
        })
    }

    fn url(&self, route: &str, path: &str) -> String {
        let encoded: Vec<String> = path
            .trim_start_matches('/')
            .split('/')
            .map(encode_segment)
            .collect();
        format!("{}/v1/fsd/{route}/{}", self.base, encoded.join("/"))
    }

    fn send(
        &self,
        request: reqwest::blocking::RequestBuilder,
    ) -> Result<reqwest::blocking::Response, RemoteError> {
        let response = request
            .bearer_auth(self.token.get())
            .send()
            .map_err(|e| RemoteError {
                status: None,
                message: e.to_string(),
            })?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        Err(RemoteError {
            status: Some(status.as_u16()),
            message: response.text().unwrap_or_default(),
        })
    }
}

fn encode_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for b in segment.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Deserialize)]
struct TreeBody {
    #[serde(default)]
    entries: Vec<TreeEntry>,
}

impl Remote for Http {
    fn tree(&self) -> Result<Vec<TreeEntry>, RemoteError> {
        let response = self.send(self.client.get(format!("{}/v1/fsd/tree", self.base)))?;
        let body: TreeBody = response.json().map_err(|e| RemoteError {
            status: None,
            message: e.to_string(),
        })?;
        Ok(body.entries)
    }

    fn read(&self, path: &str) -> Result<Bytes, RemoteError> {
        let response = self.send(self.client.get(self.url("file", path)))?;
        use std::io::Read;
        let size = response.content_length().unwrap_or(0);
        if size > crate::FILE_MAX {
            return Err(RemoteError {
                status: Some(413),
                message: "file too large".into(),
            });
        }
        let mut data = Vec::with_capacity(size as usize);
        response
            .take(crate::FILE_MAX + 1)
            .read_to_end(&mut data)
            .map_err(|e| RemoteError {
                status: None,
                message: e.to_string(),
            })?;
        if data.len() as u64 > crate::FILE_MAX {
            return Err(RemoteError {
                status: Some(413),
                message: "file too large".into(),
            });
        }
        Ok(data.into())
    }

    fn write(&self, path: &str, bytes: Bytes) -> Result<(), RemoteError> {
        self.send(self.client.put(self.url("file", path)).body(bytes))
            .map(|_| ())
    }

    fn delete(&self, path: &str, recursive: bool) -> Result<(), RemoteError> {
        let url = format!("{}?recursive={recursive}", self.url("file", path));
        self.send(self.client.delete(url)).map(|_| ())
    }

    fn mkdir(&self, path: &str) -> Result<(), RemoteError> {
        self.send(self.client.post(self.url("mkdir", path)))
            .map(|_| ())
    }

    fn rename(&self, from: &str, to: &str, no_replace: bool) -> Result<(), RemoteError> {
        self.send(
            self.client
                .post(format!("{}/v1/fsd/rename", self.base))
                .json(&serde_json::json!({ "from": from, "to": to, "no_replace": no_replace })),
        )
        .map(|_| ())
    }
}
