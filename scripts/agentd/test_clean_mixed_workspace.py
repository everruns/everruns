#!/usr/bin/env python3
"""Command-selection controls; never execute Cargo or clean a real target."""
import copy
import hashlib
import importlib.util
import json
from pathlib import Path
import subprocess
import tempfile
import sys
import types
import unittest

spec = importlib.util.spec_from_file_location('mixed_clean', Path(__file__).with_name('clean_mixed_workspace.py'))
cleaner = importlib.util.module_from_spec(spec); spec.loader.exec_module(cleaner)


class WorkspaceCleanup(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(); self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name); self.workspace = self.root / 'previous'; self.workspace.mkdir()
        (self.workspace / 'Cargo.toml').write_text('[workspace]\n')
        self.binary = self.root / 'staged-old'; self.binary.write_bytes(b'preserved old executable')
        self.sha = hashlib.sha256(self.binary.read_bytes()).hexdigest()
        self.revision = 'a' * 40; self.environment = {'CARGO_TARGET_DIR': str(self.root / 'shared-target')}
        packages = []
        for name in ('contracts', 'core'):
            directory = self.workspace / 'crates' / name; directory.mkdir(parents=True)
            manifest = directory / 'Cargo.toml'; manifest.write_text('[package]\nname="' + name + '"\n')
            packages.append({'id': 'path+' + directory.as_uri() + '#' + name + '@1.0.0',
                             'name': name, 'source': None, 'manifest_path': str(manifest)})
        self.members = [package['id'] for package in packages]
        # Even if metadata includes a nonmember, it must never enter cargo clean.
        packages.append({'id': 'registry+https://example.invalid/index#serde@1.0.0', 'source': 'registry+https://example.invalid/index'})
        self.metadata = {'workspace_root': str(self.workspace), 'workspace_members': self.members[:], 'packages': packages}
        self.calls = []; self.clean_fails = False; self.mutate_binary = False; self.metadata_fails = False; self.dirty = False

    def runner(self, args, **kwargs):
        self.calls.append(args)
        self.assertEqual(kwargs['cwd'], self.workspace)
        self.assertEqual(kwargs['env'], self.environment)
        self.assertTrue(kwargs['check'])
        if args[:3] == ['git', 'rev-parse', 'HEAD']: out = self.revision + '\n'
        elif args[:3] == ['git', 'status', '--porcelain']: out = ' M source.rs\n' if self.dirty else ''
        elif args[:2] == ['cargo', 'metadata']:
            if self.metadata_fails: raise subprocess.CalledProcessError(1, args)
            out = json.dumps(self.metadata)
        elif args[:2] == ['cargo', 'clean']:
            if self.clean_fails: raise subprocess.CalledProcessError(1, args)
            if self.mutate_binary: self.binary.write_bytes(b'wrong replacement')
            out = ''
        else: self.fail('unexpected command: ' + repr(args))
        return types.SimpleNamespace(stdout=out)

    def invoke(self, **kwargs):
        return cleaner.clean_workspace(self.workspace, kwargs.get('revision', 'a' * 40),
                                       kwargs.get('binary', self.binary), kwargs.get('sha', self.sha),
                                       run=self.runner, environment=self.environment)

    def assert_no_clean(self):
        self.assertFalse(any(args[:2] == ['cargo', 'clean'] for args in self.calls))

    def test_only_exact_old_workspace_ids_are_cleaned_and_old_binary_is_preserved(self):
        result = self.invoke()
        command = next(args for args in self.calls if args[:2] == ['cargo', 'clean'])
        self.assertEqual(command, ['cargo', 'clean', '--locked', '--manifest-path', str(self.workspace / 'Cargo.toml'),
                                   *[value for member in sorted(self.members) for value in ('--package', member)]])
        self.assertEqual(result['workspace_packages_cleaned'], sorted(self.members))
        self.assertTrue(result['old_binary_verified_after_cleanup'])
        self.assertEqual(cleaner.digest(self.binary), self.sha)

    def test_missing_ambiguous_foreign_or_spoofed_metadata_never_cleans(self):
        original = copy.deepcopy(self.metadata)
        mutations = [
            lambda m: m.update(workspace_members=[]),
            lambda m: m['workspace_members'].append(m['workspace_members'][0]),
            lambda m: m['packages'].pop(0),
            lambda m: m['packages'].append(copy.deepcopy(m['packages'][0])),
            lambda m: m.update(workspace_root=str(self.root)),
            lambda m: m['packages'][0].update(source='registry+foreign'),
            lambda m: m['packages'][0].update(manifest_path=str(self.root / 'Cargo.toml')),
            lambda m: m['packages'][0].update(id='path+' + self.root.as_uri() + '#contracts@1.0.0'),
        ]
        for mutate in mutations:
            with self.subTest(mutation=mutate):
                self.metadata = copy.deepcopy(original); mutate(self.metadata); self.calls = []
                with self.assertRaises(RuntimeError): self.invoke()
                self.assert_no_clean()

    def test_revision_mismatch_and_dirty_source_never_clean(self):
        for dirty, expected in [(False, 'b' * 40), (True, 'a' * 40)]:
            with self.subTest(dirty=dirty):
                self.dirty = dirty; self.calls = []
                with self.assertRaises(RuntimeError): self.invoke(revision=expected)
                self.assert_no_clean()

    def test_missing_or_wrong_old_executable_never_cleans(self):
        for binary, sha in [(self.root / 'absent', self.sha), (self.binary, '0' * 64)]:
            with self.subTest(binary=binary, sha=sha):
                self.calls = []
                with self.assertRaises(RuntimeError): self.invoke(binary=binary, sha=sha)
                self.assert_no_clean()

    def test_old_executable_inside_either_cleaned_tree_is_refused(self):
        for binary in (self.workspace / 'old-bin', Path(self.environment['CARGO_TARGET_DIR']) / 'old-bin'):
            with self.subTest(binary=binary):
                binary.parent.mkdir(parents=True, exist_ok=True); binary.write_bytes(self.binary.read_bytes()); self.calls = []
                with self.assertRaises(RuntimeError): self.invoke(binary=binary)
                self.assert_no_clean()

    def test_failed_metadata_and_failed_clean_propagate(self):
        self.metadata_fails = True
        with self.assertRaises(subprocess.CalledProcessError): self.invoke()
        self.assert_no_clean(); self.metadata_fails = False; self.clean_fails = True
        with self.assertRaises(subprocess.CalledProcessError): self.invoke()

    def test_staged_executable_is_verified_again_after_cleanup(self):
        self.mutate_binary = True
        with self.assertRaisesRegex(RuntimeError, 'changed during'): self.invoke()
        self.assertTrue(any(args[:2] == ['cargo', 'clean'] for args in self.calls))

    def test_cache_guard_requires_staging_hashing_cleanup_identity_and_controls(self):
        scripts = Path(__file__).resolve().parents[1]
        guard = scripts / 'check-agentd-mixed-cache.py'
        workflow = scripts.parent / '.github/workflows/agentd-mixed-protocol.yml'
        valid = workflow.read_text()
        mutations = [
            ('python3 scripts/agentd/clean_mixed_workspace.py', 'true'),
            ('--expected-revision "${{ steps.baseline.outputs.revision }}"', '--expected-revision other'),
            ('--sha256 "$old_sha256"', '--sha256 unchecked'),
            ('python3 -B scripts/agentd/test_clean_mixed_workspace.py', 'true'),
        ]
        for before, after in [('', ''), *mutations]:
            with self.subTest(before=before), tempfile.TemporaryDirectory() as directory:
                root = Path(directory); target = root / '.github/workflows/agentd-mixed-protocol.yml'
                target.parent.mkdir(parents=True); target.write_text(valid.replace(before, after, 1) if before else valid)
                script = root / 'scripts/check-agentd-mixed-cache.py'; script.parent.mkdir(); script.write_text(guard.read_text())
                result = subprocess.run([sys.executable, '-B', str(script)], capture_output=True, text=True)
                self.assertEqual(result.returncode == 0, not bool(before), result.stdout + result.stderr)

    def test_target_and_hashes_must_be_explicit(self):
        for target in ('', 'relative'):
            with self.subTest(target=target):
                self.environment['CARGO_TARGET_DIR'] = target
                with self.assertRaises(RuntimeError): self.invoke()
                self.assert_no_clean()


if __name__ == '__main__': unittest.main(verbosity=2)
