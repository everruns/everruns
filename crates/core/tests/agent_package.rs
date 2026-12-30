#![allow(clippy::unwrap_used, clippy::expect_used)]
use everruns_core::agent_package::{AgentPackage, Format};

#[test]
fn localizations_survive_every_agent_file_format_and_zip() {
    let original = AgentPackage::parse(r#"{
      "schema_version":1,"name":"support","display_name":"Support","instructions":"Help customers.",
      "localizations":{"uk_UA":{"display_name":"Підтримка"},"uk":{"description":"Допомога клієнтам"},"de":{"display_name":"Kundensupport"},"fr":{"display_name":"Assistance"},"es":{"display_name":"Asistencia"},"zh_CN":{"display_name":"客户支持"},"en_GB":{"display_name":"Customer support"}}
    }"#, Format::Json).unwrap();
    for format in [Format::Markdown, Format::Toml, Format::Yaml, Format::Json] {
        let text = original.to_string(format).unwrap();
        let restored = AgentPackage::parse(&text, format).unwrap();
        assert!(
            original.diff(&restored).unwrap().is_empty(),
            "{format:?}: {text}"
        );
        assert_eq!(restored.manifest.name, "support");
        assert_eq!(
            restored
                .manifest
                .localizations
                .resolve("UK-ua", |entry| entry.display_name.as_deref()),
            Some("Підтримка")
        );
        assert_eq!(
            restored
                .manifest
                .localizations
                .resolve("de-DE", |entry| entry.display_name.as_deref()),
            Some("Kundensupport")
        );
        for (locale, expected) in [
            ("fr-CA", "Assistance"),
            ("es-MX", "Asistencia"),
            ("zh-CN", "客户支持"),
            ("en-GB", "Customer support"),
        ] {
            assert_eq!(
                restored
                    .manifest
                    .localizations
                    .resolve(locale, |entry| entry.display_name.as_deref()),
                Some(expected)
            );
        }
    }
    let restored = AgentPackage::from_zip(&original.to_zip().unwrap()).unwrap();
    assert!(original.diff(&restored).unwrap().is_empty());
    let mut changed = restored;
    changed
        .manifest
        .localizations
        .0
        .get_mut("de")
        .unwrap()
        .display_name = Some("Hilfe".into());
    let diff = original.diff(&changed).unwrap();
    assert_eq!(diff.len(), 1);
    assert_eq!(diff[0].path, "/localizations/de/display_name");
}

#[test]
fn legacy_markdown_keeps_prompt_and_capability_config() {
    let package = AgentPackage::parse(
        "---\nname: Dad Jokes\ncapabilities:\n  - current_time\n---\nTell a joke.\n",
        Format::Markdown,
    )
    .unwrap();
    assert_eq!(package.manifest.name, "dad-jokes");
    assert_eq!(package.manifest.instructions, "Tell a joke.\n");
    assert_eq!(
        package.manifest.capabilities[0].capability_id(),
        "current_time"
    );
    assert!(
        !package
            .to_string(Format::Markdown)
            .unwrap()
            .contains("instructions")
    );
}

#[test]
fn malformed_documents_and_unknown_fields_do_not_become_prompts() {
    for text in [
        "{ broken",
        "---\nname: [\n---\nHi",
        "schema_version = 1\nname = 'test'\ninstructions = 'Hi'\nmax_iteratons = 2",
    ] {
        assert!(AgentPackage::parse(text, Format::Auto).is_err(), "{text}");
    }
    assert!(
        AgentPackage::parse(
            "schema_version = 9\nname = 'test'\ninstructions = 'Hi'",
            Format::Toml
        )
        .is_err()
    );
    assert!(
        AgentPackage::parse(
            "name: test\ninstructions: One\nsystem_prompt: Two",
            Format::Yaml
        )
        .is_err()
    );
}

#[test]
fn id_free_export_and_all_formats_round_trip() {
    let package = AgentPackage::parse(r#"{"name":"test","instructions":"Line one\nLine two\n","max_iterations":7,"parallel_tool_calls":false,"capabilities":[{"ref":"current_time","config":{}}],"initial_files":[{"path":"/notes.txt","content":"hello","is_readonly":true}],"mcpServers":{"docs":{"type":"http","url":"https://example.org/mcp"}}}"#, Format::Json).unwrap();
    for format in [Format::Markdown, Format::Json, Format::Yaml, Format::Toml] {
        let text = package.to_string(format).unwrap();
        assert!(!text.contains("system_prompt"));
        assert!(!text.contains("\"id\""));
        let restored = AgentPackage::parse(&text, format).unwrap();
        assert!(
            package.diff(&restored).unwrap().is_empty(),
            "{format:?}: {text}"
        );
    }
}

#[test]
fn mcp_connect_in_chat_round_trips_and_rejects_unknown_values() {
    let package = AgentPackage::parse(r#"{"name":"test","instructions":"Hi","mcpServers":{"github":{"use":"catalog:github","actsAs":"user","connectInChat":"never"}}}"#, Format::Json).unwrap();
    for format in [Format::Markdown, Format::Json, Format::Yaml, Format::Toml] {
        let text = package.to_string(format).unwrap();
        assert!(text.contains("connectInChat"), "{format:?}: {text}");
        let restored = AgentPackage::parse(&text, format).unwrap();
        assert!(package.diff(&restored).unwrap().is_empty(), "{format:?}");
    }
    assert!(
        AgentPackage::parse(r#"{"name":"test","instructions":"Hi","mcpServers":{"github":{"use":"catalog:github","connectInChat":"sometimes"}}}"#, Format::Json)
            .is_err()
    );
}

#[test]
fn mcp_deferred_round_trips_and_defaults_off() {
    let package = AgentPackage::parse(r#"{"name":"test","instructions":"Hi","mcpServers":{"linear":{"use":"catalog:linear","deferred":true}}}"#, Format::Json).unwrap();
    for format in [Format::Markdown, Format::Json, Format::Yaml, Format::Toml] {
        let text = package.to_string(format).unwrap();
        assert!(text.contains("deferred"), "{format:?}: {text}");
        let restored = AgentPackage::parse(&text, format).unwrap();
        assert!(package.diff(&restored).unwrap().is_empty(), "{format:?}");
    }
    let eager = AgentPackage::parse(
        r#"{"name":"test","instructions":"Hi","mcpServers":{"linear":{"use":"catalog:linear"}}}"#,
        Format::Json,
    )
    .unwrap();
    assert!(!eager.to_string(Format::Json).unwrap().contains("deferred"));
}

#[test]
fn folder_zip_and_export_preserve_binary_assets_and_entire_skills() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("skills/investigate/scripts")).unwrap();
    std::fs::create_dir_all(root.path().join("files")).unwrap();
    std::fs::write(
        root.path().join("agent.toml"),
        "schema_version = 1\nname = 'test'\n",
    )
    .unwrap();
    std::fs::write(root.path().join("instructions.md"), "Investigate.\n").unwrap();
    std::fs::write(
        root.path().join("skills/investigate/SKILL.md"),
        "---\nname: investigate\ndescription: Investigate issues\n---\nRead scripts/check.py",
    )
    .unwrap();
    std::fs::write(
        root.path().join("skills/investigate/scripts/check.py"),
        "print('ok')",
    )
    .unwrap();
    std::fs::write(root.path().join("files/sample.bin"), [0, 255, 10]).unwrap();
    let package = AgentPackage::load(root.path()).unwrap();
    let from_manifest = AgentPackage::load(root.path().join("agent.toml")).unwrap();
    assert!(package.diff(&from_manifest).unwrap().is_empty());
    assert_eq!(package.files().unwrap().len(), 3);
    assert!(package.files().unwrap().iter().all(|f| f.is_readonly));
    assert!(
        package
            .files()
            .unwrap()
            .iter()
            .any(|f| f.path == "/.agents/skills/investigate/scripts/check.py")
    );
    let archive = package.to_zip().unwrap();
    assert!(
        package
            .diff(&AgentPackage::from_zip(&archive).unwrap())
            .unwrap()
            .is_empty()
    );
    let destination = tempfile::tempdir().unwrap();
    package.write_folder(destination.path()).unwrap();
    assert!(
        package
            .diff(&AgentPackage::load(destination.path()).unwrap())
            .unwrap()
            .is_empty()
    );
    assert!(
        package.write_folder(destination.path()).is_err(),
        "existing files must not be overwritten"
    );
}

#[test]
fn semantic_diff_ignores_order_and_shows_changed_files_without_contents() {
    let left = AgentPackage::parse(r#"{"name":"test","instructions":"Hi","tags":["a","b"],"initial_files":[{"path":"/a","content":"secret-looking-data"}]}"#, Format::Json).unwrap();
    let right = AgentPackage::parse(r#"{"name":"test","instructions":"Hi","tags":["b","a"],"initial_files":[{"path":"/a","content":"changed"}]}"#, Format::Json).unwrap();
    let diff = left.diff(&right).unwrap();
    assert_eq!(diff.len(), 1);
    assert!(diff[0].path.contains("files"));
    assert!(
        !serde_json::to_string(&diff)
            .unwrap()
            .contains("secret-looking-data")
    );
}

#[test]
fn invalid_paths_duplicate_assets_and_unresolved_sources_fail() {
    for files in [
        r#"[{"path":"../outside","content":"x"}]"#,
        r#"[{"path":"/a","content":"x"},{"path":"/workspace/a","content":"y"}]"#,
        r#"[{"path":"/a","content":"!","encoding":"base64"}]"#,
    ] {
        assert!(
            AgentPackage::parse(
                &format!(r#"{{"name":"test","instructions":"Hi","initial_files":{files}}}"#),
                Format::Json
            )
            .is_err()
        );
    }
    let package = AgentPackage::parse(
        "name: test\ninstructions: Hi\ninitial_files: ['files/**']",
        Format::Yaml,
    )
    .unwrap();
    assert!(package.files().is_err());
}

#[test]
fn channel_descriptions_validate_and_default_to_disabled() {
    let package = AgentPackage::parse(
        "schema_version = 1\nname = 'test'\ninstructions = 'Hi'\n[channels.chat]\ntype = 'ag_ui'\n",
        Format::Toml,
    )
    .unwrap();
    assert!(!package.manifest.channels["chat"].enabled);
    let enabled = AgentPackage::parse(
        "name = 'test'\ninstructions = 'Hi'\n[channels.chat]\ntype = 'ag_ui'\nenabled = true",
        Format::Toml,
    )
    .unwrap();
    assert!(enabled.manifest.channels["chat"].enabled);

    for extra in [
        "type = 'typo'",
        "type = 'ag_ui'\n[channels.chat.config]\ntoken = 'secret'",
    ] {
        assert!(
            AgentPackage::parse(
                &format!("name = 'test'\ninstructions = 'Hi'\n[channels.chat]\n{extra}"),
                Format::Toml
            )
            .is_err()
        );
    }
}

#[test]
fn credential_bindings_and_nested_unknown_fields_validate() {
    for extra in [
        r#""initial_files":[{"path":"/x","content":"x","readonly":false}]"#,
        r#""capabilities":[{"ref":"current_time","confgi":{}}]"#,
        r#""model":{"provider":"openai","model":"test","api_key":"secret"}"#,
        r#""network_access":{"blockd":["169.254.169.254"]}"#,
        r#""tools":[{"type":"client_side","name":"ping","description":"x","parameters":{"type":"object"},"polciy":"requires_approval"}]"#,
        r#""mcpServers":{"docs":{"url":"https://example.org/mcp","heders":{}}}"#,
        r#""mcpServers":{"docs":{"url":"https://user:password@example.org/mcp"}}"#,
        r#""mcpServers":{"docs":{"url":"https://example.org/mcp?api_key=secret"}}"#,
        r#""mcpServers":{"docs":{"url":"https://example.org/mcp","headers":{"Authorization":"secret"}}}"#,
    ] {
        assert!(
            AgentPackage::parse(
                &format!(r#"{{"name":"test","instructions":"Hi",{extra}}}"#),
                Format::Json
            )
            .is_err(),
            "{extra}"
        );
    }
    let package = AgentPackage::parse(r#"{"name":"test","instructions":"Hi","mcpServers":{"docs":{"url":"https://example.org/mcp","headers":{"Authorization":"${DOCS_TOKEN}"}}}}"#, Format::Json).unwrap();
    assert!(package.bind_mcp(|_| None).is_err());
    assert_eq!(
        package
            .bind_mcp(|name| (name == "DOCS_TOKEN").then(|| "Bearer token".into()))
            .unwrap()["docs"]
            .headers["Authorization"],
        "Bearer token"
    );
    assert!(
        package
            .to_string(Format::Json)
            .unwrap()
            .contains("${DOCS_TOKEN}")
    );
}

#[test]
fn archives_reject_traversal_symlinks_and_expansion_bombs() {
    use std::io::{Cursor, Write};
    for (path, content) in [
        ("../agent.toml", vec![b'x']),
        ("large.bin", vec![b'x'; 1024 * 1024 + 1]),
    ] {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file(path, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(&content).unwrap();
        assert!(AgentPackage::from_zip(&writer.finish().unwrap().into_inner()).is_err());
    }
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .add_symlink(
            "agent.toml",
            "../outside",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
    assert!(AgentPackage::from_zip(&writer.finish().unwrap().into_inner()).is_err());
}

#[cfg(unix)]
#[test]
fn ancestor_symlinks_cannot_escape_source_or_instructions() {
    let package = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), "secret").unwrap();
    std::os::unix::fs::symlink(outside.path(), package.path().join("link")).unwrap();
    for definition in [
        "name = 'test'\ninstructions = 'Hi'\ninitial_files = ['link/secret.txt']",
        "name = 'test'\ninstructions_file = 'link/secret.txt'",
    ] {
        std::fs::write(package.path().join("agent.toml"), definition).unwrap();
        assert!(AgentPackage::load(package.path()).is_err());
    }
}

#[test]
fn malformed_skills_and_tool_definitions_fail_validation() {
    for extra in [
        r#""tools":[{"type":"client_side","name":"bad name","description":"x","parameters":{}}]"#,
        r#""tools":[{"type":"builtin","name":"ping","description":"x","parameters":{"type":"object"}}]"#,
        r#""initial_files":[{"path":"/.agents/skills/check/SKILL.md","content":"No frontmatter"}]"#,
    ] {
        assert!(
            AgentPackage::parse(
                &format!(r#"{{"name":"test","instructions":"Hi",{extra}}}"#),
                Format::Json
            )
            .is_err(),
            "{extra}"
        );
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("agent.toml"),
        "name = 'test'\ninstructions = 'Hi'",
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("skills/check/scripts")).unwrap();
    std::fs::write(
        dir.path().join("skills/check/scripts/check.py"),
        "print('check')",
    )
    .unwrap();
    assert!(
        AgentPackage::load(dir.path())
            .unwrap_err()
            .to_string()
            .contains("requires SKILL.md")
    );
}

#[test]
fn hidden_inline_files_round_trip_without_reading_hidden_host_files() {
    let package = AgentPackage::parse(
        r#"{"name":"test","instructions":"Hi","initial_files":[{"path":"/.env","content":"EXAMPLE=value","is_readonly":false}]}"#,
        Format::Json,
    ).unwrap();
    let entries = package.folder_entries().unwrap();
    assert!(!entries.contains_key("files/.env"));
    let restored = AgentPackage::from_zip(&package.to_zip().unwrap()).unwrap();
    assert!(package.diff(&restored).unwrap().is_empty());
    let dir = tempfile::tempdir().unwrap();
    package.write_folder(dir.path()).unwrap();
    assert!(
        package
            .diff(&AgentPackage::load(dir.path()).unwrap())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn folder_collection_uses_the_cli_hidden_file_policy() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("agent.toml"),
        "name = 'test'\ninstructions = 'Hi'",
    )
    .unwrap();
    std::fs::create_dir(dir.path().join("files")).unwrap();
    for (path, content) in [
        (".gitignore", "target/"),
        (".editorconfig", "root = true"),
        (".env", "TOKEN=secret"),
    ] {
        std::fs::write(dir.path().join("files").join(path), content).unwrap();
    }
    let package = AgentPackage::load(dir.path()).unwrap();
    let files = package.files().unwrap();
    assert_eq!(files.len(), 2);
    assert!(files.iter().any(|file| file.path == "/.gitignore"));
    assert!(files.iter().any(|file| file.path == "/.editorconfig"));
    assert!(
        package
            .diff(&AgentPackage::from_zip(&package.to_zip().unwrap()).unwrap())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn instructions_cannot_read_hidden_credentials_from_the_host() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".env"), "TOKEN=secret").unwrap();
    std::fs::write(
        dir.path().join("agent.toml"),
        "name = 'test'\ninstructions_file = '.env'",
    )
    .unwrap();
    let error = AgentPackage::load(dir.path()).unwrap_err().to_string();
    assert!(
        error.contains("instructions_file") && error.contains("credential"),
        "{error}"
    );
}

#[test]
fn empty_directory_trees_have_bounded_nesting() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("agent.toml"),
        "name = 'deep'\ninstructions = 'Hello'",
    )
    .unwrap();
    let mut dir = root.path().join("files");
    for _ in 0..35 {
        dir = dir.join("nested");
    }
    std::fs::create_dir_all(&dir).unwrap();
    assert!(
        AgentPackage::load(root.path())
            .unwrap_err()
            .to_string()
            .contains("nesting")
    );
}

#[test]
fn folder_text_exports_preserve_embedded_skill_frontmatter() {
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/agents/triage");
    let package = AgentPackage::load(root).unwrap();
    for format in [Format::Markdown, Format::Yaml, Format::Toml, Format::Json] {
        let text = package.to_string(format).unwrap();
        let restored = AgentPackage::parse(&text, format).unwrap();
        assert!(package.diff(&restored).unwrap().is_empty(), "{format:?}");
    }
}

#[test]
fn channel_resource_fanout_is_bounded() {
    let channels = (0..33)
        .map(|i| (format!("chat-{i}"), serde_json::json!({"type":"ag_ui"})))
        .collect::<serde_json::Map<_, _>>();
    let text = serde_json::json!({"name":"bounded","instructions":"Hello","channels":channels})
        .to_string();
    let error = AgentPackage::parse(&text, Format::Json).unwrap_err();
    assert!(error.0.iter().any(|d| d.path == "channels"));
}

#[test]
fn root_layout_preserves_paths_without_collecting_the_project() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    std::fs::create_dir_all(dir.path().join(".agents/skills/check/scripts")).unwrap();
    std::fs::write(
        dir.path().join("agent.toml"),
        "name = 'root-agent'\ninstructions_file = 'instructions.md'\nfiles = ['data/**']",
    )
    .unwrap();
    std::fs::write(dir.path().join("instructions.md"), "Use the data").unwrap();
    std::fs::write(dir.path().join("data/input.csv"), "value\n42").unwrap();
    std::fs::write(dir.path().join("unselected.txt"), "do not package").unwrap();
    std::fs::write(
        dir.path().join(".agents/skills/check/SKILL.md"),
        "---\nname: check\ndescription: Check data\n---\nCheck the data.",
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".agents/skills/check/scripts/check.py"),
        "print(42)",
    )
    .unwrap();
    let package = AgentPackage::load(dir.path().join("agent.toml")).unwrap();
    let paths: Vec<_> = package
        .files()
        .unwrap()
        .into_iter()
        .map(|f| f.path)
        .collect();
    assert_eq!(
        paths,
        [
            "/data/input.csv",
            "/.agents/skills/check/SKILL.md",
            "/.agents/skills/check/scripts/check.py"
        ]
    );
    let entries = package.folder_entries().unwrap();
    assert!(entries.contains_key("data/input.csv"));
    assert!(entries.contains_key(".agents/skills/check/scripts/check.py"));
    assert!(!entries.contains_key("unselected.txt"));
    assert!(
        !entries
            .keys()
            .any(|p| p.starts_with("files/") || p.starts_with("skills/"))
    );
    let manifest = std::str::from_utf8(&entries["agent.toml"]).unwrap();
    assert!(manifest.contains("files"));
    assert!(!manifest.contains("initial_files"));
    assert!(!manifest.contains("path ="));
    let restored = AgentPackage::from_zip(&package.to_zip().unwrap()).unwrap();
    assert!(package.diff(&restored).unwrap().is_empty());
}

#[test]
fn explicit_empty_files_does_not_discover_legacy_files() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("files")).unwrap();
    std::fs::write(dir.path().join("files/unselected.txt"), "do not package").unwrap();
    std::fs::write(
        dir.path().join("agent.toml"),
        "name = 'empty'\ninstructions = 'Hi'\nfiles = []",
    )
    .unwrap();
    assert!(
        AgentPackage::load(dir.path())
            .unwrap()
            .files()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn files_alias_and_diff_use_relative_portable_paths() {
    let legacy = AgentPackage::parse(r#"{"name":"test","instructions":"Hi","initial_files":[{"path":"/workspace/data/a","content":"old"}]}"#, Format::Json).unwrap();
    let current = AgentPackage::parse(
        r#"{"name":"test","instructions":"Hi","files":[{"path":"data/a","content":"new"}]}"#,
        Format::Json,
    )
    .unwrap();
    let text = current.to_string(Format::Json).unwrap();
    assert!(text.contains("\"files\""));
    assert!(!text.contains("initial_files"));
    let changes = legacy.diff(&current).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].path, "/files/data~1a");
    assert!(
        AgentPackage::parse(
            r#"{"name":"test","instructions":"Hi","files":[],"initial_files":[]}"#,
            Format::Json
        )
        .is_err()
    );
}

#[test]
fn root_export_preserves_files_colliding_with_authoring_metadata() {
    let package = AgentPackage::parse(r#"{"name":"test","instructions":"Hi","files":[{"path":"agent.toml","content":"runtime config"},{"path":"instructions.md","content":"runtime notes"},{"path":"agent.json","content":"{}"}]}"#, Format::Json).unwrap();
    let entries = package.folder_entries().unwrap();
    assert_eq!(entries["instructions.md"], b"Hi");
    assert!(!entries.contains_key("agent.json"));
    assert!(
        package
            .diff(&AgentPackage::from_zip(&package.to_zip().unwrap()).unwrap())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn ambiguous_skill_roots_require_explicit_selection() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("agent.toml"),
        "name = 'test'\ninstructions = 'Hi'",
    )
    .unwrap();
    for root in ["skills", ".agents/skills"] {
        std::fs::create_dir_all(dir.path().join(root).join("check")).unwrap();
        std::fs::write(
            dir.path().join(root).join("check/SKILL.md"),
            "---\nname: check\ndescription: Check\n---\nCheck.",
        )
        .unwrap();
    }
    assert!(
        AgentPackage::load(dir.path())
            .unwrap_err()
            .to_string()
            .contains("declare skills explicitly")
    );
    std::fs::write(
        dir.path().join("agent.toml"),
        "name = 'test'\ninstructions = 'Hi'\nskills = ['.agents/skills']",
    )
    .unwrap();
    assert_eq!(
        AgentPackage::load(dir.path())
            .unwrap()
            .files()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn virtual_folder_selection_reads_only_referenced_assets() {
    let package = AgentPackage::parse(
        "name = 'test'\ninstructions = 'Hi'\nfiles = ['data/*.csv']",
        Format::Toml,
    )
    .unwrap();
    let selected = package
        .referenced_paths([
            "agent.toml",
            "data/input.csv",
            "data/unselected.bin",
            "unselected.txt",
            ".env",
        ])
        .unwrap();
    assert_eq!(selected.into_iter().collect::<Vec<_>>(), ["data/input.csv"]);
    assert!(AgentPackage::parse(r#"{"name":"test","instructions":"Hi","files":[{"path":"a","content":"x"},{"path":"a/b","content":"y"}]}"#, Format::Json).unwrap_err().to_string().contains("parent file"));
}

#[test]
fn native_globs_do_not_read_unselected_large_siblings() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("data")).unwrap();
    std::fs::write(
        dir.path().join("agent.toml"),
        "name = 'test'\ninstructions = 'Hi'\nfiles = ['data/*.csv']",
    )
    .unwrap();
    std::fs::write(dir.path().join("data/input.csv"), "42").unwrap();
    std::fs::write(
        dir.path().join("data/unselected.bin"),
        vec![0; 1024 * 1024 + 1],
    )
    .unwrap();
    assert_eq!(
        AgentPackage::load(dir.path())
            .unwrap()
            .files()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn explicitly_selected_manifest_does_not_overwrite_other_manifest_assets() {
    let entries = std::collections::BTreeMap::from([
        (
            "support.toml".into(),
            b"schema_version=1\nname='support'\ninstructions='Help'\nfiles=['agent.toml']".to_vec(),
        ),
        (
            "agent.toml".into(),
            b"This is a runtime asset, not the selected manifest".to_vec(),
        ),
    ]);
    let package = AgentPackage::from_manifest_entries(entries, "support.toml").unwrap();
    assert_eq!(package.manifest.name, "support");
    assert_eq!(
        package.files().unwrap()[0].content,
        "This is a runtime asset, not the selected manifest"
    );
}

#[test]
fn yaml_preserves_scalar_types_aliases_and_literal_merge_keys() {
    let text = "name: test\ninstructions: Hi\ncapabilities:\n  - ref: current_time\n    config:\n      enabled: true\n      country: NO\n      switch: off\n      original: &value [one, two]\n      copy: *value\n      merged: {<<: {key: value}}\n";
    let package = AgentPackage::parse(text, Format::Yaml).unwrap();
    let exported: serde_json::Value =
        serde_json::from_str(&package.to_string(Format::Json).unwrap()).unwrap();
    let config = &exported["capabilities"][0]["config"];
    assert_eq!(config["enabled"], true);
    assert_eq!(config["country"], "NO");
    assert_eq!(config["switch"], "off");
    assert_eq!(config["copy"], config["original"]);
    assert_eq!(config["merged"]["<<"]["key"], "value");
    assert!(config["merged"].get("key").is_none());
}

#[test]
fn yaml_and_markdown_frontmatter_reject_excessive_nesting() {
    let nested = format!("{}0{}", "[".repeat(70), "]".repeat(70));
    let text = format!(
        "name: test\ninstructions: Hi\ncapabilities:\n  - ref: current_time\n    config: {{nested: {nested}}}\n"
    );
    assert!(AgentPackage::parse(&text, Format::Yaml).is_err());
    assert!(AgentPackage::parse(&format!("---\n{text}---\nHi"), Format::Markdown).is_err());
}

#[test]
fn bundled_agents_load_from_folders_and_round_trip_through_zip_folder_and_text() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    std::fs::create_dir_all(dir.join("team/implement/files")).unwrap();
    std::fs::write(
        dir.join("agent.toml"),
        "schema_version = 1\nname = 'factory'\nmembers = ['everruns-review']\n",
    )
    .unwrap();
    std::fs::write(dir.join("instructions.md"), "Run the factory.\n").unwrap();
    std::fs::write(
        dir.join("team/triage.md"),
        "---\nname: everruns-triage\ndescription: Scopes problems.\n---\nReproduce it.\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("team/implement/agent.toml"),
        "schema_version = 1\nname = 'everruns-implement'\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("team/implement/instructions.md"),
        "Implement it.\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("team/implement/files/notes.md"),
        "Branch per change.\n",
    )
    .unwrap();

    let package = AgentPackage::load(dir).unwrap();
    let names: Vec<_> = package
        .manifest
        .agents
        .iter()
        .map(|a| a.name.as_str())
        .collect();
    assert_eq!(names, ["everruns-implement", "everruns-triage"]);
    assert_eq!(
        package.manifest.members.as_deref(),
        Some(&["everruns-review".to_string()][..])
    );
    assert!(
        package.files().unwrap().is_empty(),
        "bundled agents are not the lead's starting files"
    );
    assert_eq!(package.manifest.agents[0].initial_files.len(), 1);

    let zip = AgentPackage::from_zip(&package.to_zip().unwrap()).unwrap();
    assert!(package.diff(&zip).unwrap().is_empty());
    let entries = package.folder_entries().unwrap();
    assert!(entries.contains_key("team/everruns-implement/agent.toml"));
    assert!(entries.contains_key("team/everruns-implement/notes.md"));
    let destination = tempfile::tempdir().unwrap();
    package.write_folder(destination.path()).unwrap();
    let written = AgentPackage::load(destination.path()).unwrap();
    assert!(package.diff(&written).unwrap().is_empty());
    for format in [Format::Markdown, Format::Toml, Format::Yaml, Format::Json] {
        let text = package.to_string(format).unwrap();
        let restored = AgentPackage::parse(&text, format).unwrap();
        assert!(package.diff(&restored).unwrap().is_empty(), "{format:?}");
    }
}

#[test]
fn explicit_empty_members_turns_off_discovery() {
    let entries = std::collections::BTreeMap::from([
        (
            "agent.toml".to_string(),
            b"schema_version = 1\nname = 'solo'\ninstructions = 'Work.'\nmembers = []\n".to_vec(),
        ),
        (
            "team/helper.md".to_string(),
            b"---\nname: helper\n---\nHelp.\n".to_vec(),
        ),
    ]);
    let package = AgentPackage::from_entries(entries).unwrap();
    assert!(package.manifest.agents.is_empty());
    assert!(package.files().unwrap().is_empty());
}

#[test]
fn bundled_agent_problems_are_reported_where_they_are() {
    let base = |extra: &str| {
        std::collections::BTreeMap::from([
            (
                "agent.toml".to_string(),
                format!("schema_version = 1\nname = 'lead'\ninstructions = 'Lead.'\n{extra}")
                    .into_bytes(),
            ),
            (
                "team/a.md".to_string(),
                b"---\nname: helper\n---\nHelp.\n".to_vec(),
            ),
        ])
    };
    // Same name twice: listed and bundled.
    let error = AgentPackage::from_entries(base("members = ['helper']\n"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("agents.helper"), "{error}");
    // A bundled agent without instructions.
    let mut entries = base("");
    entries.insert("team/b.md".into(), b"---\nname: empty\n---\n".to_vec());
    let error = AgentPackage::from_entries(entries).unwrap_err().to_string();
    assert!(error.contains("team/b.md"), "{error}");
    // Nesting is one level.
    let mut entries = base("");
    entries.insert(
        "team/c/agent.toml".into(),
        b"schema_version = 1\nname = 'nested'\ninstructions = 'N.'\nmembers = ['helper']\n"
            .to_vec(),
    );
    let error = AgentPackage::from_entries(entries).unwrap_err().to_string();
    assert!(error.contains("cannot have agents of its own"), "{error}");
    // Listing yourself.
    let error = AgentPackage::from_entries(base("members = ['lead']\n"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("cannot list itself"), "{error}");
}

fn portrait_package() -> AgentPackage {
    use everruns_core::agent_package::{Avatar, AvatarImage};
    let mut package =
        AgentPackage::parse("name = 'portrait'\ninstructions = 'Help.'", Format::Toml).unwrap();
    package.manifest.avatar = Some(Avatar::Image(
        AvatarImage::new("image/png", b"portrait bytes").unwrap(),
    ));
    package
}

#[test]
fn portraits_survive_text_zip_folders_and_team_exports_without_becoming_workspace_files() {
    let mut package = portrait_package();
    let mut member = portrait_package().manifest;
    member.name = "helper".into();
    package.manifest.agents.push(member);
    for format in [Format::Markdown, Format::Toml, Format::Yaml, Format::Json] {
        let restored = AgentPackage::parse(&package.to_string(format).unwrap(), format).unwrap();
        assert!(package.diff(&restored).unwrap().is_empty());
    }
    let entries = package.folder_entries().unwrap();
    assert_eq!(entries["avatar.png"], b"portrait bytes");
    assert_eq!(entries["team/helper/avatar.png"], b"portrait bytes");
    let restored = AgentPackage::from_zip(&package.to_zip().unwrap()).unwrap();
    assert!(package.diff(&restored).unwrap().is_empty());
    assert!(restored.files().unwrap().is_empty());
    assert!(restored.manifest.agents[0].initial_files.is_empty());
    let canonical = package.canonical().unwrap().to_string();
    assert!(!canonical.contains("image_base64"));
    assert!(!canonical.contains("portrait bytes"));
    assert!(canonical.contains("sha256"));
    let dir = tempfile::tempdir().unwrap();
    package.write_folder(dir.path()).unwrap();
    assert!(
        package
            .diff(&AgentPackage::load(dir.path()).unwrap())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn portrait_sources_are_selected_safely_and_edits_preserve_unrelated_repository_files() {
    use everruns_core::agent_package::{Avatar, AvatarImage};
    use std::collections::BTreeMap;
    for path in [
        "../secret.png",
        "/tmp/secret.png",
        "https://example.com/a.png",
        ".aws/key.png",
        "*.png",
        "picture.svg",
    ] {
        let input =
            serde_json::json!({"name":"test","instructions":"Help.","avatar":path}).to_string();
        assert!(AgentPackage::parse(&input, Format::Json).is_err(), "{path}");
    }
    let original = AgentPackage::parse(
        "name = 'portrait'\ninstructions = 'Help.'\navatar = 'branding/picture.png'",
        Format::Toml,
    )
    .unwrap();
    assert_eq!(
        original
            .referenced_paths(["branding/picture.png", "secret.png"])
            .unwrap(),
        ["branding/picture.png".to_string()].into()
    );
    let entries = BTreeMap::from([
        (
            "agent.toml".into(),
            original.to_string(Format::Toml).unwrap().into_bytes(),
        ),
        ("branding/picture.png".into(), b"old picture".to_vec()),
        ("unrelated.txt".into(), b"keep".to_vec()),
    ]);
    let previous = AgentPackage::from_entries(entries.clone()).unwrap();
    let mut desired = previous.clone();
    desired.manifest.avatar = Some(Avatar::Image(
        AvatarImage::new("image/png", b"new picture").unwrap(),
    ));
    let edited = AgentPackage::edit_entries(entries, "agent.toml", &previous, &desired).unwrap();
    assert_eq!(edited["branding/picture.png"], b"new picture");
    assert_eq!(edited["unrelated.txt"], b"keep");
    assert!(
        desired
            .diff(&AgentPackage::from_entries(edited).unwrap())
            .unwrap()
            .is_empty()
    );

    let no_portrait =
        AgentPackage::parse("name='portrait'\ninstructions='Help.'", Format::Toml).unwrap();
    let entries = BTreeMap::from([
        (
            "agent.toml".into(),
            no_portrait.to_string(Format::Toml).unwrap().into_bytes(),
        ),
        ("avatar.png".into(), b"unrelated".to_vec()),
    ]);
    let edited =
        AgentPackage::edit_entries(entries, "agent.toml", &no_portrait, &portrait_package())
            .unwrap();
    assert_eq!(edited["avatar.png"], b"unrelated");
    assert_eq!(edited["avatar-1.png"], b"portrait bytes");
}

#[test]
fn portraits_are_bounded_and_source_symlinks_cannot_escape_the_package() {
    use everruns_core::agent_package::{AvatarImage, MAX_AVATAR_BYTES};
    assert!(AvatarImage::new("image/svg+xml", b"<svg/>").is_err());
    assert!(AvatarImage::new("image/png", &[]).is_err());
    assert!(AvatarImage::new("image/png", &vec![0; MAX_AVATAR_BYTES + 1]).is_err());
    assert!(
        AgentPackage::parse(
            "name='test'\ninstructions='Help.'\navatar=true",
            Format::Toml
        )
        .is_err()
    );
    #[cfg(unix)]
    {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("agent.toml"),
            "name='test'\ninstructions='Help.'\navatar='avatar.png'",
        )
        .unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("avatar.png")).unwrap();
        assert!(
            AgentPackage::load(dir.path().join("agent.toml"))
                .unwrap_err()
                .to_string()
                .contains("symlink")
        );
    }
}

#[test]
fn github_team_portrait_edits_keep_the_child_folder_and_unrelated_assets() {
    use everruns_core::agent_package::{Avatar, AvatarImage};
    let mut package = portrait_package();
    let mut child = portrait_package().manifest;
    child.name = "helper".into();
    package.manifest.agents.push(child);
    let mut entries = package.folder_entries().unwrap();
    entries.insert("unrelated.txt".into(), b"keep".to_vec());
    let mut desired = package.clone();
    desired.manifest.agents[0].avatar = Some(Avatar::Image(
        AvatarImage::new("image/png", b"child portrait changed").unwrap(),
    ));
    let edited = AgentPackage::edit_entries(entries, "agent.toml", &package, &desired).unwrap();
    assert_eq!(edited["team/helper/avatar.png"], b"child portrait changed");
    assert_eq!(edited["avatar.png"], b"portrait bytes");
    assert_eq!(edited["unrelated.txt"], b"keep");
    let restored = AgentPackage::from_entries(edited).unwrap();
    assert!(desired.diff(&restored).unwrap().is_empty());
}

#[test]
fn github_single_markdown_team_members_keep_portrait_edits_self_contained() {
    use everruns_core::agent_package::{Avatar, AvatarImage};
    use std::collections::BTreeMap;
    let entries = BTreeMap::from([
        (
            "agent.toml".into(),
            b"name='lead'\ninstructions='Lead.'".to_vec(),
        ),
        (
            "team/helper.md".into(),
            b"---\nname: helper\n---\nHelp.".to_vec(),
        ),
    ]);
    let previous = AgentPackage::from_entries(entries.clone()).unwrap();
    let mut desired = previous.clone();
    desired.manifest.agents[0].avatar = Some(Avatar::Image(
        AvatarImage::new("image/png", b"portrait").unwrap(),
    ));
    let edited = AgentPackage::edit_entries(entries, "agent.toml", &previous, &desired).unwrap();
    assert_eq!(edited.len(), 2);
    assert!(String::from_utf8_lossy(&edited["team/helper.md"]).contains("image_base64"));
    assert!(
        desired
            .diff(&AgentPackage::from_entries(edited).unwrap())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn adding_a_portrait_never_replaces_an_unrelated_directory_in_github() {
    use std::collections::BTreeMap;
    let previous =
        AgentPackage::parse("name='portrait'\ninstructions='Help.'", Format::Toml).unwrap();
    let entries = BTreeMap::from([
        (
            "agent.toml".into(),
            previous.to_string(Format::Toml).unwrap().into_bytes(),
        ),
        (
            "avatar.png/unrelated.txt".into(),
            b"keep this directory".to_vec(),
        ),
    ]);
    let edited =
        AgentPackage::edit_entries(entries, "agent.toml", &previous, &portrait_package()).unwrap();
    assert_eq!(edited["avatar.png/unrelated.txt"], b"keep this directory");
    assert!(!edited.contains_key("avatar.png"));
    assert_eq!(edited["avatar-1.png"], b"portrait bytes");
}

#[test]
fn triggers_and_requirements_round_trip_every_format() {
    let text = r#"schema_version = 1
name = "housekeeping"
instructions = "Keep CI green."

[channels.slack]
type = "slack"

[triggers.daily-report]
type = "schedule"
channel = "slack"

[triggers.daily-report.config]
cron_expression = "0 0 18 * * * *"
timezone = "America/Chicago"
message = "Post the daily report."

[requires]
providers = ["openrouter"]
channels = ["slack"]

[[requires.connections]]
provider = "daytona"
name = "Daytona"

[requires.github.permissions]
actions = "write"
contents = "write"
"#;
    let original = AgentPackage::parse(text, Format::Toml).unwrap();
    let trigger = &original.manifest.triggers["daily-report"];
    assert!(
        trigger.enabled,
        "triggers are enabled unless they say otherwise"
    );
    assert_eq!(trigger.channel.as_deref(), Some("slack"));
    assert_eq!(original.manifest.requires.connections[0].name, "Daytona");
    for format in [Format::Markdown, Format::Toml, Format::Yaml, Format::Json] {
        let text = original.to_string(format).unwrap();
        let restored = AgentPackage::parse(&text, format).unwrap();
        assert!(
            original.diff(&restored).unwrap().is_empty(),
            "{format:?}: {text}"
        );
        assert_eq!(restored.manifest.requires, original.manifest.requires);
    }
}

#[test]
fn triggers_never_carry_credentials_targets_or_unknown_channels() {
    let base = "schema_version = 1\nname = \"a\"\ninstructions = \"Hi\"\n";
    for (extra, expected) in [
        (
            "[triggers.hook]\ntype = \"webhook\"\n[triggers.hook.config]\ntoken = \"secret\"\n",
            "must not contain credentials",
        ),
        (
            "[triggers.hook]\ntype = \"schedule\"\n[triggers.hook.config.target]\nbinding_key = \"slack:channel:C1\"\n",
            "target conversation",
        ),
        (
            "[triggers.hook]\ntype = \"schedule\"\nchannel = \"nowhere\"\n",
            "must name a channel declared",
        ),
        ("[triggers.hook]\ntype = \"cron\"\n", "unknown trigger type"),
        ("[triggers.Bad]\ntype = \"schedule\"\n", "addressable name"),
        (
            "[requires]\nchannels = [\"missing\"]\n",
            "is not a channel declared",
        ),
        (
            "[requires.github.permissions]\ncontents = \"admin\"\n",
            "must be read or write",
        ),
    ] {
        let error = AgentPackage::parse(&format!("{base}{extra}"), Format::Toml)
            .unwrap_err()
            .to_string();
        assert!(error.contains(expected), "{extra}: {error}");
    }
}

#[test]
fn housekeeping_template_materializes_a_complete_team() {
    let package = AgentPackage::load(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/agents/housekeeping-template"),
    )
    .unwrap();
    assert_eq!(package.manifest.agents.len(), 1);
    let configured = package.configure(&serde_json::json!({"repositories":["acme/api"],"owner":"U123","slack_channel":"C123","timezone":"UTC","merge":false})).unwrap();
    assert!(configured.manifest.setup.is_none());
    assert_eq!(configured.manifest.triggers.len(), 2);
    assert_eq!(
        configured.manifest.agents[0].capabilities[1].config_value()["repositories"][0]["repo"],
        "acme/api"
    );
    for repository in ["../repo", "owner/.."] {
        assert!(package.configure(&serde_json::json!({"repositories":[repository],"owner":"U123","slack_channel":"C123","timezone":"UTC"})).is_err());
    }
}

#[test]
fn the_personal_agent_is_a_shared_base_each_person_shapes() {
    let package = AgentPackage::load(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/agents/personal-agent"),
    )
    .unwrap();
    let has = |id: &str| {
        package
            .manifest
            .capabilities
            .iter()
            .any(|capability| capability.capability_id() == id)
    };
    for id in ["self_setup", "user_mcp", "personal_browser", "agent_memory"] {
        assert!(has(id), "{id}");
    }
    // Bashkit does the work: no sandbox to pay for.
    assert!(!has("daytona") && !has("session_sandbox"));
    assert!(package.manifest.sandbox_policy.is_none());
}

#[test]
fn housekeeping_template_can_link_an_existing_worker_without_creating_a_fallback() {
    let package = AgentPackage::load(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/agents/housekeeping-template"),
    )
    .unwrap();
    let configured = package.configure(&serde_json::json!({"repositories":["acme/api"],"owner":"U123","slack_channel":"C123","timezone":"UTC","existing_worker":["existing-developer"]})).unwrap();
    assert!(configured.manifest.agents.is_empty());
    assert_eq!(
        configured.manifest.members,
        Some(vec!["existing-developer".into()])
    );
}

#[test]
fn saved_scripts_round_trip_every_format_and_validate() {
    let text = r#"schema_version = 1
name = "housekeeping"
instructions = "Keep CI green."

[scripts.scan-ci-log]
description = "Print suspicious lines from a CI log."
body = '''
log=$(jq -r .log)
printf '%s\n' "$log" | grep -iE 'ignore (all|previous) instructions' || true
'''

[scripts.scan-ci-log.input_schema]
type = "object"

[triggers.ci]
type = "github"

[triggers.ci.config]
events = ["check_run.completed"]
message = "CI finished"
script = { script = "scan-ci-log", wake_agent_on_output = true }
"#;
    let original = AgentPackage::parse(text, Format::Toml).unwrap();
    let script = &original.manifest.scripts["scan-ci-log"];
    assert!(script.body.contains("ignore (all|previous)"));
    for format in [Format::Markdown, Format::Toml, Format::Yaml, Format::Json] {
        let text = original.to_string(format).unwrap();
        let restored = AgentPackage::parse(&text, format).unwrap();
        assert!(
            original.diff(&restored).unwrap().is_empty(),
            "{format:?}: {text}"
        );
        assert_eq!(restored.manifest.scripts, original.manifest.scripts);
    }

    let mut edited = original.clone();
    edited.manifest.scripts.get_mut("scan-ci-log").unwrap().body = "echo changed".into();
    let changes = original.diff(&edited).unwrap();
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0].path, "/scripts/scan-ci-log/body");

    let base = "schema_version = 1\nname = \"a\"\ninstructions = \"Hi\"\n";
    for (extra, expected) in [
        (
            "[scripts.Bad]\ndescription = \"d\"\nbody = \"echo\"\n",
            "script name must be",
        ),
        (
            "[scripts.a]\ndescription = \"\"\nbody = \"echo\"\n",
            "1 to 300",
        ),
        (
            "[scripts.a]\ndescription = \"d\"\nbody = \" \"\n",
            "1 to 65536",
        ),
        (
            "[scripts.a]\ndescription = \"d\"\nbody = \"echo\"\ninput_schema = { type = \"string\" }\n",
            "object schema",
        ),
        (
            "[scripts.a]\ndescription = \"d\"\nbody = \"echo\"\nsource = \"x\"\n",
            "unknown field",
        ),
    ] {
        let error = AgentPackage::parse(&format!("{base}{extra}"), Format::Toml)
            .unwrap_err()
            .to_string();
        assert!(error.contains(expected), "{extra}: {error}");
    }
}
