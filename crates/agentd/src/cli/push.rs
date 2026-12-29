//! `agentd push ./agents`: push every agent in a folder to an install
//! (`PUT /v1/agents/{id}`), the way a controller keeps its agents in git.
//!
//! Decisions:
//! - One file per agent; its name without the extension is the agent's id.
//!   JSON and YAML both read as the same agent definition.
//! - A folder holding `agent.toml` (or `agent.md`, `agent.yaml`,
//!   `agent.json`) is an agent package, read by the Framework's own loader:
//!   its `instructions_file`, `files/`, skills and avatar are inlined, as a
//!   package export does. The folder's name is the agent's id.
//! - A package's bundled agents (`team/<name>/`) are pushed as agents of
//!   their own, by their manifest name, and left out of the parent's
//!   definition (a shard never runs bundled agents in-process: `host.rs`).
//!   A session or a trigger can start them by id.
//! - Unchanged agents keep their revision (the install compares), so
//!   pushing the same folder twice changes nothing.
//! - `--prune` deletes the install's agents that have no file; without it
//!   nothing is ever deleted. Sessions already running keep their copy.

use std::path::Path;

use serde_json::Value;

/// What a push did to one agent.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Pushed {
    pub id: String,
    /// `created`, `updated`, `unchanged`, `deleted`.
    pub outcome: &'static str,
    pub revision: u64,
    /// What the install says will not work yet, such as a missing provider.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// The agent definitions in `dir`: (id, definition), by id.
pub fn read_dir(dir: &Path) -> anyhow::Result<Vec<(String, Value)>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            if PACKAGE_MANIFESTS.iter().any(|m| path.join(m).is_file()) {
                out.extend(read_package(&path)?);
            }
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        let text = match ext {
            "json" | "yaml" | "yml" => std::fs::read_to_string(&path)?,
            _ => continue,
        };
        let definition: Value = if ext == "json" {
            serde_json::from_str(&text)
        } else {
            serde_saphyr::from_str_with_options(
                &text,
                serde_saphyr::options! {
                    strict_booleans: true,
                    merge_keys: serde_saphyr::MergeKeyPolicy::AsOrdinary,
                    with_snippet: false,
                },
            )
            .map_err(|e| serde_json::Error::io(std::io::Error::other(e)))
        }
        .map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
        let id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_owned();
        anyhow::ensure!(
            crate::install::valid_name(&id),
            "{}: an agent id is letters, digits, `-`, `_`, `.`",
            path.display()
        );
        out.push((id, definition));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    if let Some(pair) = out.windows(2).find(|pair| pair[0].0 == pair[1].0) {
        anyhow::bail!("agent {} is defined twice in {}", pair[0].0, dir.display());
    }
    Ok(out)
}

/// The manifests that make a folder an agent package.
const PACKAGE_MANIFESTS: [&str; 5] = [
    "agent.toml",
    "agent.md",
    "agent.yaml",
    "agent.yml",
    "agent.json",
];

/// The agents of the package folder `path`: the package itself, by the
/// folder's name, then each bundled agent by its manifest name.
fn read_package(path: &Path) -> anyhow::Result<Vec<(String, Value)>> {
    let shown = path.display();
    let package =
        everruns::AgentPackage::load(path).map_err(|e| anyhow::anyhow!("{shown}: {e}"))?;
    let id = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_owned();
    let mut parent = definition(&package).map_err(|e| anyhow::anyhow!("{shown}: {e}"))?;
    if let Some(fields) = parent.as_object_mut() {
        fields.remove("agents");
    }
    let mut out = vec![(id, parent)];
    for member in package.manifest().agents.iter().cloned() {
        let name = member.name.clone();
        let package = everruns::AgentPackage::new(member)
            .map_err(|e| anyhow::anyhow!("{shown}/team/{name}: {e}"))?;
        out.push((
            name.clone(),
            definition(&package).map_err(|e| anyhow::anyhow!("{shown}/team/{name}: {e}"))?,
        ));
    }
    for (id, _) in &out {
        anyhow::ensure!(
            crate::install::valid_name(id),
            "{shown}: agent id {id:?} is not letters, digits, `-`, `_`, `.`"
        );
    }
    Ok(out)
}

/// A loaded package as the definition an install takes: its JSON export,
/// files and instructions inline.
fn definition(package: &everruns::AgentPackage) -> anyhow::Result<Value> {
    let text = package.to_string(everruns::PackageFormat::Json)?;
    Ok(serde_json::from_str(&text)?)
}

/// Push `dir` to the install at `url`.
pub async fn push(
    url: &str,
    api_key: Option<&str>,
    dir: &Path,
    prune: bool,
) -> anyhow::Result<Vec<Pushed>> {
    let agents = read_dir(dir)?;
    let http = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .read_timeout(std::time::Duration::from_secs(60))
        .build()
        .unwrap_or_default();
    let base = url.trim_end_matches('/');
    let auth = |request: reqwest::RequestBuilder| match api_key {
        Some(key) => request.bearer_auth(key),
        None => request,
    };
    let mut out = Vec::new();
    for (id, definition) in &agents {
        let response = auth(http.put(format!("{base}/v1/agents/{id}")))
            .json(definition)
            .send()
            .await?;
        let status = response.status();
        let body: Value = response.json().await.unwrap_or_default();
        anyhow::ensure!(status.is_success(), "agent {id}: {status} {body}");
        let revision = body["revision"].as_u64().unwrap_or(0);
        let outcome = match (body["changed"].as_bool(), revision) {
            (Some(false), _) => "unchanged",
            (_, 1) => "created",
            _ => "updated",
        };
        out.push(Pushed {
            id: id.clone(),
            outcome,
            revision,
            warnings: body["warnings"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|warning| warning.as_str().map(str::to_owned))
                .collect(),
        });
    }
    if prune {
        let listed: Value = auth(http.get(format!("{base}/v1/agents")))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        for entry in listed["data"].as_array().into_iter().flatten() {
            let id = entry["id"].as_str().unwrap_or_default();
            if id.is_empty() || agents.iter().any(|(a, _)| a == id) {
                continue;
            }
            auth(http.delete(format!("{base}/v1/agents/{id}")))
                .send()
                .await?
                .error_for_status()?;
            out.push(Pushed {
                id: id.to_owned(),
                outcome: "deleted",
                revision: entry["revision"].as_u64().unwrap_or(0),
                warnings: Vec::new(),
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_of_json_and_yaml_reads_as_agents_by_file_name() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("helper.json"),
            r#"{"name":"helper","instructions":"Help.","model":{"provider":"openai","model":"gpt-6.2-sol"}}"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("triage.yaml"),
            "name: triage\ninstructions: Sort it.\nmodel:\n  provider: openai\n  model: gpt-6-luna\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("README.md"), "not an agent").unwrap();
        let agents = read_dir(dir.path()).unwrap();
        let ids: Vec<&str> = agents.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, vec!["helper", "triage"]);
        assert_eq!(agents[1].1["model"]["model"], "gpt-6-luna");
    }

    #[test]
    fn a_package_folder_pushes_itself_and_each_team_member() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("housekeeping");
        let member = root.join("team/developer");
        std::fs::create_dir_all(&member).unwrap();
        std::fs::write(
            root.join("agent.toml"),
            r#"schema_version = 1
name = "housekeeping"
instructions_file = "instructions.md"

[model]
provider = "openai"
model = "gpt-6.2-sol"

[triggers.daily-run]
type = "schedule"

[triggers.daily-run.config]
cron_expression = "0 0 8 * * * *"
timezone = "America/Chicago"
message = "Run the daily goals."
"#,
        )
        .unwrap();
        std::fs::write(root.join("instructions.md"), "Keep main green.").unwrap();
        std::fs::write(
            member.join("agent.toml"),
            "schema_version = 1\nname = \"developer\"\ninstructions_file = \"instructions.md\"\n",
        )
        .unwrap();
        std::fs::write(member.join("instructions.md"), "Fix one pull request.").unwrap();
        // A folder that is not a package is passed over.
        std::fs::create_dir_all(dir.path().join("notes")).unwrap();

        let agents = read_dir(dir.path()).unwrap();
        let ids: Vec<&str> = agents.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, vec!["developer", "housekeeping"]);
        let (_, parent) = &agents[1];
        assert_eq!(parent["instructions"], "Keep main green.");
        assert!(parent.get("instructions_file").is_none(), "{parent}");
        assert!(
            parent
                .get("agents")
                .is_none_or(|a| a == &serde_json::json!([])),
            "{parent}"
        );
        assert_eq!(
            parent["triggers"]["daily-run"]["config"]["timezone"],
            "America/Chicago"
        );
        // What agentd takes at push: the definition parses and its trigger runs.
        crate::host::package(parent).unwrap();
        assert_eq!(crate::triggers::schedule_triggers(parent).unwrap().len(), 1);
        assert_eq!(agents[0].1["instructions"], "Fix one pull request.");

        // The same id twice is refused.
        std::fs::write(
            dir.path().join("developer.json"),
            r#"{"name":"developer","instructions":"x"}"#,
        )
        .unwrap();
        assert!(
            read_dir(dir.path())
                .unwrap_err()
                .to_string()
                .contains("twice")
        );
    }
}
