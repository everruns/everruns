//! The all-in-one mode's generated secrets: `<data>/secrets.env`, `NAME=value`
//! lines, mode 0600. Made once, kept across restarts.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use base64::Engine as _;

pub(super) struct Secrets {
    path: PathBuf,
    values: BTreeMap<String, String>,
    changed: bool,
}

impl Secrets {
    pub fn load_or_create(path: &Path) -> Result<Self> {
        let mut values = BTreeMap::new();
        match std::fs::read_to_string(path) {
            Ok(text) => {
                for line in text.lines() {
                    let line = line.trim();
                    if line.is_empty() || line.starts_with('#') {
                        continue;
                    }
                    if let Some((name, value)) = line.split_once('=') {
                        values.insert(name.trim().to_owned(), value.trim().to_owned());
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("read {}", path.display()));
            }
        }
        Ok(Self {
            path: path.to_owned(),
            values,
            changed: false,
        })
    }

    pub fn contains(&self, name: &str) -> bool {
        self.values.contains_key(name)
    }

    /// The kept value, or a new one from `make`, kept.
    pub fn get_or_create(&mut self, name: &str, make: fn() -> String) -> Result<String> {
        if let Some(value) = self.values.get(name) {
            return Ok(value.clone());
        }
        let value = make();
        self.values.insert(name.to_owned(), value.clone());
        self.changed = true;
        Ok(value)
    }

    /// Write the file when something new was made: a new file, then a rename,
    /// so a crash never leaves half a file.
    pub fn save(&mut self) -> Result<()> {
        if !self.changed {
            return Ok(());
        }
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut text = String::from(
            "# Everruns all-in-one secrets, generated once. Back this file up with\n\
             # the data directory: without it stored secrets cannot be read.\n",
        );
        for (name, value) in &self.values {
            text.push_str(&format!("{name}={value}\n"));
        }
        let temp = self.path.with_extension("env.tmp");
        let _ = std::fs::remove_file(&temp);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)
            .with_context(|| format!("write {}", temp.display()))?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temp, &self.path)?;
        self.changed = false;
        Ok(())
    }
}

fn random_bytes<const N: usize>() -> [u8; N] {
    rand::random()
}

/// A URL-safe random token (256 bits).
pub(super) fn token() -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random_bytes::<32>())
}

/// `SECRETS_ENCRYPTION_KEY`'s format: `kek-v1:` and 32 bytes in base64.
pub(super) fn encryption_key() -> String {
    format!(
        "kek-v1:{}",
        base64::engine::general_purpose::STANDARD.encode(random_bytes::<32>())
    )
}

/// The data plane wrapping key: 32 bytes in base64 (`dataplane_seal`).
pub(super) fn dp_key() -> String {
    base64::engine::general_purpose::STANDARD.encode(random_bytes::<32>())
}

/// The chat host's session key: 32 bytes in hexadecimal.
pub(super) fn hex_key() -> String {
    hex::encode(random_bytes::<32>())
}
