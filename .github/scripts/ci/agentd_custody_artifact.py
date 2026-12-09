#!/usr/bin/env python3
"""Package the existing qualification target from the current Cargo invocation."""
import argparse
import ast
import shlex
import hashlib
import json
from pathlib import Path
import shutil
import re
import subprocess

CASE = "history_custody::real_cp_history_custody_survives_lifecycle"
RUNTIME_CASE = "history_custody::runtime_capabilities::real_cp_runtime5_injection_and_external_maintenance"
CASES = {"history": CASE, "runtime5": RUNTIME_CASE}


ROOT = Path(__file__).resolve().parents[3]
REASON = "requires the built CP server and a fresh disposable PostgreSQL database; run prove_cp_history_custody.py"


def check_policy(root=ROOT):
    import yaml  # Producer import/pack mode remains standard-library only.
    fixtures = {
        "history": ("history_custody.rs", REASON),
        "runtime5": ("runtime_capabilities.rs", "requires the built CP and an owned fresh database; use prove_cp_history_custody.py --case runtime5"),
    }
    for selected, (filename, reason) in fixtures.items():
        source = (root / "crates/agentd-testkit/tests/qualification" / filename).read_text()
        ignored = re.findall(r'^\s*#\[ignore[^\n]*', source, re.MULTILINE)
        if [line.strip() for line in ignored] != [f'#[ignore = "{reason}"]']:
            raise RuntimeError("custody fixture must contain exactly its inventoried process case: " + selected)
        function = CASES[selected].split("::")[-1]
        if not re.search(r'#\[ignore = "' + re.escape(reason) + r'"\]\s*async fn ' + function + r'\(', source):
            raise RuntimeError("ignore annotation is not attached to the required case: " + selected)
    parent = (root / "crates/agentd-testkit/tests/qualification/history_custody.rs").read_text()
    if '#[path = "runtime_capabilities.rs"]\nmod runtime_capabilities;' not in parent:
        raise RuntimeError("runtime5 case must be linked into the shared qualification target")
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
    jobs = yaml.safe_load(workflow)["jobs"]
    custody = jobs["agentd-history-custody"]
    bootstrap = next(step for step in jobs["repo-guards"]["steps"] if step.get("name") == "Install source scanner and policy parser")
    if bootstrap.get("timeout-minutes") != 5 or "python3-yaml" not in bootstrap.get("run", "") or "python3 -c 'import yaml'" not in bootstrap.get("run", ""):
        raise RuntimeError("repository guards must explicitly install and verify the policy parser")
    workers = [step for step in custody["steps"] if step.get("name") == "Download shared task worker binary"]
    if len(workers) != 1 or workers[0].get("if") or workers[0].get("continue-on-error") or not workers[0].get("uses", "").startswith("actions/download-artifact@") or workers[0].get("with") != {"name": "everruns-worker", "path": "bin"}:
        raise RuntimeError("runtime5 requires exactly its same-run task worker artifact")
    invocations = {}
    for step in custody["steps"]:
        script = step.get("run", "").replace("\\\n", " ")
        for line in script.splitlines():
            tokens = shlex.split(line)
            if tokens[:2] != ["python3", "scripts/agentd/prove_cp_history_custody.py"]:
                continue
            if step.get("if") or step.get("continue-on-error"):
                raise RuntimeError("both custody cases must be unconditional required steps")
            flags = tokens[2:]
            if len(flags) not in (8, 10) or len(flags) % 2 or len(set(flags[::2])) * 2 != len(flags):
                raise RuntimeError("custody invocation must select exactly one explicit case and owned output")
            options = dict(zip(flags[::2], flags[1::2]))
            selected = options.get("--case")
            if selected not in CASES or selected in invocations:
                raise RuntimeError("both exact custody cases must run once")
            expected = {"--case": selected, "--server-bin": "bin/everruns-server", "--artifact-dir": "custody-bin",
                        "--out": "$RUNNER_TEMP/agentd-" + ("custody" if selected == "history" else "runtime5") + "-evidence"}
            if selected == "runtime5":
                expected["--worker-bin"] = "bin/everruns-worker"
            if options != expected:
                raise RuntimeError("custody invocation contract has wrong artifact, case or evidence")
            invocations[selected] = options
    if set(invocations) != set(CASES):
        raise RuntimeError("both history and runtime5 invocations are required")
    if any(re.search(r"\bcargo\s+(build|test)\b", step.get("run", "")) for step in custody["steps"]):
        raise RuntimeError("both custody cases must reuse the same inventoried build")
    if custody.get("timeout-minutes", 0) < 20:
        raise RuntimeError("custody job must retain bounded setup and both full case deadlines")
    diagnostics = next(step for step in custody["steps"] if step.get("name") == "Retain synthetic qualification diagnostics")
    for selected in CASES:
        output = "agentd-" + ("custody" if selected == "history" else "runtime5") + "-evidence"
        for filename in ("report.json", "command.json", "qualification.log", "server.log"):
            if output + "/" + filename not in diagnostics["with"]["path"]:
                raise RuntimeError("both cases must retain separate diagnostics")
    if "agentd-runtime5-evidence/worker.log" not in diagnostics["with"]["path"]:
        raise RuntimeError("runtime5 must retain its owned worker diagnostics")
    runner = (root / "scripts/agentd/prove_cp_history_custody.py").read_text()
    tree = ast.parse(runner)
    names = {node.id for node in ast.walk(tree) if isinstance(node, ast.Name)}
    for case in CASES.values():
        if case not in runner:
            raise RuntimeError("runner is missing an inventoried case")
    for required in ('report.get("executed_cases") != 1', '1 passed; 0 failed; 0 ignored;', 'validate_artifact'):
        if required not in runner or 'validate_artifact' not in names:
            raise RuntimeError("runner must fail closed on a filtered or wrong artifact: " + required)
    lists = [node for node in ast.walk(tree) if isinstance(node, ast.List)]
    exact = lambda node: any(isinstance(value, ast.Constant) and value.value == "--ignored" for value in node.elts) and any(isinstance(value, ast.Constant) and value.value == "--exact" for value in node.elts) and any(isinstance(value, ast.Name) and value.id == "case" for value in node.elts)
    if sum(exact(node) for node in lists) != 2:
        raise RuntimeError("runner must inventory and execute the selected exact ignored case")
    print("Both required custody cases are inventoried from one executable and gate CI.")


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
    inventory = {}
    for case in CASES.values():
        listing = subprocess.check_output([str(binary), "--list", "--ignored", "--exact", case], text=True)
        if [line for line in listing.splitlines() if line.endswith(": test")] != [f"{case}: test"]:
            raise RuntimeError("the artifact does not contain the required ignored qualification case: " + case)
        inventory[case] = 1
    directory = Path(output)
    directory.mkdir(parents=True, exist_ok=False)
    target = directory / "qualification"
    shutil.copyfile(binary, target)
    target.chmod(0o700)
    manifest = {
        "case": CASE,
        "inventory_version": 2,
        "cases": inventory,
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
