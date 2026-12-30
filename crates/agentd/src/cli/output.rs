//! What every command prints, and how it fails.
//!
//! Decisions:
//! - A command's result goes to stdout and everything else (progress, status
//!   lines, logs, errors) to stderr, so a script or a coding agent can read
//!   stdout without filtering it.
//! - `--output json` and `yaml` change stdout and stderr alike: a failure is
//!   then one `{"error": {...}}` document on stderr and exit code 1.
//! - A failure says what to do next in its `hint`. It is separate from the
//!   message, so a program can show one without the other.

use std::fmt;

use clap::ValueEnum;
use everruns_cli_contract::ui;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum Output {
    /// For people
    #[default]
    Text,
    /// For programs and coding agents
    Json,
    Yaml,
}

impl Output {
    pub fn is_text(self) -> bool {
        self == Self::Text
    }

    /// Print a whole result to stdout. Text output is each command's own.
    pub fn print(self, value: &Value) {
        println!("{}", self.render(value));
    }

    pub fn render(self, value: &Value) -> String {
        match self {
            Self::Yaml => serde_saphyr::to_string(value)
                .map(|text| text.trim_end().to_owned())
                .unwrap_or_else(|_| value.to_string()),
            Self::Json | Self::Text => {
                serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
            }
        }
    }
}

/// A failure a person or a program can act on.
#[derive(Debug, Clone, Default)]
pub struct Failure {
    pub code: String,
    pub message: String,
    pub hint: Option<String>,
    /// The HTTP status, when the server refused.
    pub status: Option<u16>,
}

impl Failure {
    pub fn new(code: &str, message: impl fmt::Display) -> Self {
        Self {
            code: code.to_owned(),
            message: message.to_string(),
            ..Self::default()
        }
    }

    pub fn hint(mut self, hint: impl fmt::Display) -> Self {
        self.hint = Some(hint.to_string());
        self
    }

    pub fn to_json(&self) -> Value {
        let mut error = json!({ "code": self.code, "message": self.message });
        if let Some(hint) = &self.hint {
            error["hint"] = json!(hint);
        }
        if let Some(status) = self.status {
            error["status"] = json!(status);
        }
        error
    }

    /// What `error` says, also when it is some other library's.
    pub fn of(error: &anyhow::Error) -> Self {
        match error.downcast_ref::<Self>() {
            Some(failure) => failure.clone(),
            None => Self::new("error", format!("{error:#}")),
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Failure {}

/// Print a failure to stderr in the output format the caller asked for.
pub fn report(output: Output, error: &anyhow::Error) {
    let failure = Failure::of(error);
    if output.is_text() {
        ui::fail(&failure.message);
        if let Some(hint) = &failure.hint {
            ui::detail(hint);
        }
    } else {
        eprintln!("{}", output.render(&json!({ "error": failure.to_json() })));
    }
}

/// End a command. A failure is printed here with its hint and exits with
/// code 1, because the binary's own handler prints only the message.
pub fn finish(output: Output, result: anyhow::Result<()>) -> anyhow::Result<()> {
    if let Err(error) = &result {
        report(output, error);
        std::process::exit(1);
    }
    result
}

/// Rows with aligned columns, a bold header and no trailing spaces.
pub fn table(header: &[&str], rows: &[Vec<String>]) {
    let mut widths: Vec<usize> = header.iter().map(|h| h.chars().count()).collect();
    for row in rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let line = |cells: Vec<&str>| {
        cells
            .iter()
            .zip(&widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect::<Vec<_>>()
            .join("  ")
            .trim_end()
            .to_owned()
    };
    println!("{}", ui::header(&line(header.to_vec())));
    for row in rows {
        println!("{}", line(row.iter().map(String::as_str).collect()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_keeps_its_hint_through_anyhow_and_foreign_errors_keep_their_causes() {
        let failure = Failure::new("not_found", "no agent helper").hint("push it first");
        let wrapped: anyhow::Error = failure.into();
        assert_eq!(
            Failure::of(&wrapped).to_json(),
            json!({ "code": "not_found", "message": "no agent helper",
                    "hint": "push it first" })
        );
        let foreign = anyhow::anyhow!("disk full").context("cannot write");
        assert_eq!(Failure::of(&foreign).message, "cannot write: disk full");
    }

    #[test]
    fn yaml_and_json_render_the_same_value() {
        let value = json!({ "id": "helper", "revision": 2 });
        assert_eq!(Output::Yaml.render(&value), "id: helper\nrevision: 2");
        let read: Value = serde_json::from_str(&Output::Json.render(&value)).unwrap();
        assert_eq!(read, value);
    }
}
