//! Local plugin loading through the Framework API.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use everruns_contracts::plugin_capability_id;
use everruns_core::capability_types::VirtualFileTree;
use everruns_core::host::virtual_files::TreeFiles;
use everruns_core::plugins::{PluginFileSet, compile_plugin};
use everruns_core::{DeclarativeCapabilityDefinition, SKILLS_DISCOVERY_PATH, reconstruct_skill_md};

/// Failure while reading or compiling a local plugin directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginError {
    path: PathBuf,
    message: String,
}

impl PluginError {
    /// Plugin directory that failed to load.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "plugin {}: {}", self.path.display(), self.message)
    }
}

impl std::error::Error for PluginError {}

pub(crate) struct LoadedPlugin {
    pub capability: crate::CapabilitySpec,
    pub warnings: Vec<String>,
}

type FileMount = (
    String,
    Arc<dyn everruns_core::session_files::SessionFileSystem>,
    String,
);

/// The skills `capabilities`' plugins bring, each where the `skills` capability
/// looks for it.
///
/// Decision: read-only mounts from memory, not files written into the
/// workspace. A workspace can be the user's own directory, and its policy may
/// not let anything write there.
pub(crate) fn skill_mounts(capabilities: &[crate::CapabilityRef]) -> Vec<FileMount> {
    let mut mounts = Vec::new();
    for capability in capabilities {
        if !everruns_contracts::is_plugin_capability(capability.capability_id()) {
            continue;
        }
        let Ok(definition) = serde_json::from_value::<DeclarativeCapabilityDefinition>(
            capability.config_value().clone(),
        ) else {
            continue;
        };
        for skill in &definition.skills {
            let root = format!("{SKILLS_DISCOVERY_PATH}/{}", skill.name);
            let mut tree = VirtualFileTree::new();
            tree.insert_directory(root.clone());
            tree.insert_text(
                format!("{root}/SKILL.md"),
                reconstruct_skill_md(
                    &skill.name,
                    &skill.description,
                    &skill.instructions,
                    skill.user_invocable,
                    skill.disable_model_invocation,
                ),
            );
            for file in &skill.files {
                tree.insert_text(format!("{root}/{}", file.path), file.content.clone());
            }
            let files = Arc::new(TreeFiles::new(Arc::new(tree)));
            // Both spellings a tool uses.
            for point in [root.clone(), format!("/workspace{root}")] {
                mounts.push((point, files.clone() as _, root.clone()));
            }
        }
    }
    mounts
}

pub(crate) fn load(path: &Path) -> Result<LoadedPlugin, PluginError> {
    // THREAT[TM-PLUGIN-004] / THREAT[TM-PLUGIN-005]: the shared loader rejects
    // traversal and symlinks, enforces file/byte limits, and compiles data-only
    // content.
    let files = PluginFileSet::from_dir(path).map_err(|message| PluginError {
        path: path.to_path_buf(),
        message,
    })?;
    let compiled = compile_plugin(&files).map_err(|message| PluginError {
        path: path.to_path_buf(),
        message,
    })?;
    let capability_id = plugin_capability_id(&compiled.definition.name);
    let config = serde_json::to_value(&compiled.definition).map_err(|error| PluginError {
        path: path.to_path_buf(),
        message: error.to_string(),
    })?;
    Ok(LoadedPlugin {
        capability: crate::CapabilityRef::new(capability_id)
            .config(config)
            .into(),
        warnings: compiled.warnings,
    })
}
