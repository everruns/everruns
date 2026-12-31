#!/usr/bin/env python3
"""Inventory same-run runtime binaries and require generic/hosted qualification."""
import argparse
import ast
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import shlex
import signal
import subprocess

ROOT = Path(__file__).resolve().parents[3]
FULL_RUST = "needs.changes.outputs.mode != 'pr' && needs.changes.outputs.rust == 'true'"
RUNTIME_IF = FULL_RUST + " && needs.changes.outputs.run_ci == 'true' && needs.changes.outputs.skip_slow_rust != 'true'"
FORBIDDEN = re.compile(r'\b(?:everruns-server|everruns-internal-protocol|everruns-agentd-hosted|everruns-edge|everruns-worker)\b|embedded-platform-docs|hosted-integration-catalog')
POSITIVE_CASES = {f'{binary}-{identity}-{source}' for binary in ('generic', 'hosted')
                  for identity, source in (('dev', 'none'), ('smoke-operator', 'file'))} | {'hosted-linked', 'hosted-env-file'}
REQUIRED_CASES = POSITIVE_CASES | {f'{binary}-local-{mode}' for binary in ('generic', 'hosted')
    for mode in ('malformed', 'oversize-declared', 'invalid-version')} | {
    'hosted-cp-' + mode for mode in ('malformed', 'oversize-declared', 'oversize-stream', 'unavailable', 'redirect', 'timeout')} | {'hosted-missing-token'}
DIAGNOSTICS = (
    'runtime-composition-controls.log', 'runtime-composition-validation.json',
    'runtime-composition-evidence/report.json', 'runtime-composition-evidence/*/result.json',
    'runtime-composition-cli/report.json', 'runtime-composition-cli/*/child.log',
    'runtime-composition-cli/*/child.json', 'runtime-composition-cli/*/cleanup.json',
    *('runtime-composition-evidence/*/' + child + '/' + name
      for child in ('first', 'reopen', 'child') for name in ('child.log', 'child.json', 'cleanup.json')),
)


def sha(path):
    with Path(path).open('rb') as handle:
        return hashlib.file_digest(handle, 'sha256').hexdigest()


def revision():
    return subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()


def identity():
    run = os.environ.get('GITHUB_RUN_ID'); attempt = os.environ.get('GITHUB_RUN_ATTEMPT')
    if not run or not attempt:
        raise RuntimeError('same-run artifact inventory requires GitHub run identity')
    return {'revision': revision(), 'run_id': run, 'run_attempt': attempt}


def same_run(manifest):
    current = identity()
    attempt = str(manifest.get('run_attempt', ''))
    return (manifest.get('revision') == current['revision'] and manifest.get('run_id') == current['run_id']
            and attempt.isdecimal() and 1 <= int(attempt) <= int(current['run_attempt']))


def check_tree(path):
    text = re.sub(r'\x1b\[[0-9;]*m', '', Path(path).read_text())
    if not re.search(r'^everruns-agentd v\d', text, re.MULTILINE) or FORBIDDEN.search(text):
        raise RuntimeError('generic normal/features graph contains a product dependency or is missing its root')


def native(path):
    path = Path(path)
    if not path.is_file() or path.is_symlink():
        raise RuntimeError('runtime artifact must be a regular native binary')
    with path.open('rb') as handle:
        if handle.read(4) != b'\x7fELF':
            raise RuntimeError('runtime artifact is not a native Linux binary')
    return path


def stage_generic(source, tree, output):
    check_tree(tree); source = native(source); output = Path(output)
    output.mkdir(parents=True, exist_ok=False)
    shutil.copyfile(source, output / 'agentd'); (output / 'agentd').chmod(0o700)
    shutil.copyfile(tree, output / 'normal-features.txt')
    manifest = {**identity(), 'schema': 1, 'binary': 'agentd', 'sha256': sha(output / 'agentd'),
                'normal_features_sha256': sha(output / 'normal-features.txt'),
                'package': 'everruns-agentd', 'profile': 'release-ci', 'generic_only': True}
    (output / 'generic-manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
    return manifest


def validate_generic(directory):
    directory = Path(directory); manifest = json.loads((directory / 'generic-manifest.json').read_text())
    if not same_run(manifest) or manifest.get('schema') != 1 or manifest.get('generic_only') is not True or manifest.get('binary') != 'agentd' or manifest.get('package') != 'everruns-agentd' or manifest.get('profile') != 'release-ci':
        raise RuntimeError('generic artifact identity or build selection mismatch')
    if sha(native(directory / 'agentd')) != manifest.get('sha256') or sha(directory / 'normal-features.txt') != manifest.get('normal_features_sha256'):
        raise RuntimeError('generic artifact checksum mismatch')
    check_tree(directory / 'normal-features.txt')
    return manifest


# The hosted runtime and the platform edge are subcommands of the server
# binary (`everruns-server agentd ...`, `everruns-server agentd edge ...`):
# the server artifact is inventoried as the hosted runtime.
def record_built(generic, server, output):
    generic = Path(generic); validate_generic(generic)
    paths = {'generic': generic / 'agentd', 'hosted': native(server)}
    manifest = {**identity(), 'schema': 1, 'binary_sha256': {name: sha(path) for name, path in paths.items()},
                'required_native_cases': len(REQUIRED_CASES), 'required_mock_controls': 24}
    Path(output).write_text(json.dumps(manifest, indent=2) + '\n')
    return manifest


def validate_built(generic, server, manifest):
    generic = Path(generic); validate_generic(generic); manifest = json.loads(Path(manifest).read_text())
    if not same_run(manifest) or manifest.get('schema') != 1 or manifest.get('required_native_cases') != 19 or manifest.get('required_mock_controls') != 24:
        raise RuntimeError('composition artifact source/run/case inventory mismatch')
    paths = {'generic': native(generic / 'agentd'), 'hosted': native(server)}
    hashes = {name: sha(path) for name, path in paths.items()}
    if manifest.get('binary_sha256') != hashes:
        raise RuntimeError('composition artifact checksum mismatch')
    for path in paths.values(): path.chmod(0o700)
    return manifest


def verify_report(path, manifest):
    report = json.loads(Path(path).read_text()); manifest = json.loads(Path(manifest).read_text())
    rows = report.get('cases')
    if report.get('status') != 'passed' or report.get('mocked') is not False or not isinstance(rows, list) or len(rows) != 19 or {row.get('name') for row in rows} != REQUIRED_CASES:
        raise RuntimeError('composition requires all nineteen distinct native cases')
    expected = {name: value for name, value in manifest['binary_sha256'].items() if name in ('generic', 'hosted')}
    if report.get('binary_sha256') != expected:
        raise RuntimeError('native case report used different binaries')
    for row in rows:
        result = row.get('result', {})
        if result.get('owned_alive') != []:
            raise RuntimeError('native case cleanup proof missing')
        if row['name'] in POSITIVE_CASES:
            if type(result.get('exit')) is not int or result.get('exit') != 0 or result.get('active_turn_at_SIGTERM') is not True or result.get('reopened_completed_messages') is not True or result.get('forced_cleanup') is not False:
                raise RuntimeError('native success case did not complete drain/reopen')
        elif type(result.get('exit')) is not int or result['exit'] == 0 or result.get('refusal_matched') is not True:
            raise RuntimeError('native refusal case did not refuse')
    return {'status': 'passed', 'native_cases': 19, 'binary_sha256': expected}


def cli_helps(generic, server, output):
    spec = importlib.util.spec_from_file_location('runtime_smoke', ROOT / 'scripts/agentd/runtime_composition/smoke.py')
    smoke = importlib.util.module_from_spec(spec); spec.loader.exec_module(smoke)
    output = Path(output); output.mkdir(parents=True, exist_ok=False)
    previous = signal.signal(signal.SIGTERM, lambda *_: (_ for _ in ()).throw(InterruptedError('CLI help interrupted')))
    report = {'status': 'running', 'cases': []}
    try:
        server = Path(server).resolve()
        for name, argv in [('generic', [Path(generic).resolve()]), ('hosted', [server, 'agentd']), ('edge', [server, 'agentd', 'edge'])]:
            directory = output / name; binary = argv[0]
            with smoke.OwnedChild([*map(str, argv), '--help'], smoke.child_env(output), directory) as child:
                if child.wait(15) != 0 or 'usage:' not in child.log.read_text().lower():
                    raise RuntimeError('runtime CLI help failed: ' + name)
            if child.receipt['forced_cleanup'] or child.receipt['owned_alive']:
                raise RuntimeError('runtime CLI help did not cleanly exit: ' + name)
            report['cases'].append({'name': name, 'sha256': sha(binary), 'exit': 0})
        report['status'] = 'passed'
    finally:
        signal.signal(signal.SIGTERM, previous)
        (output / 'report.json').write_text(json.dumps(report, indent=2) + '\n')
    return report


def evaluate(expression, values):
    if isinstance(expression, bool):
        return expression
    if not isinstance(expression, str):
        raise RuntimeError('unrecognized runtime composition condition')
    expression = expression.removeprefix('${{').removesuffix('}}').strip()
    expression = re.sub(r'needs\.changes\.outputs\.[a-z_][a-z0-9_]*', lambda match: repr(values.get(match.group(), 'false')), expression)
    def visit(node):
        if isinstance(node, ast.Constant) and type(node.value) in (bool, str):
            return node.value
        if isinstance(node, ast.BoolOp) and isinstance(node.op, (ast.And, ast.Or)):
            operands = [visit(value) for value in node.values]
            return all(operands) if isinstance(node.op, ast.And) else any(operands)
        if isinstance(node, ast.Compare) and all(isinstance(op, (ast.Eq, ast.NotEq)) for op in node.ops):
            operands = [visit(node.left), *(visit(value) for value in node.comparators)]
            return all((left == right) if isinstance(op, ast.Eq) else (left != right)
                       for left, op, right in zip(operands, node.ops, operands[1:]))
        raise RuntimeError('unsupported runtime composition condition node: ' + type(node).__name__)
    try:
        return bool(visit(ast.parse(expression.replace('&&', ' and ').replace('||', ' or '), mode='eval').body))
    except (SyntaxError, TypeError, ValueError) as error:
        raise RuntimeError('unrecognized runtime composition condition') from error


def check_product_image(root):
    import yaml
    dockerfile = (root / 'docker/Dockerfile.prebuilt').read_text()
    shard = dockerfile.split(' AS shard\n', 1)[1].split('\nFROM ', 1)[0]
    entries = [json.loads(line.removeprefix('ENTRYPOINT ')) for line in shard.splitlines() if line.startswith('ENTRYPOINT ')]
    # Every data plane role is plain agentd; `agentd edge` hands over to the
    # small edge binary beside it (`everruns-edge`, crates/agentd/src/main.rs).
    # The server binary stays out of this image.
    if entries != [['/app/agentd']]:
        raise RuntimeError('data plane image must start plain agentd')
    for binary in ('agentd', 'everruns-edge'):
        copy = 'COPY --chmod=0755 bin/${TARGETARCH}/' + binary + ' /app/' + binary
        if copy not in shard.splitlines():
            raise RuntimeError('data plane image must carry the generic agentd and the edge')
    if 'everruns-server' in shard:
        raise RuntimeError('data plane image must not carry the server binary')
    # Both images run the file service, which hands sandboxes the mount client.
    # Without it sandboxes silently fall back to copying the session's files.
    all_in_one = dockerfile.split(' AS everruns\n', 1)[1].split('\nFROM ', 1)[0]
    for name, stage in (('shard', shard), ('all-in-one', all_in_one)):
        if 'COPY --from=shard-dirs /out/fsdmount /app/fsdmount' not in stage.splitlines():
            raise RuntimeError(f'{name} image must carry fsdmount')
    # The server looks for both Node.js apps beside its binary.
    for app in ('ui', 'chat'):
        if not any(line.startswith(f'COPY --from={app}-files ') and line.endswith(f' /app /app/{app}') for line in all_in_one.splitlines()):
            raise RuntimeError(f'all-in-one image must carry {app} files')
    path = root / 'infra/docker-compose/docker-compose.yaml'
    if path.read_bytes() != (root / 'crates/cli/assets/docker-compose.yaml').read_bytes():
        raise RuntimeError('CLI and documented Compose definitions must match')
    services = yaml.safe_load(path.read_text())['services']
    if 'AGENTD_STORE' in services['edge']['environment'] or 'AGENTD_STORE' not in services['fsd']['environment']:
        raise RuntimeError('only the dedicated file service should mount the store on behalf of sandboxes')
    for name, role in [('agentd', 'node'), ('executor', 'executor'), ('edge', 'edge'), ('fsd', 'fsd')]:
        service = services[name]
        if 'entrypoint' in service or service['command'][0] != role:
            raise RuntimeError('Compose must preserve the published image role command contract')
    release = yaml.safe_load((root / '.github/workflows/docker-publish.yml').read_text())['jobs']['build-binaries']
    command = next(step['run'] for step in release['steps'] if step.get('name') == 'Build release binaries')
    if release.get('timeout-minutes') != 180:
        raise RuntimeError('release binary groups must retain the bounded 180-minute deadline')
    if release.get('runs-on') != "${{ matrix.arch == 'arm64' && 'ubuntu-24.04-arm' || 'ubuntu-latest' }}":
        raise RuntimeError('release binaries must build on free standard runners, never a paid larger runner')
    # The library compiles under the bounded job counts; the binary (its
    # ThinLTO link) then builds with the same features, uncapped.
    observed_server = r'''if [ "$pkg" = everruns-server ]; then
  lib_args=(-p "$pkg" --lib --features all-in-one)
  python3 .github/scripts/ci/observe_build.py -- cargo build --locked --release -j 2 "${lib_args[@]}" \
    || python3 .github/scripts/ci/observe_build.py -- cargo build --locked --release -j 1 "${lib_args[@]}"
  python3 .github/scripts/ci/observe_build.py -- cargo build --locked --release "${args[@]}"
else
  cargo build --locked --release "${args[@]}"
fi'''
    normalized = '\n'.join(line.strip() for line in command.splitlines())
    if '\n'.join(line.strip() for line in observed_server.splitlines()) not in normalized:
        raise RuntimeError('server release must observe both bounded job counts and retain release profile')
    if 'if [ "$pkg" = everruns-server ]; then\nargs+=(--features all-in-one)\nfi' not in normalized:
        raise RuntimeError('server release must retain all-in-one product composition')
    ordered = [
        'cargo tree --locked -p everruns-agentd --edges normal,features --prefix none',
        'python3 .github/scripts/ci/runtime_composition.py --check-tree',
        'cargo build --locked --release -p everruns-agentd --bin agentd',
        'cp target/release/agentd "out/$ARCH/agentd"',
        'cargo build --locked --release -p everruns-edge --bin everruns-edge',
        'cp target/release/everruns-edge "out/$ARCH/everruns-edge"',
        'exit 0',
        'server) bins=(everruns-server); pkg=everruns-server ;;',
    ]
    position = 0
    for part in ordered:
        position = command.find(part, position)
        if position < 0:
            raise RuntimeError('release generic must be built alone, in its own group, before the product build')
    generic_line = next(line.strip() for line in command.splitlines() if 'cargo build --locked --release -p everruns-agentd --bin agentd' in line)
    if generic_line != 'cargo build --locked --release -p everruns-agentd --bin agentd':
        raise RuntimeError('release generic build must select only the generic package')


def check_policy(root=ROOT):
    check_product_image(root)
    import yaml  # Producer artifact commands remain standard-library only.
    jobs = yaml.safe_load((root / '.github/workflows/ci.yml').read_text())['jobs']
    producer = jobs['build-binaries']; consumer = jobs.get('agentd-runtime-composition')
    filter_step = next(step for step in jobs['changes']['steps'] if step.get('id') == 'core_filter')
    filters = yaml.safe_load(filter_step['with']['filters'])['rust']
    if 'scripts/agentd/runtime_composition/**' not in filters:
        raise RuntimeError('runtime harness source changes must select full Rust qualification')
    if not consumer or consumer.get('needs') != ['changes', 'build-binaries'] or consumer.get('timeout-minutes') != 20 or 'continue-on-error' in consumer:
        raise RuntimeError('required runtime composition job or bounded same-run dependency missing')
    if 'agentd-runtime-composition' not in jobs['ci-success']['needs']:
        raise RuntimeError('runtime composition does not gate Build Check')
    steps = producer['steps']; generic = next((s for s in steps if s.get('name') == 'Build and preserve generic runtime'), None)
    product = next(s for s in steps if s.get('name') == 'Build CI binaries')
    if not generic or steps.index(generic) >= steps.index(product):
        raise RuntimeError('generic must be built alone and staged before product feature unification')
    command = generic['run']; build = 'cargo build --locked --profile release-ci -p everruns-agentd --bin agentd'
    tree = 'cargo tree --locked -p everruns-agentd --edges normal,features --prefix none'
    if command.count(build) != 1 or command.count('cargo build') != 1 or tree not in command or '--stage-generic target/release-ci/agentd' not in command or command.index(tree) >= command.index(build) or command.index(build) >= command.index('--stage-generic'):
        raise RuntimeError('generic-only build/tree/staging contract missing')
    # Reject another -p or feature flag appended to the otherwise matching command.
    if build not in command.splitlines() or any(token in command for token in ('--all-features', '--features', '-p everruns-agentd-hosted')):
        raise RuntimeError('generic build must select only the generic package')
    for required in ('args=(-p everruns-server --bin everruns-server --features everruns-server/all-in-one)',
                     'cargo build --locked --profile release-ci "${args[@]}"'):
        if required not in product['run']:
            raise RuntimeError('shared product build must build the server with the linked data plane')
    uploads = {s.get('with', {}).get('name'): s for s in steps if s.get('uses', '').startswith('actions/upload-artifact@')}
    for name in ('agentd-generic', 'agentd-runtime-composition-manifest'):
        if name not in uploads or uploads[name]['with'].get('if-no-files-found') != 'error':
            raise RuntimeError('required same-run runtime artifact missing: ' + name)
    recorder = next((s for s in steps if s.get('name') == 'Inventory runtime composition binaries'), None)
    if not recorder or steps.index(recorder) <= steps.index(product) or '--record-built' not in recorder['run']:
        raise RuntimeError('all built runtime hashes must be inventoried after the shared build')
    for mode, rust, run, skip in [('batch', 'true', 'true', 'false'), ('nightly', 'true', 'true', 'false'), ('full', 'true', 'true', 'false'), ('pr', 'true', 'true', 'false'), ('batch', 'false', 'true', 'false'), ('batch', 'true', 'false', 'false'), ('batch', 'true', 'true', 'true')]:
        values = {'needs.changes.outputs.mode': mode, 'needs.changes.outputs.rust': rust, 'needs.changes.outputs.run_ci': run,
                  'needs.changes.outputs.skip_slow_rust': skip, 'needs.changes.outputs.edge': 'false', 'needs.changes.outputs.docker': 'false'}
        required = mode != 'pr' and rust == run == 'true' and skip != 'true'
        if evaluate(consumer['if'], values) != required:
            raise RuntimeError('full Rust runtime composition must not skip')
        if required:
            if not evaluate(producer['if'], values) or not evaluate(generic['if'], values) or not evaluate(recorder['if'], values) or any(not evaluate(uploads[name]['if'], values) for name in ('agentd-generic', 'agentd-runtime-composition-manifest')):
                raise RuntimeError('full Rust must produce every runtime even without edge/docker flags')
    downloads = [s for s in consumer['steps'] if s.get('uses', '').startswith('actions/download-artifact@')]
    if {s['with'].get('name') for s in downloads} != {'agentd-generic', 'everruns-server', 'agentd-runtime-composition-manifest'} or any(set(s['with']) != {'name', 'path'} for s in downloads):
        raise RuntimeError('runtime artifacts must come from this workflow run')
    scripts = '\n'.join(s.get('run', '') for s in consumer['steps'])
    for required in ('--validate-built', 'python3 -B scripts/agentd/runtime_composition/test_smoke.py',
                     'python3 -B scripts/agentd/runtime_composition/smoke.py', '--verify-report', '--cli-helps'):
        if required not in scripts:
            raise RuntimeError('runtime native/control/CLI gate missing: ' + required)
    commands = []
    for step in consumer['steps']:
        for line in step.get('run', '').replace('\\\n', ' ').splitlines():
            commands.append(shlex.split(line))
    required_commands = [
        ['python3', '-B', 'scripts/agentd/runtime_composition/test_smoke.py', '>', '$RUNNER_TEMP/runtime-composition-controls.log', '2>&1'],
        ['python3', '-B', 'scripts/agentd/runtime_composition/smoke.py', '--generic-bin', '$PWD/bin/generic/agentd', '--server-bin', '$PWD/bin/server/everruns-server', '--out', '$RUNNER_TEMP/runtime-composition-evidence'],
        ['python3', '.github/scripts/ci/runtime_composition.py', '--verify-report', '$RUNNER_TEMP/runtime-composition-evidence/report.json', '--manifest', 'bin/inventory/runtime-composition-manifest.json'],
        ['python3', '.github/scripts/ci/runtime_composition.py', '--cli-helps', 'bin/generic', '--server-bin', 'bin/server/everruns-server', '--manifest', 'bin/inventory/runtime-composition-manifest.json', '--out', '$RUNNER_TEMP/runtime-composition-cli'],
        ['python3', '.github/scripts/ci/runtime_composition.py', '--validate-built', 'bin/generic', '--server-bin', 'bin/server/everruns-server', '--manifest', 'bin/inventory/runtime-composition-manifest.json', '--out', '$RUNNER_TEMP/runtime-composition-validation.json'],
    ]
    if any(commands.count(command) != 1 for command in required_commands):
        raise RuntimeError('runtime gates must execute once against the inventoried artifacts')
    if re.search(r'\bcargo\s+(build|test)\b', scripts) or any(s.get('continue-on-error') or s.get('if') for s in consumer['steps'] if 'run' in s):
        raise RuntimeError('runtime job must execute required checks without rebuilding or skipping')
    diagnostic = next((s for s in consumer['steps'] if s.get('name') == 'Retain synthetic runtime diagnostics'), None)
    expected = {'${{ runner.temp }}/' + path for path in DIAGNOSTICS}
    if not diagnostic or diagnostic.get('if') != 'always()' or set(diagnostic['with']['path'].splitlines()) != expected or diagnostic['with'].get('if-no-files-found') != 'error':
        raise RuntimeError('runtime diagnostics must use the explicit synthetic-only file inventory')
    source = ast.parse((root / 'scripts/agentd/runtime_composition/test_smoke.py').read_text())
    tests = [node for node in ast.walk(source) if isinstance(node, ast.FunctionDef) and node.name.startswith('test_')]
    if len(tests) != 24 or any(node.decorator_list for node in tests):
        raise RuntimeError('all twenty-four runtime smoke controls must remain executable')
    functions = {node.name: node for node in source.body if isinstance(node, ast.FunctionDef)}
    qualified = functions.get('qualified_result'); run = functions.get('run_controls')
    expected = ast.parse('result.wasSuccessful() and result.testsRun == 24 and not result.skipped', mode='eval').body
    if not qualified or len(qualified.body) != 1 or not isinstance(qualified.body[0], ast.Return) or ast.dump(qualified.body[0].value) != ast.dump(expected):
        raise RuntimeError('runtime control success requires actual twenty-four tests and no skips')
    expected_assignment = ast.parse('result = unittest.main(verbosity=2, exit=False).result').body[0]
    expected_condition = ast.parse('not qualified_result(result)', mode='eval').body
    if not run or len(run.body) != 2 or ast.dump(run.body[0]) != ast.dump(expected_assignment) or not isinstance(run.body[1], ast.If) or ast.dump(run.body[1].test) != ast.dump(expected_condition) or len(run.body[1].body) != 1 or not isinstance(run.body[1].body[0], ast.Raise):
        raise RuntimeError('runtime control entry point must fail closed on its executed result')
    entry = [node for node in source.body if isinstance(node, ast.If) and ast.dump(node.test) == ast.dump(ast.parse("__name__ == '__main__'", mode='eval').body)]
    if len(entry) != 1 or len(entry[0].body) != 1 or ast.dump(entry[0].body[0]) != ast.dump(ast.parse('run_controls()').body[0]):
        raise RuntimeError('runtime CI entry point must execute the strict result gate')
    print('Generic-only producer and nineteen-case runtime composition gate are required.')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    for name in ('check-policy', 'check-tree', 'stage-generic', 'record-built', 'validate-built', 'verify-report', 'cli-helps'):
        action.add_argument('--' + name, action='store_true' if name == 'check-policy' else 'store')
    parser.add_argument('--tree'); parser.add_argument('--server-bin'); parser.add_argument('--manifest'); parser.add_argument('--out')
    options = parser.parse_args()
    if options.check_policy: check_policy()
    elif options.check_tree: check_tree(options.check_tree)
    elif options.stage_generic: stage_generic(options.stage_generic, options.tree, options.out)
    elif options.record_built: record_built(options.record_built, options.server_bin, options.out)
    elif options.validate_built:
        result = validate_built(options.validate_built, options.server_bin, options.manifest)
        Path(options.out).write_text(json.dumps(result, indent=2) + '\n')
    elif options.verify_report: verify_report(options.verify_report, options.manifest)
    elif options.cli_helps:
        validate_built(options.cli_helps, options.server_bin, options.manifest)
        cli_helps(Path(options.cli_helps) / 'agentd', options.server_bin, options.out)


if __name__ == '__main__':
    main()
