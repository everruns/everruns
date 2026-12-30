use super::*;
use serde_json::json;

fn mcp_add() -> ToolPermission {
    let group = PermissionGroup::new("mcp.manage")
        .title("Manage my MCP servers")
        .includes(["mcp.server.add", "mcp.server.enable"]);
    ToolPermission::new("mcp.server.add")
        .title("Add an MCP server")
        .target("mcp_server", "{catalog}")
        .group(group)
        .when(
            "url",
            ToolPermission::new("mcp.server.add_custom")
                .target("mcp_server", "{url}")
                .longest(PermissionScope::Chat)
                .default_mode(PermissionMode::Never),
        )
}

#[test]
fn a_call_picks_its_permission_and_target_from_its_arguments() {
    let permission = mcp_add();
    let listed = json!({"catalog": "linear"});
    assert_eq!(permission.for_call(&listed).name, "mcp.server.add");
    assert_eq!(
        permission.target_of(&listed),
        Some(PermissionTarget::new("mcp_server", "linear"))
    );
    let by_address = json!({"url": "https://example.com/mcp"});
    let custom = permission.for_call(&by_address);
    assert_eq!(custom.name, "mcp.server.add_custom");
    assert_eq!(custom.default, PermissionMode::Never);
    // A missing argument names no target, so no targeted grant covers it.
    assert_eq!(permission.target_of(&json!({})), None);
    assert_eq!(
        permission.for_call(&json!({"url": ""})).name,
        "mcp.server.add"
    );
}

#[test]
fn targets_that_ignore_case_compare_equal() {
    let merge = ToolPermission::new("github.pull_request.merge")
        .target("github_repository", "{owner}/{repo}")
        .ignore_target_case();
    assert_eq!(
        merge.target_of(&json!({"owner": "Everruns", "repo": "SDK"})),
        merge.target_of(&json!({"owner": "everruns", "repo": "sdk"})),
    );
}

#[test]
fn exact_settings_beat_groups_and_groups_beat_patterns() {
    let settings: PermissionSettings = serde_json::from_value(json!({
        "mcp.*": "never",
        "mcp.manage": "ask",
        "mcp.server.add": "allow",
    }))
    .unwrap();
    let groups = ["mcp.manage"];
    let mode = |name: &str, groups: &[&str]| {
        settings
            .lookup(name, groups.iter().copied())
            .map(|setting| setting.mode)
    };
    assert_eq!(mode("mcp.server.add", &groups), Some(PermissionMode::Allow));
    assert_eq!(
        mode("mcp.server.enable", &groups),
        Some(PermissionMode::Ask)
    );
    assert_eq!(mode("mcp.linear.search", &[]), Some(PermissionMode::Never));
    assert_eq!(mode("github.pull_request.merge", &[]), None);
    assert_eq!(mode("mcpx.server", &[]), None);
}

#[test]
fn an_organization_only_adds_caution() {
    let merge = ToolPermission::new("github.pull_request.merge");
    let agent = PermissionSettings::new().allow("github.pull_request.merge");
    let org = PermissionSettings::new().ask_up_to("github.*", PermissionScope::Once);
    let effective = agent.effective(&org, &merge);
    assert_eq!(effective.mode, PermissionMode::Ask);
    assert_eq!(effective.longest, PermissionScope::Once);

    let strict = PermissionSettings::new().never("github.pull_request.merge");
    let lax = PermissionSettings::new().allow("github.*");
    assert_eq!(strict.effective(&lax, &merge).mode, PermissionMode::Never);
}

#[test]
fn nothing_configured_uses_the_declared_default() {
    let none = PermissionSettings::new();
    let merge = ToolPermission::new("github.pull_request.merge").longest(PermissionScope::Chat);
    let effective = none.effective(&none, &merge);
    assert_eq!(effective.mode, PermissionMode::Ask);
    assert_eq!(effective.longest, PermissionScope::Chat);
}

#[test]
fn settings_read_short_and_long_forms_and_refuse_typos() {
    let settings: PermissionSettings =
        serde_json::from_value(json!({"a.b": {"mode": "ask", "up_to": "once"}, "c": "auto"}))
            .unwrap();
    assert_eq!(
        serde_json::to_value(&settings).unwrap(),
        json!({"a.b": {"mode": "ask", "up_to": "once"}, "c": "auto"})
    );
    assert!(serde_json::from_value::<PermissionSettings>(json!({"a": "sometimes"})).is_err());
    assert!(PermissionSettings::new().ask("mcp.*").validate().is_ok());
    for bad in ["", "*", "a b", "a..b", ".*", "a.*.b"] {
        assert!(
            PermissionSettings::new().ask(bad).validate().is_err(),
            "{bad:?}"
        );
    }
}

fn request() -> PermissionRequest {
    PermissionRequest {
        permission: "mcp.server.add".into(),
        title: "Add an MCP server".into(),
        target: None,
        acts_as: PermissionAccount::Person,
        requested_for: None,
        details: vec![],
        reason: None,
        options: vec![
            PermissionOption {
                permission: "mcp.server.add".into(),
                title: "Add an MCP server".into(),
                includes: vec!["mcp.server.add".into()],
                target: None,
                scopes: PermissionScope::Always.up_to(),
            },
            PermissionOption {
                permission: "mcp.manage".into(),
                title: "Manage my MCP servers".into(),
                includes: vec!["mcp.server.add".into(), "mcp.server.enable".into()],
                target: None,
                scopes: vec![PermissionScope::Chat, PermissionScope::Always],
            },
        ],
        approvers: PermissionApprovers::default(),
        then: None,
        ahead: false,
    }
}

#[test]
fn an_answer_can_only_pick_what_was_offered() {
    let request = request();
    let (option, scope) = request.choose(None, None).unwrap();
    assert_eq!(
        (option.permission.as_str(), scope),
        ("mcp.server.add", PermissionScope::Once)
    );
    let (option, scope) = request.choose(Some("mcp.manage"), None).unwrap();
    assert_eq!((option.includes.len(), scope), (2, PermissionScope::Chat));
    // A group is never allowed for one call, and nothing unlisted is.
    assert!(
        request
            .choose(Some("mcp.manage"), Some(PermissionScope::Once))
            .is_err()
    );
    assert!(request.choose(Some("mcp.server.add_custom"), None).is_err());
}

#[test]
fn a_grant_covers_its_list_and_its_target_only() {
    let repo = PermissionTarget::new("github_repository", "everruns/sdk");
    let grant = PermissionGrant {
        id: "grant_1".into(),
        permission: "github.pull_request.merge".into(),
        title: "Merge".into(),
        includes: vec!["github.pull_request.merge".into()],
        target: Some(repo.clone()),
        scope: PermissionScope::Chat,
        approved_by: None,
        granted_for: None,
        created_at: chrono::DateTime::UNIX_EPOCH,
    };
    assert!(grant.covers("github.pull_request.merge", Some(&repo)));
    assert!(!grant.covers("github.pull_request.create", Some(&repo)));
    assert!(!grant.covers("github.pull_request.merge", None));
    let other = PermissionTarget::new("github_repository", "everruns/saas");
    assert!(!grant.covers("github.pull_request.merge", Some(&other)));
    let anywhere = PermissionGrant {
        target: None,
        ..grant
    };
    assert!(anywhere.covers("github.pull_request.merge", Some(&other)));
}

#[test]
fn details_stay_small_and_only_link_to_https() {
    let link = |url: &str| PermissionDetail::Link {
        url: url.into(),
        label: "Open".into(),
    };
    let kept = bound_details(vec![
        link("javascript:alert(1)"),
        link("https://example.com"),
        PermissionDetail::Text {
            text: "x".repeat(MAX_DETAILS_BYTES),
        },
        link("https://example.com/after"),
    ]);
    assert_eq!(kept, vec![link("https://example.com")]);
}
