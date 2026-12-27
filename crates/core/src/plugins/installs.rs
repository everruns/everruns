//! Capabilities a plugin installs (`extensions["com.everruns"].capabilities`).

use super::PluginManifest;

/// `extensions["com.everruns"].capabilities`: built-in capabilities the
/// plugin turns on, each `{"ref": "...", "config": {...}}` (a bare string is
/// accepted as a ref with no config).
///
/// Decision (harness model, 2026-12-18): a plugin is how anything that is not
/// MCP, skills or hooks reaches an agent, for example image generation. A bad
/// entry is dropped with a warning; the rest of the plugin still installs.
/// Whether a ref exists and accepts its config is checked by the installing
/// host, which owns the registry.
pub(super) fn compile_installs(
    manifest: &PluginManifest,
    warnings: &mut Vec<String>,
) -> Vec<everruns_contracts::runtime::capabilities::InstalledCapability> {
    use everruns_contracts::runtime::capabilities::{
        InstalledCapability, MAX_INSTALLED_CAPABILITIES, validate_installs,
    };
    let Some(entries) = manifest
        .extensions
        .get(super::EVERRUNS_EXTENSION)
        .and_then(|extension| extension.get("capabilities"))
    else {
        return Vec::new();
    };
    let Some(entries) = entries.as_array() else {
        warnings.push("com.everruns capabilities must be an array; ignored".to_string());
        return Vec::new();
    };
    let mut installs: Vec<InstalledCapability> = Vec::new();
    for entry in entries {
        let parsed = match entry {
            serde_json::Value::String(id) => Ok(InstalledCapability {
                capability_ref: id.clone(),
                config: serde_json::json!({}),
            }),
            other => serde_json::from_value::<InstalledCapability>(other.clone())
                .map_err(|error| error.to_string()),
        };
        let candidate = match parsed {
            Ok(candidate) => candidate,
            Err(error) => {
                warnings.push(format!("com.everruns capabilities entry ignored: {error}"));
                continue;
            }
        };
        let mut trial = installs.clone();
        trial.push(candidate.clone());
        if installs.len() >= MAX_INSTALLED_CAPABILITIES {
            warnings.push(format!(
                "com.everruns capabilities: more than {MAX_INSTALLED_CAPABILITIES} entries; '{}' ignored",
                candidate.capability_ref
            ));
            continue;
        }
        match validate_installs(&trial) {
            Ok(()) => installs = trial,
            Err(error) => warnings.push(format!("com.everruns {error}; ignored")),
        }
    }
    installs
}

#[cfg(test)]
mod tests {
    use super::super::{PluginFileSet, compile_plugin};

    #[test]
    fn plugin_installs_builtin_capabilities_and_drops_bad_entries() {
        let mut files = std::collections::BTreeMap::new();
        files.insert(
            "plugin.json".to_string(),
            serde_json::json!({
                "$schema": "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json",
                "name": "image-generation",
                "description": "Generate images",
                "extensions": {"com.everruns": {
                    "environment": "conversation",
                    "capabilities": [
                        {"ref": "image_generation", "config": {"model": "org_default"}},
                        "web_fetch",
                        {"ref": "plugin:other"},
                        {"ref": "image_generation"},
                        {"config": {}}
                    ]
                }}
            })
            .to_string()
            .into_bytes(),
        );
        files.insert(
            "skills/draw/SKILL.md".to_string(),
            b"---\nname: draw\ndescription: Draw a picture\n---\nDraw.".to_vec(),
        );
        let file_set = PluginFileSet::from_map("image-generation", files).unwrap();

        let compiled = compile_plugin(&file_set).expect("plugin compiles");

        let refs: Vec<_> = compiled
            .definition
            .installs
            .iter()
            .map(|entry| entry.capability_ref.as_str())
            .collect();
        assert_eq!(refs, ["image_generation", "web_fetch"]);
        assert_eq!(
            compiled.definition.installs[0].config,
            serde_json::json!({"model": "org_default"})
        );
        assert_eq!(
            compiled
                .warnings
                .iter()
                .filter(|w| w.contains("com.everruns"))
                .count(),
            3,
            "{:?}",
            compiled.warnings
        );
    }
}
