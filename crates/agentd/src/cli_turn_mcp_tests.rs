use super::{Cli, Mode};
use clap::Parser;

#[test]
fn an_operator_can_configure_discovery_for_standalone_and_executor_turns() {
    let configured = "custom=https://tools.example/discovery/mcp";
    let standalone =
        Cli::try_parse_from(["agentd", "serve", "--dev", "--turn-mcp", configured]).unwrap();
    let executor = Cli::try_parse_from([
        "agentd",
        "executor",
        "--topology",
        "cluster.json",
        "--store",
        "file:///tmp/store",
        "--turn-mcp",
        configured,
    ])
    .unwrap();
    for parsed in [standalone, executor] {
        match parsed.command {
            Mode::Serve {
                turn_mcp: Some(hook),
                ..
            }
            | Mode::Executor {
                turn_mcp: Some(hook),
                ..
            } => assert_eq!(hook, configured.parse().unwrap()),
            _ => panic!("discovery configured for executing turns"),
        }
    }
    assert!(
        Cli::try_parse_from([
            "agentd",
            "serve",
            "--dev",
            "--turn-mcp",
            "custom=https://user:password@tools.example"
        ])
        .is_err()
    );
}

#[test]
fn an_operator_can_configure_a_typed_external_credential_resolver() {
    let configured = "vault=https://vault.example/credentials/mcp";
    let parsed =
        Cli::try_parse_from(["agentd", "serve", "--dev", "--credential-mcp", configured]).unwrap();
    let Mode::Serve {
        credential_mcp: Some(hook),
        ..
    } = parsed.command
    else {
        panic!("external credentials configured");
    };
    assert_eq!(hook, configured.parse().unwrap());
}
