//! The old entry point remains useful without embedding platform logic.
#![cfg(unix)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn legacy_edge_exec_preserves_arguments_and_exit_status() {
    let dir = tempfile::tempdir().unwrap();
    let node = dir.path().join("agentd");
    std::fs::copy(env!("CARGO_BIN_EXE_agentd"), &node).unwrap();
    let edge = dir.path().join("everruns-edge");
    std::fs::write(
        &edge,
        b"#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$EDGE_TEST_ARGS\"\nexit 42\n",
    )
    .unwrap();
    std::fs::set_permissions(&edge, std::fs::Permissions::from_mode(0o755)).unwrap();
    let captured = dir.path().join("args");
    let args = [
        "--topology",
        "a path/fleet.json",
        "--listen",
        "127.0.0.1:7100",
        "--control-plane",
        "http://cp",
        "--api-prefix",
        "/api",
    ];
    let status = Command::new(&node)
        .arg("edge")
        .args(args)
        .env("EDGE_TEST_ARGS", &captured)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(42));
    assert_eq!(
        std::fs::read_to_string(captured).unwrap(),
        args.join("\n") + "\n"
    );
}
#[test]
fn legacy_edge_missing_binary_explains_the_migration() {
    let dir = tempfile::tempdir().unwrap();
    let node = dir.path().join("agentd");
    std::fs::copy(env!("CARGO_BIN_EXE_agentd"), &node).unwrap();
    let output = Command::new(&node)
        .arg("edge")
        .arg("--help")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("install the qualified release's everruns-edge")
    );
}

#[test]
fn legacy_edge_uses_only_sibling_and_preserves_raw_arguments_and_environment() {
    let dir = tempfile::tempdir().unwrap();
    let node = dir.path().join("agentd");
    std::fs::copy(env!("CARGO_BIN_EXE_agentd"), &node).unwrap();
    let edge = dir.path().join("everruns-edge");
    std::fs::write(
        &edge,
        b"#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$EDGE_TEST_ARGS\"\nprintf '%s' \"$EDGE_TEST_VALUE\" > \"$EDGE_TEST_ENV\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&edge, std::fs::Permissions::from_mode(0o755)).unwrap();
    let attacker = tempfile::tempdir().unwrap();
    let decoy = attacker.path().join("everruns-edge");
    std::fs::write(&decoy, b"#!/bin/sh\nexit 99\n").unwrap();
    std::fs::set_permissions(&decoy, std::fs::Permissions::from_mode(0o755)).unwrap();
    let captured = dir.path().join("args");
    let environment = dir.path().join("environment");
    let raw = std::ffi::OsString::from_vec(b"--opaque=\xff value".to_vec());
    let status = Command::new(&node)
        .arg("edge")
        .arg(raw)
        .env("PATH", attacker.path())
        .env("EDGE_TEST_ARGS", &captured)
        .env("EDGE_TEST_ENV", &environment)
        .env("EDGE_TEST_VALUE", "inherited setting")
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(std::fs::read(captured).unwrap(), b"--opaque=\xff value\n");
    assert_eq!(std::fs::read(environment).unwrap(), b"inherited setting");
}
