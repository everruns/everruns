// Plugin icon compilation: a bundled SVG becomes a data URL after a safety
// check; anything else falls back to the generic plugin icon.

use base64::Engine;

use super::file_set::PluginFileSet;
use super::manifest::PluginManifest;

pub(super) fn compile_icon(
    file_set: &PluginFileSet,
    manifest: &PluginManifest,
    warnings: &mut Vec<String>,
) -> Option<String> {
    let Some(path) = manifest.icon.as_deref() else {
        return Some("puzzle".to_string());
    };
    let path = path.trim().trim_start_matches("./");
    if path.is_empty()
        || path.starts_with('/')
        || path.contains("..")
        || path.contains("://")
        || path.starts_with("data:")
        || !path.to_ascii_lowercase().ends_with(".svg")
    {
        warnings.push(format!(
            "plugin manifest: icon '{path}' must be a relative path to a bundled SVG; using the plugin fallback"
        ));
        return Some("puzzle".to_string());
    }

    let Some(svg) = file_set.text_file(path) else {
        warnings.push(format!(
            "plugin manifest: icon '{path}' is missing or is not UTF-8; using the plugin fallback"
        ));
        return Some("puzzle".to_string());
    };
    if let Err(reason) = validate_plugin_svg(&svg) {
        warnings.push(format!(
            "plugin manifest: icon '{path}' is unsafe or malformed ({reason}); using the plugin fallback"
        ));
        return Some("puzzle".to_string());
    }

    let encoded = base64::engine::general_purpose::STANDARD.encode(svg.as_bytes());
    Some(format!("data:image/svg+xml;base64,{encoded}"))
}

fn validate_plugin_svg(svg: &str) -> Result<(), &'static str> {
    let trimmed = svg.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("<svg") || !lower.ends_with("</svg>") {
        return Err("expected an SVG root element");
    }

    // SVG is rendered in an <img>, but reject active/external content before
    // persisting it as a second defense against browser behavior changes.
    const FORBIDDEN: &[&str] = &[
        "<script",
        "<style",
        "<foreignobject",
        "<iframe",
        "<object",
        "<embed",
        "<image",
        "<use",
        "<!doctype",
        "<?xml",
        "href=",
        "src=",
        "url(",
        "javascript:",
        "data:",
        "@import",
    ];
    if FORBIDDEN.iter().any(|needle| lower.contains(needle)) {
        return Err("active or external content is not allowed");
    }
    if lower.contains(" on") || lower.contains("\non") || lower.contains("\ton") {
        return Err("event handler attributes are not allowed");
    }
    Ok(())
}
