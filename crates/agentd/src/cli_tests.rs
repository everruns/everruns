use clap::Parser;

use super::{
    Cli, InstallOptions, Mode, parse_services, require_data_plane, require_hosted_security,
    require_install_link, require_shard_listener_token,
};

#[test]
fn service_roots_are_named_and_operator_configured() {
    let parsed = Cli::try_parse_from([
        "agentd",
        "serve",
        "--dev",
        "--service",
        "catalog=https://catalog.example/api",
    ])
    .unwrap();
    let Mode::Serve { services, .. } = parsed.command else {
        panic!("serve command");
    };
    assert_eq!(
        parse_services(&services).unwrap()["catalog"],
        "https://catalog.example/api"
    );
    for spec in [
        "missing",
        "bad name=https://example.com",
        "cp=file:///etc",
        "cp=https://user:pass@example.com",
    ] {
        assert!(parse_services(&[spec.to_owned()]).is_err(), "{spec}");
    }
}

#[test]
fn restore_requires_one_layout() {
    let base = ["agentd", "restore", "--store", "memory://"];
    let one = ["--single-node-data", "/data/agentd"];
    let split = ["--topology", "cluster.json", "--shard", "0"];
    assert!(Cli::try_parse_from(base).is_err());
    assert!(Cli::try_parse_from(base.into_iter().chain(one)).is_ok());
    assert!(Cli::try_parse_from(base.into_iter().chain(split)).is_ok());
    assert!(Cli::try_parse_from(base.into_iter().chain(one).chain(split)).is_err());
    assert!(Cli::try_parse_from(base.into_iter().chain(one).chain(["--node", "1=/tmp"])).is_err());
}

#[test]
fn inspect_accepts_url_without_topology_and_rejects_both() {
    let parsed = Cli::try_parse_from([
        "agentd",
        "inspect",
        "--url",
        "https://agentd.example.com",
        "shards",
    ])
    .unwrap();
    assert!(matches!(parsed.command, Mode::Inspect { url: Some(_), .. }));
    assert!(
        Cli::try_parse_from([
            "agentd",
            "inspect",
            "--url",
            "https://agentd.example.com",
            "--topology",
            "cluster.json",
            "shards",
        ])
        .is_err()
    );
}

#[test]
fn hosted_modes_refuse_missing_link_and_org_token_configuration() {
    assert!(require_hosted_security(None, Some("https://keys"), Some("dp-a"), false).is_err());
    assert!(require_hosted_security(Some("token"), None, Some("dp-a"), false).is_err());
    assert!(require_hosted_security(Some("token"), Some("https://keys"), None, false).is_err());
    assert!(
        require_hosted_security(Some("token"), Some("https://keys"), Some(", "), false).is_err()
    );
    assert!(
        require_hosted_security(Some("token"), Some("https://keys"), Some("dp-a,old"), false)
            .is_ok()
    );
    // An HA standalone install authenticates at its install gateway; its
    // shard still needs the fleet link and data-plane identity.
    assert!(require_hosted_security(Some("token"), None, Some("agentd"), true).is_ok());
    assert!(require_hosted_security(None, None, Some("agentd"), true).is_err());
    assert!(require_hosted_security(Some("token"), None, None, true).is_err());
    assert!(require_data_plane(None).is_err());
    assert!(require_data_plane(Some("dp-a")).is_ok());
    assert!(require_install_link(None).is_err());
    assert!(require_install_link(Some("token")).is_ok());
    assert!(require_install_link(Some(" ")).is_err());
}

#[test]
fn non_loopback_shard_listener_requires_a_token() {
    assert!(require_shard_listener_token("127.0.0.1:7001".parse().unwrap(), &None).is_ok());
    assert!(require_shard_listener_token("0.0.0.0:7001".parse().unwrap(), &None).is_err());
    assert!(
        require_shard_listener_token(
            "0.0.0.0:7001".parse().unwrap(),
            &Some(std::sync::Arc::from("token")),
        )
        .is_ok()
    );
}

#[test]
fn dev_environment_providers_default_on_but_can_be_disabled() {
    let options = InstallOptions {
        store: None,
        env_secrets: None,
        allow_secret_resolver: false,
        api_keys_file: None,
    };
    assert!(options.env_secrets(true));
    assert!(!options.env_secrets(false));

    let cli = Cli::try_parse_from(["agentd", "serve", "--dev", "--env-secrets=false"]).unwrap();
    let Mode::Serve { dev, options, .. } = cli.command else {
        panic!("expected serve command");
    };
    assert!(!options.env_secrets(dev));

    let cli = Cli::try_parse_from(["agentd", "serve", "--env-secrets"]).unwrap();
    let Mode::Serve { dev, options, .. } = cli.command else {
        panic!("expected serve command");
    };
    assert!(options.env_secrets(dev));
}

#[test]
fn a_statefulset_pod_names_its_ordinal() {
    assert_eq!(super::ordinal("shard0-2"), Some(2));
    assert_eq!(super::ordinal("executors-17"), Some(17));
    assert_eq!(super::ordinal("shard0"), None);
    assert_eq!(super::ordinal("shard0-x"), None);
}
