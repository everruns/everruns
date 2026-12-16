#!/usr/bin/env python3
"""Run the existing qualification executable against a fresh disposable CP database.

No Cargo invocation. Inputs: DATABASE_URL to a PostgreSQL role allowed to CREATE
DATABASE; --server-bin and either --qualification-bin or --artifact-dir. The server runs its own cluster jobs. This
creates and drops only its own random database. --out must not already exist.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import urllib.parse
import uuid

CASE = "history_custody::real_cp_history_custody_survives_lifecycle"
CASES = {"history": CASE, "runtime5": "history_custody::runtime_capabilities::real_cp_runtime5_injection_and_external_maintenance"}
ROOT = Path(__file__).resolve().parents[2]


def validate_report(case, report):
    if (not isinstance(report, dict) or report.get("ok") is not True
            or report.get("executed_cases") != 1 or type(report.get("executed_cases")) is not int):
        raise RuntimeError("qualification did not record its successful lifecycle assertions")
    if (case == "runtime5") != (report.get("runtime5") is True):
        raise RuntimeError("qualification report does not match the selected case")
    if case == "runtime5":
        for name in ("platform_cli", "saved_scripts", "personal_management", "helper_model", "external_dreaming"):
            if report.get(name) is not True:
                raise RuntimeError(f"missing runtime5 assertion: {name}")
        delivery = report.get("conversation_delivery")
        if (not isinstance(delivery, dict) or delivery.get("cp_fleet") != "real"
                or delivery.get("provider") != "owned_local_tls_capture"):
            raise RuntimeError("missing controller and local provider evidence")
        for name in ("earlier_reply_thread", "first_durable_trigger", "forged_reference_refused",
                     "persisted_schedule", "requester_wake_top_level"):
            if delivery.get(name) is not True:
                raise RuntimeError(f"missing delivery assertion: {name}")


def psql(url, sql):
    environment = {**os.environ, "PGCONNECT_TIMEOUT": "5"}
    result = subprocess.run(["psql", "--dbname", url, "--no-psqlrc", "--tuples-only", "--no-align", "-v", "ON_ERROR_STOP=1"],
                            input=sql, capture_output=True, text=True, env=environment, timeout=20)
    if result.returncode:
        raise RuntimeError("disposable PostgreSQL operation failed: " + result.stderr[-1200:])
    return result.stdout


def interrupted(signum, _frame):
    raise RuntimeError(f"qualification runner interrupted by signal {signum}")


def validate_artifact(artifact, case, current_revision):
    manifest = json.loads((artifact / "manifest.json").read_text())
    if "cases" in manifest or "inventory_version" in manifest:
        inventory = manifest.get("cases")
        if manifest.get("inventory_version") != 2 or not isinstance(inventory, dict) or set(inventory) != set(CASES.values()) or any(type(count) is not int or count != 1 for count in inventory.values()) or inventory.get(case) != 1:
            raise RuntimeError("qualification artifact has the wrong selected-case inventory")
    elif case != CASE or manifest.get("case") != CASE or type(manifest.get("listed_cases")) is not int or manifest.get("listed_cases") != 1:
        # Legacy history-only packages cannot authorize the runtime5 fixture.
        raise RuntimeError("qualification artifact has the wrong selected-case inventory")
    if manifest.get("case") != CASE or type(manifest.get("listed_cases")) is not int or manifest.get("listed_cases") != 1:
        raise RuntimeError("qualification artifact has the wrong legacy history inventory")
    if manifest.get("revision") != current_revision:
        raise RuntimeError("qualification artifact is from a different source revision")
    if manifest.get("binary") != "qualification":
        raise RuntimeError("qualification artifact has the wrong executable path")
    binary = artifact / "qualification"
    if binary.is_symlink() or not binary.is_file() or hashlib.sha256(binary.read_bytes()).hexdigest() != manifest.get("sha256"):
        raise RuntimeError("qualification artifact checksum mismatch")
    binary.chmod(0o700)
    return binary


def run(options):
    case = CASES[options.case]
    timeout_seconds = 480 if options.case == "runtime5" else 240
    output = Path(options.out).resolve()
    output.mkdir(parents=True, exist_ok=False)
    output.chmod(0o700)
    server = Path(options.server_bin)
    if server.is_symlink():
        raise RuntimeError("--server-bin must be a regular executable")
    server = server.resolve()
    if not server.is_file() or not os.access(server, os.X_OK):
        raise RuntimeError("--server-bin must name the already-built executable")
    current = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    if options.artifact_dir:
        artifact = Path(options.artifact_dir).resolve()
        binary = validate_artifact(artifact, case, current)
    else:
        binary = Path(options.qualification_bin).resolve()
    listing = subprocess.check_output([str(binary), "--list", "--ignored", "--exact", case], text=True)
    if [line for line in listing.splitlines() if line.endswith(": test")] != [f"{case}: test"]:
        raise RuntimeError("expected exactly one required qualification case")
    admin = os.environ.get("DATABASE_URL")
    if not admin or urllib.parse.urlsplit(admin).scheme not in ("postgres", "postgresql"):
        raise RuntimeError("DATABASE_URL must name the disposable PostgreSQL service")
    if not shutil.which("psql"):
        raise RuntimeError("psql is required; no shared database is modified or reused")
    if options.case == "runtime5" and any(not shutil.which(tool) for tool in ("python3", "openssl")):
        raise RuntimeError("runtime5 requires python3 and openssl for its owned local TLS provider capture")
    name = "agentd_custody_" + uuid.uuid4().hex
    assert re.fullmatch(r"agentd_custody_[0-9a-f]{32}", name)
    parsed = urllib.parse.urlsplit(admin)
    database = urllib.parse.urlunsplit(parsed._replace(path="/" + name))
    environment = {
        **{name: os.environ[name] for name in ("PATH", "LD_LIBRARY_PATH", "SSL_CERT_FILE", "SSL_CERT_DIR", "TMPDIR", "LANG") if name in os.environ},
        "HOME": str(output / "home"),
        "AGENTD_CUSTODY_DATABASE_URL": database,
        "AGENTD_CUSTODY_SERVER_BIN": str(server),
        "AGENTD_CUSTODY_EVIDENCE": str(output),
        "CARGO_MANIFEST_DIR": str(ROOT / "crates/agentd-testkit"),
        "RUST_BACKTRACE": "1",
    }
    (output / "home").mkdir(mode=0o700)
    command = [str(binary), "--ignored", "--exact", case, "--nocapture", "--test-threads=1"]
    executables = {"server": {"path": str(server), "sha256": hashlib.sha256(server.read_bytes()).hexdigest()}}
    (output / "command.json").write_text(json.dumps({"command": command, "case": case, "required_cases": 1, "timeout_seconds": timeout_seconds,
        "revision": current, "executables": executables}, indent=2) + "\n")
    process = None
    created = False
    try:
        psql(admin, f'CREATE DATABASE "{name}";')
        created = True
        process = subprocess.Popen(command, cwd=ROOT / "crates/agentd-testkit", env=environment,
                                   stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                   text=True, start_new_session=True)
        try:
            stdout, _ = process.communicate(timeout=timeout_seconds)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            stdout, _ = process.communicate(timeout=10)
            (output / "qualification.log").write_text(stdout)
            raise RuntimeError(f"qualification exceeded {timeout_seconds} seconds; owned process group stopped")
        (output / "qualification.log").write_text(stdout)
        print(stdout, end="")
        if process.returncode:
            raise RuntimeError("qualification failed; see retained qualification.log and server.log")
        if not re.search(r"test result: ok\. 1 passed; 0 failed; 0 ignored;", stdout):
            raise RuntimeError("required positive case count missing; a filtered/ignored run is not a proof")
        report = json.loads((output / "report.json").read_text())
        validate_report(options.case, report)
        print(json.dumps(report, indent=2))
    finally:
        # A timeout/SIGKILL cannot run Rust RAII. The test and every CP/psql
        # child share this owned process group; stop any remainder first.
        if process is not None:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            process.wait(timeout=10)
        if created:
            psql(admin, "SELECT pg_terminate_backend(pid) FROM pg_stat_activity "
                        f"WHERE datname='{name}' AND pid<>pg_backend_pid();")
            if options.keep_database:
                (output / "retained-database.txt").write_text(name + "\n")
                print("Retained private fixture database: " + name)
            else:
                psql(admin, f'DROP DATABASE "{name}";')



if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--case", choices=sorted(CASES), default="history")
    parser.add_argument("--server-bin", required=True)
    selected = parser.add_mutually_exclusive_group(required=True)
    selected.add_argument("--qualification-bin")
    selected.add_argument("--artifact-dir")
    parser.add_argument("--out", required=True)
    parser.add_argument("--keep-database", action="store_true", help="retain only this newly created test database")
    arguments = parser.parse_args()
    for signum in (signal.SIGTERM, signal.SIGINT):
        signal.signal(signum, interrupted)
    try:
        run(arguments)
    except (RuntimeError, subprocess.SubprocessError) as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
