use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rustc-check-cfg=cfg(everruns_has_workspace_docs)");

    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR")?;
    let docs_dir = Path::new(&manifest_dir).join("../../docs");

    println!("cargo:rerun-if-changed={}", docs_dir.display());
    if docs_dir.is_dir() {
        println!("cargo:rustc-cfg=everruns_has_workspace_docs");
    }

    embed_platform_skills(Path::new(&manifest_dir))?;
    let mut files = Vec::new();
    if docs_dir.is_dir() {
        collect_files(&docs_dir, &mut files)?;
    }
    files.sort();
    // Decision: only text is embedded. `docs/` also holds ~57 MB of changelog
    // screenshots and videos that no reader of these mounts serves, so the
    // binary carries `.md` (Knowledge and Platform Chat) and `.mdx` (Platform
    // Chat only) and nothing else.
    let mut markdown = String::from("&[\n");
    let mut mdx = String::from("&[\n");
    for path in files {
        let target = match path.extension().and_then(|e| e.to_str()) {
            Some("md") => &mut markdown,
            Some("mdx") => &mut mdx,
            _ => continue,
        };
        let name = path
            .strip_prefix(&docs_dir)?
            .to_str()
            .ok_or("documentation path must be UTF-8")?;
        let text = fs::read_to_string(&path)?;
        target.push_str(&format!("({name:?},{text:?}),\n"));
    }
    markdown.push(']');
    mdx.push(']');
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("OUT_DIR is not set")?);
    fs::write(out_dir.join("knowledge_docs.rs"), markdown)?;
    fs::write(out_dir.join("platform_docs_mdx.rs"), mdx)?;
    Ok(())
}

/// Keep product skills in their authored tree, shared with the MCP catalog.
/// Like embedded docs, workspace skills are absent in standalone crate builds.
fn embed_platform_skills(manifest_dir: &Path) -> Result<(), Box<dyn Error>> {
    println!("cargo:rustc-check-cfg=cfg(everruns_has_workspace_skills)");
    let root = manifest_dir.join("../../skills");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut files = Vec::new();
    if root.is_dir() {
        println!("cargo:rustc-cfg=everruns_has_workspace_skills");
        // One product skill; its task guides are files under `references/`.
        let dir = root.join("everruns");
        assert!(
            dir.join("SKILL.md").is_file(),
            "missing platform skill: everruns"
        );
        collect_files(&dir, &mut files)?;
    }
    files.sort();
    let mut source = String::from("&[\n");
    for path in files {
        let relative = path
            .strip_prefix(&root)?
            .to_str()
            .ok_or("platform skill path must be UTF-8")?;
        let content = fs::read_to_string(&path)?;
        source.push_str(&format!("({relative:?}, {content:?}),\n"));
    }
    source.push_str("]\n");
    let out_dir = std::env::var_os("OUT_DIR").ok_or("OUT_DIR is not set")?;
    let out = PathBuf::from(out_dir).join("platform_skills.rs");
    fs::write(out, source)?;
    Ok(())
}

fn collect_files(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed={}", dir.display());
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        assert!(
            !kind.is_symlink(),
            "platform skill symlink: {}",
            path.display()
        );
        if kind.is_dir() {
            collect_files(&path, files)?;
        } else if kind.is_file() {
            files.push(path);
        }
    }
    Ok(())
}
