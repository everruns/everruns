#!/usr/bin/env python3
"""Fail-closed workflow, artifact and exact native-case controls; no Cargo/apps."""
import importlib.util
import json
import os
from pathlib import Path
import shutil
import signal
import time
import subprocess
import sys
import tempfile
import types
import unittest
from unittest.mock import patch
import yaml

ROOT = Path(__file__).resolve().parents[3]
spec = importlib.util.spec_from_file_location('composition_policy', Path(__file__).with_name('runtime_composition.py'))
policy = importlib.util.module_from_spec(spec)
spec.loader.exec_module(policy)


class CompositionPolicy(unittest.TestCase):
    def fixture(self, root):
        for name in ('.github/workflows/ci.yml', 'scripts/agentd/runtime_composition/test_smoke.py',
                     'docker/Dockerfile.prebuilt', 'infra/docker-compose/docker-compose.yaml',
                     'crates/cli/assets/docker-compose.yaml', '.github/workflows/docker-publish.yml'):
            path = root / name; path.parent.mkdir(parents=True, exist_ok=True); shutil.copyfile(ROOT / name, path)

    def binaries(self, root):
        paths = {name: root / name for name in ('generic-source', 'server')}
        for name, path in paths.items(): path.write_bytes(b'\x7fELF' + name.encode())
        tree = root / 'tree.txt'; tree.write_text('everruns-agentd v0.9.0\neverruns-core feature "host"\n')
        policy.stage_generic(paths['generic-source'], tree, root / 'generic')
        manifest = root / 'runtime-manifest.json'
        policy.record_built(root / 'generic', paths['server'], manifest)
        return paths, manifest

    def context(self):
        return patch.dict(os.environ, {'GITHUB_RUN_ID': '100', 'GITHUB_RUN_ATTEMPT': '2'})

    def test_current_workflow_requires_full_runtime_matrix(self):
        policy.check_policy(ROOT)
        for expression in ('f()', 'True or f()', 'thing.attribute', '[True]', '1', 'not True'):
            with self.subTest(expression=expression):
                with self.assertRaises(RuntimeError): policy.evaluate(expression, {})
        self.assertTrue(policy.evaluate("('a' == 'a' && True) || 'a' != 'a'", {}))
        self.assertFalse(policy.evaluate("'a' != 'a' || False", {}))

    def test_missing_build_skip_gate_artifact_and_diagnostics_are_rejected(self):
        def generic(jobs): return next(s for s in jobs['build-binaries']['steps'] if s.get('name') == 'Build and preserve generic runtime')
        def product(jobs): return next(s for s in jobs['build-binaries']['steps'] if s.get('name') == 'Build CI binaries')
        def diagnostic(jobs): return next(s for s in jobs['agentd-runtime-composition']['steps'] if s.get('name') == 'Retain synthetic runtime diagnostics')
        mutations = [
            lambda jobs: jobs.pop('agentd-runtime-composition'),
            lambda jobs: next(step for step in jobs['changes']['steps'] if step.get('id') == 'core_filter')['with'].update(filters=next(step for step in jobs['changes']['steps'] if step.get('id') == 'core_filter')['with']['filters'].replace('scripts/agentd/runtime_composition/**', 'scripts/unrelated/**')),
            lambda jobs: jobs['agentd-runtime-composition'].update({'if': False}),
            lambda jobs: jobs['ci-success']['needs'].remove('agentd-runtime-composition'),
            lambda jobs: generic(jobs).update({'if': False}),
            lambda jobs: generic(jobs).update(run=generic(jobs)['run'].replace('--bin agentd\n', '--bin agentd -p everruns-agentd-hosted\n')),
            lambda jobs: generic(jobs).update(run=generic(jobs)['run'].replace('--edges normal,features', '--edges normal,features,dev')),
            lambda jobs: product(jobs).update(run=product(jobs)['run'].replace(' --features everruns-server/all-in-one', '')),
            lambda jobs: diagnostic(jobs)['with'].update(path=diagnostic(jobs)['with']['path'].replace('${{ runner.temp }}/runtime-composition-evidence/report.json\n', '')),
            lambda jobs: diagnostic(jobs)['with'].update(path=diagnostic(jobs)['with']['path'] + '${{ runner.temp }}/runtime-composition-evidence/**\n'),
            lambda jobs: jobs['agentd-runtime-composition']['steps'][1]['with'].update({'run-id': 'unrelated'}),
            lambda jobs: jobs['build-binaries']['steps'].remove(next(s for s in jobs['build-binaries']['steps'] if s.get('with', {}).get('name') == 'agentd-generic')),
            lambda jobs: jobs['agentd-runtime-composition']['steps'].remove(next(s for s in jobs['agentd-runtime-composition']['steps'] if s.get('name') == 'Require generic hosted and edge CLI help')),
        ]
        for index, mutate in enumerate(mutations):
            with self.subTest(mutation=index), tempfile.TemporaryDirectory() as directory:
                root = Path(directory); self.fixture(root); path = root / '.github/workflows/ci.yml'
                workflow = yaml.safe_load(path.read_text()); mutate(workflow['jobs']); path.write_text(yaml.safe_dump(workflow))
                with self.assertRaises(RuntimeError): policy.check_policy(root)

    def test_product_image_and_published_compose_roles_cannot_drift(self):
        policy.check_product_image(ROOT)
        mutations = [
            ('docker/Dockerfile.prebuilt', 'ENTRYPOINT ["/app/agentd"]', 'ENTRYPOINT ["/app/everruns-server", "agentd"]'),
            ('docker/Dockerfile.prebuilt', 'ENTRYPOINT ["/app/agentd"]', 'ENTRYPOINT ["/app/everruns-server"]'),
            ('docker/Dockerfile.prebuilt', 'COPY --chmod=0755 bin/${TARGETARCH}/agentd /app/agentd\nCOPY --chmod=0755 bin/${TARGETARCH}/everruns-edge /app/everruns-edge\n', 'COPY --chmod=0755 bin/${TARGETARCH}/agentd /app/agentd\n'),
            ('docker/Dockerfile.prebuilt', 'COPY --chmod=0755 bin/${TARGETARCH}/everruns-edge /app/everruns-edge\n', 'COPY --chmod=0755 bin/${TARGETARCH}/everruns-edge /app/everruns-edge\nCOPY --chmod=0755 bin/${TARGETARCH}/everruns-server /app/everruns-server\n'),
            ('docker/Dockerfile.prebuilt', 'COPY --chmod=0755 bin/${TARGETARCH}/agentd /app/agentd', 'COPY --chmod=0755 bin/${TARGETARCH}/everruns-server /app/agentd'),
            ('docker/Dockerfile.prebuilt', 'COPY --from=shard-dirs /out/fsdmount /app/fsdmount\n', ''),
            ('docker/Dockerfile.prebuilt', 'COPY --from=shard-dirs /out/fsdmount /app/fsdmount\nCOPY --from=ui-files', 'COPY --from=ui-files'),
            ('infra/docker-compose/docker-compose.yaml', '    command: ["node",', '    entrypoint: ["/app/everruns-server"]\n    command: ["node",'),
            ('infra/docker-compose/docker-compose.yaml', '    command: ["edge",', '    command: ['),
            ('infra/docker-compose/docker-compose.yaml', '      AGENTD_EDGE_AGENTD: http://agentd:7000', '      AGENTD_EDGE_AGENTD: http://agentd:7000\n      AGENTD_STORE: file:///store'),
            ('crates/cli/assets/docker-compose.yaml', '    command: ["edge",', '    command: ['),
            ('.github/workflows/docker-publish.yml', 'cargo build --locked --release -p everruns-agentd --bin agentd', 'cargo build --locked --release -p everruns-agentd --bin agentd -p everruns-agentd-hosted'),
            ('.github/workflows/docker-publish.yml', 'cp target/release/agentd "out/$ARCH/agentd"', 'true'),
            ('.github/workflows/docker-publish.yml', 'cp target/release/everruns-edge "out/$ARCH/everruns-edge"', 'true'),
            ('.github/workflows/docker-publish.yml', '            exit 0\n          fi\n          case', '          fi\n          case'),
            ('.github/workflows/docker-publish.yml', 'server) bins=(everruns-server)', 'shard) bins=(everruns-server)'),
        ]
        for path, before, after in mutations:
            with self.subTest(path=path, before=before), tempfile.TemporaryDirectory() as directory:
                root = Path(directory); self.fixture(root); file = root / path
                text = file.read_text(); self.assertIn(before, text); file.write_text(text.replace(before, after, 1))
                # Keep both public copies equal when testing the role contract itself.
                if path == 'infra/docker-compose/docker-compose.yaml':
                    (root / 'crates/cli/assets/docker-compose.yaml').write_bytes(file.read_bytes())
                with self.assertRaises(RuntimeError): policy.check_product_image(root)

    def test_server_image_deadline_and_observation_cannot_drift(self):
        mutations = [
            ('    timeout-minutes: 180\n', '    timeout-minutes: 120\n'),
            ('    timeout-minutes: 180\n', '    timeout-minutes: 240\n'),
            ("|| 'ubuntu-latest' }}", "|| 'saas-8core-ubuntu-2404' }}"),
            ('python3 .github/scripts/ci/observe_build.py -- cargo build --locked --release -j 2',
             'cargo build --locked --release -j 2'),
            ('python3 .github/scripts/ci/observe_build.py -- cargo build --locked --release -j 1',
             'cargo build --locked --release -j 1'),
            ('--release -j 2 "${lib_args[@]}"', '--release -j 3 "${lib_args[@]}"'),
            ('--release -j 1 "${lib_args[@]}"', '--release -j 2 "${lib_args[@]}"'),
            ('lib_args=(-p "$pkg" --lib --features all-in-one)', 'lib_args=(-p "$pkg" --lib)'),
            ('|| python3 .github/scripts/ci/observe_build.py', '&& python3 .github/scripts/ci/observe_build.py'),
            ('cargo build --locked --release "${args[@]}"', 'cargo build --locked --profile release-ci "${args[@]}"'),
            ('args+=(--features all-in-one)', 'args+=(--features hosted)'),
            ('if [ "$pkg" = everruns-server ]; then', 'if [ "$GROUP" = tools ]; then'),
        ]
        for before, after in mutations:
            with self.subTest(before=before), tempfile.TemporaryDirectory() as directory:
                root = Path(directory); self.fixture(root)
                path = root / '.github/workflows/docker-publish.yml'
                original = path.read_text(); self.assertIn(before, original)
                path.write_text(original.replace(before, after, 1))
                with self.assertRaises(RuntimeError): policy.check_product_image(root)

    def test_generic_build_must_precede_product_unification(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory); self.fixture(root); path = root / '.github/workflows/ci.yml'
            workflow = yaml.safe_load(path.read_text()); steps = workflow['jobs']['build-binaries']['steps']
            generic = next(s for s in steps if s.get('name') == 'Build and preserve generic runtime')
            steps.remove(generic); steps.append(generic); path.write_text(yaml.safe_dump(workflow))
            with self.assertRaisesRegex(RuntimeError, 'before product'): policy.check_policy(root)

    def test_generic_normal_features_graph_rejects_each_product_edge(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'tree'
            for forbidden in ('everruns-server v1.0', 'everruns-internal-protocol v1.0', 'everruns-agentd-hosted v1.0',
                              'everruns-edge v1.0', 'everruns-worker v1.0', 'everruns-capabilities feature "embedded-platform-docs"',
                              'everruns-capabilities feature "hosted-integration-catalog"'):
                with self.subTest(forbidden=forbidden):
                    path.write_text('everruns-agentd v0.9.0\n' + forbidden)
                    with self.assertRaises(RuntimeError): policy.check_tree(path)
            path.write_text('\x1b[1meverruns-agentd v0.9.0\x1b[0m\n')
            policy.check_tree(path)  # CI sets CARGO_TERM_COLOR=always.
            path.write_text('everruns-core v0.9.0')
            with self.assertRaises(RuntimeError): policy.check_tree(path)

    def test_preserved_generic_survives_later_product_source_overwrite(self):
        with tempfile.TemporaryDirectory() as directory, self.context(), patch.object(policy, 'revision', return_value='a' * 40):
            root = Path(directory); paths, manifest = self.binaries(root)
            original = (root / 'generic/agentd').read_bytes(); paths['generic-source'].write_bytes(b'\x7fELFunified product')
            actual = policy.validate_built(root / 'generic', paths['server'], manifest)
            self.assertEqual((root / 'generic/agentd').read_bytes(), original)
            self.assertEqual(actual['binary_sha256']['generic'], policy.sha(root / 'generic/agentd'))
            # Re-running only a failed consumer reuses valid same-run producer
            # artifacts; a later attempt does not force another Cargo build.
            for file in (root / 'generic/generic-manifest.json', manifest):
                data = json.loads(file.read_text()); data['run_attempt'] = '1'; file.write_text(json.dumps(data))
            policy.validate_built(root / 'generic', paths['server'], manifest)

    def test_artifact_bad_digest_revision_run_and_missing_binary_are_rejected(self):
        for field, value in [('revision', 'b' * 40), ('run_id', 'other'), ('run_attempt', '99'), ('required_native_cases', 0), ('required_mock_controls', 0)]:
            with self.subTest(field=field), tempfile.TemporaryDirectory() as directory, self.context(), patch.object(policy, 'revision', return_value='a' * 40):
                root = Path(directory); paths, manifest = self.binaries(root); data = json.loads(manifest.read_text()); data[field] = value; manifest.write_text(json.dumps(data))
                with self.assertRaises(RuntimeError): policy.validate_built(root / 'generic', paths['server'], manifest)
        for mutation in ('digest', 'missing-server', 'wrong-generic-graph'):
            with self.subTest(mutation=mutation), tempfile.TemporaryDirectory() as directory, self.context(), patch.object(policy, 'revision', return_value='a' * 40):
                root = Path(directory); paths, manifest = self.binaries(root)
                if mutation == 'digest': paths['server'].write_bytes(b'\x7fELFtampered')
                elif mutation == 'missing-server': paths['server'].unlink()
                else:
                    tree = root / 'generic/normal-features.txt'; tree.write_text('everruns-agentd v1.0\neverruns-server v1.0\n')
                    meta = root / 'generic/generic-manifest.json'; data = json.loads(meta.read_text()); data['normal_features_sha256'] = policy.sha(tree); meta.write_text(json.dumps(data))
                with self.assertRaises(RuntimeError): policy.validate_built(root / 'generic', paths['server'], manifest)

    def report(self, manifest):
        data = json.loads(manifest.read_text())
        rows = []
        for name in sorted(policy.REQUIRED_CASES):
            result = {'owned_alive': []}
            if name in policy.POSITIVE_CASES:
                result.update(exit=0, active_turn_at_SIGTERM=True, reopened_completed_messages=True, forced_cleanup=False)
            else: result.update(exit=2, refusal_matched=True)
            rows.append({'name': name, 'result': result})
        return {'status': 'passed', 'mocked': False, 'cases': rows,
                'binary_sha256': data['binary_sha256']}

    def test_native_report_requires_exact_cases_real_binary_hashes_and_cleanup(self):
        with tempfile.TemporaryDirectory() as directory, self.context(), patch.object(policy, 'revision', return_value='a' * 40):
            root = Path(directory); _, manifest = self.binaries(root); good = self.report(manifest); path = root / 'report.json'
            path.write_text(json.dumps(good)); self.assertEqual(policy.verify_report(path, manifest)['native_cases'], 19)
            mutations = [lambda d: d.update(cases=[]), lambda d: d['cases'].pop(), lambda d: d.update(mocked=True),
                         lambda d: d['binary_sha256'].update(generic='0' * 64),
                         lambda d: d['cases'][0].update(name=d['cases'][1]['name']),
                         lambda d: d['cases'][0]['result'].update(owned_alive=[123])]
            for index, mutate in enumerate(mutations):
                with self.subTest(mutation=index):
                    data = json.loads(json.dumps(good)); mutate(data); path.write_text(json.dumps(data))
                    with self.assertRaises(RuntimeError): policy.verify_report(path, manifest)

    def test_control_inventory_cannot_be_filtered_to_zero(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory); self.fixture(root); path = root / 'scripts/agentd/runtime_composition/test_smoke.py'
            path.write_text(path.read_text().replace('def test_', 'def disabled_'))
            with self.assertRaisesRegex(RuntimeError, 'twenty-four'): policy.check_policy(root)

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory); self.fixture(root); path = root / 'scripts/agentd/runtime_composition/test_smoke.py'
            path.write_text(path.read_text().replace('result.testsRun == 24', 'True'))
            with self.assertRaisesRegex(RuntimeError, 'actual twenty-four'): policy.check_policy(root)
        controls_path = ROOT / 'scripts/agentd/runtime_composition'
        sys.path.insert(0, str(controls_path))
        try:
            spec = importlib.util.spec_from_file_location('runtime_control_gate', controls_path / 'test_smoke.py')
            controls = importlib.util.module_from_spec(spec); spec.loader.exec_module(controls)
        finally:
            sys.path.pop(0)
        for count, skipped, success, accepted in ((24, [], True, True), (0, [], True, False),
                (23, [], True, False), (25, [], True, False), (24, [('case', 'skip')], True, False), (24, [], False, False)):
            with self.subTest(executed=count, skipped=bool(skipped), success=success):
                result = types.SimpleNamespace(testsRun=count, skipped=skipped, wasSuccessful=lambda: success)
                with patch.object(controls.unittest, 'main', return_value=types.SimpleNamespace(result=result)) as main:
                    if accepted: controls.run_controls()
                    else:
                        with self.assertRaises(SystemExit) as stopped: controls.run_controls()
                        self.assertNotIn(stopped.exception.code, (0, None))
                    self.assertIs(main.call_args.kwargs['exit'], False)

    def test_producer_import_and_stage_are_standard_library_only(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory); binary = root / 'source'; binary.write_bytes(b'\x7fELFfixture')
            tree = root / 'tree'; tree.write_text('everruns-agentd v0.9.0\n')
            git = root / 'git'; git.write_text('#!/bin/sh\nprintf "%s\\n" ' + 'a' * 40 + '\n'); git.chmod(0o700)
            env = dict(os.environ, PATH=str(root) + os.pathsep + os.environ['PATH'], GITHUB_RUN_ID='100', GITHUB_RUN_ATTEMPT='2')
            script = Path(policy.__file__).resolve()
            imported = subprocess.run([sys.executable, '-S', '-c', "import importlib.util; s=importlib.util.spec_from_file_location('producer', " + repr(str(script)) + "); m=importlib.util.module_from_spec(s); s.loader.exec_module(m)"], env=env, capture_output=True, text=True)
            self.assertEqual(imported.returncode, 0, imported.stderr)
            staged = subprocess.run([sys.executable, '-S', str(script), '--stage-generic', str(binary), '--tree', str(tree), '--out', str(root / 'generic')], env=env, capture_output=True, text=True)
            self.assertEqual(staged.returncode, 0, staged.stderr)
            self.assertEqual((root / 'generic/agentd').read_bytes(), binary.read_bytes())


class BuildObserver(unittest.TestCase):
    script = ROOT / '.github/scripts/ci/observe_build.py'

    def command(self, code):
        return [sys.executable, '-B', str(self.script), '--interval', '0.03', '--',
                sys.executable, '-c', code]

    def records(self, output):
        return [json.loads(line.removeprefix('build-observer ')) for line in output.splitlines()
                if line.startswith('build-observer ')]

    def wait_file(self, path, process):
        deadline = time.monotonic() + 5
        while not path.exists():
            if process.poll() is not None:
                self.fail('fake build exited before readiness: ' + process.communicate()[0])
            if time.monotonic() >= deadline:
                self.fail('fake build readiness timed out')
            time.sleep(0.01)

    def assert_clean(self, output):
        final = self.records(output)[-1]
        self.assertTrue(final['cleanup_complete'], final)
        self.assertEqual(final['survivors'], [])
        for identity in final['observed']:
            path = Path('/proc') / str(identity['pid']) / 'stat'
            if path.exists():
                self.assertNotEqual(path.read_text().rsplit(')', 1)[1].split()[19], identity['start'])
        return final

    def test_observes_cpu_rss_labels_without_full_arguments_and_preserves_exit(self):
        code = ("import ctypes,time; ctypes.CDLL(None).prctl(15,b'rustc',0,0,0); "
                "end=time.monotonic()+0.3\nwhile time.monotonic()<end: pass\n"
                "print('child-output',flush=True); raise SystemExit(7)")
        command = self.command(code) + ['--crate-name', 'fake_crate', '--crate-type', 'lib',
                                       '--secret', 'must-not-be-logged']
        result = subprocess.run(command, capture_output=True, text=True, timeout=10)
        self.assertEqual(result.returncode, 7, result.stderr)
        self.assertIn('child-output', result.stdout)
        self.assertNotIn('must-not-be-logged', result.stdout)
        samples = [row for row in self.records(result.stdout) if row['phase'] == 'progress']
        self.assertGreaterEqual(len(samples), 2)
        self.assertGreater(max(row['sampled_cpu_seconds'] for row in samples), 0)
        compiler = [child for row in samples for child in row['processes'] if child.get('crate') == 'fake_crate']
        self.assertTrue(compiler, result.stdout)
        self.assertTrue(all(child['rss_bytes'] > 0 and child['phase'] == 'compiler' for child in compiler))
        self.assert_clean(result.stdout)

    def test_reaps_detached_grandchild_after_successful_leader_exit(self):
        with tempfile.TemporaryDirectory() as directory:
            marker = Path(directory) / 'child'
            grandchild = ("import os,signal,time; from pathlib import Path; "
                          "signal.signal(signal.SIGTERM,signal.SIG_IGN); "
                          f"Path({str(marker)!r}).write_text(str(os.getpid())); time.sleep(30)")
            code = ("import subprocess,sys,time; from pathlib import Path; "
                    f"subprocess.Popen([sys.executable,'-c',{grandchild!r}],start_new_session=True); "
                    f"p=Path({str(marker)!r})\nwhile not p.exists(): time.sleep(0.01)")
            result = subprocess.run(self.command(code), capture_output=True, text=True, timeout=12)
            self.assertEqual(result.returncode, 0, result.stderr)
            final = self.assert_clean(result.stdout)
            self.assertFalse(Path('/proc', marker.read_text()).exists())
            self.assertTrue(any(row['signal'] == 'SIGKILL' for row in final['signals']))

    def test_repeated_cancellation_cleans_owned_children_and_preserves_unrelated_process(self):
        unrelated = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(30)'])
        process = None
        try:
            with tempfile.TemporaryDirectory() as directory:
                marker = Path(directory) / 'ready'
                code = ("import signal,time; from pathlib import Path; "
                        "signal.signal(signal.SIGTERM,signal.SIG_IGN); "
                        f"Path({str(marker)!r}).write_text('ready'); time.sleep(30)")
                process = subprocess.Popen(self.command(code), stdout=subprocess.PIPE,
                                           stderr=subprocess.PIPE, text=True)
                self.wait_file(marker, process)
                process.send_signal(signal.SIGTERM)
                time.sleep(0.1)
                process.send_signal(signal.SIGINT)
                output, error = process.communicate(timeout=10)
                # Both standard signals can be pending while spawn ownership
                # is still protected. Their delivery order need not match send
                # order; the exit must identify the first actually handled one.
                final = self.assert_clean(output)
                self.assertIn(final['cancelled_signal'], (signal.SIGTERM, signal.SIGINT))
                self.assertEqual(process.returncode, 128 + final['cancelled_signal'], error)
                self.assertIsNone(unrelated.poll())
                self.assertNotIn(unrelated.pid, [row['pid'] for sample in self.records(output)
                                                for row in sample.get('processes', [])])
        finally:
            if process is not None and process.poll() is None:
                process.kill(); process.wait()
            unrelated.kill(); unrelated.wait()

    def test_cancellation_in_spawn_assignment_window_is_owned(self):
        # Queue TERM from inside Popen while the helper has blocked cancellation.
        # It must be delivered after assignment, then use the existing finally.
        code = ("import importlib.util,os,signal,sys; "
                f"s=importlib.util.spec_from_file_location('observer',{str(self.script)!r}); "
                "m=importlib.util.module_from_spec(s); s.loader.exec_module(m); original=m.subprocess.Popen\n"
                "def spawn(*args,**kwargs):\n"
                " os.kill(os.getpid(),signal.SIGTERM)\n"
                " return original(*args,**kwargs)\n"
                "m.subprocess.Popen=spawn\n"
                "m.run_owned_cargo([sys.executable,'-c','import time; time.sleep(30)'],"
                "cwd=None,env=None,stdout=None,stderr=None,receipt=m.emit,term_timeout=0.2,kill_timeout=1)")
        result = subprocess.run([sys.executable, '-B', '-c', code], capture_output=True, text=True, timeout=5)
        self.assertEqual(result.returncode, 143, result.stderr)
        self.assert_clean(result.stdout)


if __name__ == '__main__': unittest.main(verbosity=2)
