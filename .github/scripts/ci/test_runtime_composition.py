#!/usr/bin/env python3
"""Fail-closed workflow, artifact and exact native-case controls; no Cargo/apps."""
import importlib.util
import json
import os
from pathlib import Path
import shutil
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
        paths = {name: root / name for name in ('generic-source', 'hosted', 'edge')}
        for name, path in paths.items(): path.write_bytes(b'\x7fELF' + name.encode())
        tree = root / 'tree.txt'; tree.write_text('everruns-agentd v0.9.0\neverruns-core feature "host"\n')
        policy.stage_generic(paths['generic-source'], tree, root / 'generic')
        manifest = root / 'runtime-manifest.json'
        policy.record_built(root / 'generic', paths['hosted'], paths['edge'], manifest)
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
            lambda jobs: product(jobs)['env'].update(BUILD_EDGE="${{ needs.changes.outputs.edge == 'true' || needs.changes.outputs.docker == 'true' }}"),
            lambda jobs: product(jobs).update(run=product(jobs)['run'].replace('-p everruns-agentd-hosted --bin agentd-hosted', '')),
            lambda jobs: diagnostic(jobs)['with'].update(path=diagnostic(jobs)['with']['path'].replace('${{ runner.temp }}/runtime-composition-evidence/report.json\n', '')),
            lambda jobs: diagnostic(jobs)['with'].update(path=diagnostic(jobs)['with']['path'] + '${{ runner.temp }}/runtime-composition-evidence/**\n'),
            lambda jobs: jobs['agentd-runtime-composition']['steps'][1]['with'].update({'run-id': 'unrelated'}),
            lambda jobs: jobs['build-binaries']['steps'].remove(next(s for s in jobs['build-binaries']['steps'] if s.get('with', {}).get('name') == 'agentd-hosted')),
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
            ('docker/Dockerfile.prebuilt', 'ENTRYPOINT ["/app/agentd-hosted"]', 'ENTRYPOINT ["/app/agentd"]'),
            ('docker/Dockerfile.prebuilt', 'COPY --chmod=0755 bin/${TARGETARCH}/agentd-hosted /app/agentd-hosted', ''),
            ('docker/Dockerfile.prebuilt', 'COPY --chmod=0755 bin/${TARGETARCH}/agentd /app/agentd', 'COPY --chmod=0755 bin/${TARGETARCH}/agentd-hosted /app/agentd'),
            ('infra/docker-compose/docker-compose.yaml', '    command: ["node",', '    entrypoint: ["/app/agentd-hosted"]\n    command: ["node",'),
            ('infra/docker-compose/docker-compose.yaml', '    command: ["edge",', '    command: ['),
            ('crates/cli/assets/docker-compose.yaml', '    command: ["edge",', '    command: ['),
            ('.github/workflows/docker-publish.yml', 'cargo build --locked --release -p everruns-agentd --bin agentd', 'cargo build --locked --release -p everruns-agentd --bin agentd -p everruns-agentd-hosted'),
            ('.github/workflows/docker-publish.yml', 'cp target/release/agentd "out/$ARCH/agentd"', 'true'),
            ('.github/workflows/docker-publish.yml', 'sha256sum --check "out/$ARCH/agentd.sha256"', 'true'),
            ('.github/workflows/docker-publish.yml', 'shard) bins=(agentd-hosted everruns-edge)', 'shard) bins=(agentd agentd-hosted everruns-edge)'),
        ]
        for path, before, after in mutations:
            with self.subTest(path=path, before=before), tempfile.TemporaryDirectory() as directory:
                root = Path(directory); self.fixture(root); file = root / path
                text = file.read_text(); self.assertIn(before, text); file.write_text(text.replace(before, after, 1))
                # Keep both public copies equal when testing the role contract itself.
                if path == 'infra/docker-compose/docker-compose.yaml':
                    (root / 'crates/cli/assets/docker-compose.yaml').write_bytes(file.read_bytes())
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
            actual = policy.validate_built(root / 'generic', paths['hosted'], paths['edge'], manifest)
            self.assertEqual((root / 'generic/agentd').read_bytes(), original)
            self.assertEqual(actual['binary_sha256']['generic'], policy.sha(root / 'generic/agentd'))
            # Re-running only a failed consumer reuses valid same-run producer
            # artifacts; a later attempt does not force another Cargo build.
            for file in (root / 'generic/generic-manifest.json', manifest):
                data = json.loads(file.read_text()); data['run_attempt'] = '1'; file.write_text(json.dumps(data))
            policy.validate_built(root / 'generic', paths['hosted'], paths['edge'], manifest)

    def test_artifact_bad_digest_revision_run_and_missing_binary_are_rejected(self):
        for field, value in [('revision', 'b' * 40), ('run_id', 'other'), ('run_attempt', '99'), ('required_native_cases', 0), ('required_mock_controls', 0)]:
            with self.subTest(field=field), tempfile.TemporaryDirectory() as directory, self.context(), patch.object(policy, 'revision', return_value='a' * 40):
                root = Path(directory); paths, manifest = self.binaries(root); data = json.loads(manifest.read_text()); data[field] = value; manifest.write_text(json.dumps(data))
                with self.assertRaises(RuntimeError): policy.validate_built(root / 'generic', paths['hosted'], paths['edge'], manifest)
        for mutation in ('digest', 'missing-edge', 'wrong-generic-graph'):
            with self.subTest(mutation=mutation), tempfile.TemporaryDirectory() as directory, self.context(), patch.object(policy, 'revision', return_value='a' * 40):
                root = Path(directory); paths, manifest = self.binaries(root)
                if mutation == 'digest': paths['hosted'].write_bytes(b'\x7fELFtampered')
                elif mutation == 'missing-edge': paths['edge'].unlink()
                else:
                    tree = root / 'generic/normal-features.txt'; tree.write_text('everruns-agentd v1.0\neverruns-server v1.0\n')
                    meta = root / 'generic/generic-manifest.json'; data = json.loads(meta.read_text()); data['normal_features_sha256'] = policy.sha(tree); meta.write_text(json.dumps(data))
                with self.assertRaises(RuntimeError): policy.validate_built(root / 'generic', paths['hosted'], paths['edge'], manifest)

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
                'binary_sha256': {k: v for k, v in data['binary_sha256'].items() if k != 'edge'}}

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


if __name__ == '__main__': unittest.main(verbosity=2)
