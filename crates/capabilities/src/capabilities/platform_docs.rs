// Embedded Everruns documentation, mounted into the session filesystem by the
// `platform` capability.
//
// Decision: the repo-root `docs/` text is optionally embedded at compile time
// and served from memory as a virtual readonly mount at /docs. This gives the
// platform chat agent the product documentation without DB writes per session,
// while letting the crate build outside the workspace (where `docs/` is absent)
// with the mount simply missing.
//
// Decision: the mount rode the legacy `platform_management` capability until it
// was retired; it now belongs to `platform`, which is the capability Platform
// Chat actually carries.

#![cfg(all(feature = "embedded-platform-docs", everruns_has_workspace_docs))]

use everruns_core::capability_types::VirtualFileTree;
use std::sync::Arc;

/// `.mdx` pages of the workspace `docs/`; `.md` pages come from
/// [`crate::knowledge_docs::FILES`], so each page is embedded once. The build
/// script embeds text only, never the images and videos beside it.
const MDX_FILES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/platform_docs_mdx.rs"));

fn build_tree(base: &str) -> VirtualFileTree {
    let mut tree = VirtualFileTree::new();
    tree.insert_directory(base);
    for (relative, text) in crate::knowledge_docs::FILES.iter().chain(MDX_FILES) {
        let mut dir = base.to_string();
        let mut parts = relative.split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                tree.insert_text(format!("{dir}/{part}"), *text);
            } else {
                dir = format!("{dir}/{part}");
                tree.insert_directory(&dir);
            }
        }
    }
    tree
}

/// Lazily-initialized shared tree (built once on first access).
pub(super) fn docs_tree() -> Arc<VirtualFileTree> {
    use std::sync::OnceLock;
    static TREE: OnceLock<Arc<VirtualFileTree>> = OnceLock::new();
    TREE.get_or_init(|| Arc::new(build_tree("/docs"))).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docs_tree_contains_markdown_only() {
        let tree = docs_tree();
        assert!(tree.get("/docs/capabilities/platform.md").is_some());
        assert!(tree.get("/docs/index.mdx").is_some());
        assert!(tree.get("/docs/capabilities").is_some());
        assert!(tree.get("/docs/capabilities/citations-ui.png").is_none());
    }
}
