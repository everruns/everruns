#!/usr/bin/env python3
"""Package the existing qualification target from the current Cargo invocation."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import re
import subprocess

CASE = "history_custody::real_cp_history_custody_survives_lifecycle"


ROOT = Path(__file__).resolve().parents[3]
REASON = "requires the built CP server and a fresh disposable PostgreSQL database; run prove_cp_history_custody.py"


def check_policy(root=ROOT):
    fixture = root / "crates/agentd-testkit/tests/qualification/history_custody.rs"
    source = fixture.read_text()
    ignored = re.findall(r'^\s*#\[ignore[^\n]*', source, re.MULTILINE)
    if ignored != [f'#[ignore = "{REASON}"]']:
        raise RuntimeError("custody fixture must contain exactly its one inventoried process case")
    case = CASE.split("::")[-1]
    if not re.search(r'#\[ignore = "' + re.escape(REASON) + r'"\]\s*async fn ' + case + r'\(', source):
        raise RuntimeError("ignore annotation is not attached to the required case")
    workflow = (root / ".github/workflows/ci.yml").read_text()
    match = re.search(r'^  agentd-history-custody:\n(.*?)(?=^  [a-zA-Z][\w-]*:|\Z)', workflow, re.MULTILINE | re.DOTALL)
    if not match:
        raise RuntimeError("required custody CI job is missing")
    job = match[1]
    for required in (
        'needs: [changes, unit-test, build-binaries]',
        "needs.changes.outputs.rust == 'true'",
        'python3 scripts/agentd/prove_cp_history_custody.py',
        '--server-bin bin/everruns-server --artifact-dir custody-bin',
        'name: agentd-custody-qualification',
        'image: mirror.gcr.io/library/postgres:17-alpine',
    ):
        if required not in job:
            raise RuntimeError("custody CI invocation contract missing: " + required)
    if 'continue-on-error:' in job:
        raise RuntimeError("custody CI failure cannot be optional")
    gate = workflow.split('  ci-success:', 1)[1]
    if '      - agentd-history-custody\n' not in gate:
        raise RuntimeError("custody CI job does not gate Build Check")
    for required in ('agentd_custody_artifact.py', 'name: agentd-custody-qualification',
                     'agentd-custody-build.jsonl', '--message-format=json'):
        if required not in workflow.split('  agentd-history-custody:', 1)[0]:
            raise RuntimeError("existing build must package the inventoried case: " + required)
    runner = (root / "scripts/agentd/prove_cp_history_custody.py").read_text()
    for required in ('"--ignored", "--exact", CASE', 'report.get("executed_cases") != 1',
                     '1 passed; 0 failed; 0 ignored;', CASE):
        if required not in runner:
            raise RuntimeError("runner must fail closed on a filtered or ignored case: " + required)
    print("Required custody case is inventoried and gates CI.")


def pack(build_log, output):
    paths = set()
    for line in Path(build_log).read_text().splitlines():
        try:
            artifact = json.loads(line)
        except json.JSONDecodeError:
            continue  # libtest stdout shares Cargo's stream
        target = artifact.get("target", {})
        if (artifact.get("reason") == "compiler-artifact"
                and artifact.get("profile", {}).get("test")
                and target.get("name") == "qualification"
                and target.get("src_path", "").endswith("/crates/agentd-testkit/tests/qualification.rs")
                and artifact.get("executable")):
            paths.add(Path(artifact["executable"]).resolve())
    if len(paths) != 1:
        raise RuntimeError(f"expected one qualification executable in current build, found {len(paths)}")
    binary = paths.pop()
    listing = subprocess.check_output([str(binary), "--list", "--ignored", "--exact", CASE], text=True)
    if listing.splitlines().count(f"{CASE}: test") != 1:
        raise RuntimeError("the artifact does not contain the required ignored qualification case")
    directory = Path(output)
    directory.mkdir(parents=True, exist_ok=False)
    target = directory / "qualification"
    shutil.copyfile(binary, target)
    target.chmod(0o700)
    manifest = {
        "case": CASE,
        "revision": subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip(),
        "binary": "qualification",
        "sha256": hashlib.sha256(target.read_bytes()).hexdigest(),
        "listed_cases": 1,
    }
    (directory / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(json.dumps(manifest))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check-policy", action="store_true")
    parser.add_argument("--build-log")
    parser.add_argument("--output")
    options = parser.parse_args()
    if options.check_policy:
        check_policy()
    elif options.build_log and options.output:
        pack(options.build_log, options.output)
    else:
        parser.error("use --check-policy or both --build-log and --output")
