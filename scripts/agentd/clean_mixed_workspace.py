#!/usr/bin/env python3
"""Retire only old workspace build artifacts after preserving its executable."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
from urllib.parse import unquote, urlsplit


def digest(path):
    with Path(path).open('rb') as handle:
        return hashlib.file_digest(handle, 'sha256').hexdigest()


def workspace_packages(metadata, workspace):
    """Validate explicit local package IDs; never infer a package from its name."""
    if not isinstance(metadata, dict) or metadata.get('workspace_root') != str(workspace):
        raise RuntimeError('metadata workspace root differs from the pinned old checkout')
    members = metadata.get('workspace_members')
    packages = metadata.get('packages')
    if not isinstance(members, list) or not members or any(not isinstance(value, str) for value in members) or len(set(members)) != len(members):
        raise RuntimeError('workspace members are missing or ambiguous')
    if not isinstance(packages, list) or any(not isinstance(value, dict) or not isinstance(value.get('id'), str) for value in packages):
        raise RuntimeError('metadata packages are missing or malformed')
    by_id = {package['id']: package for package in packages}
    if len(by_id) != len(packages):
        raise RuntimeError('metadata contains ambiguous package IDs')
    for member in members:
        package = by_id.get(member)
        if package is None:
            raise RuntimeError('a workspace member is missing from package metadata')
        manifest_value = package.get('manifest_path')
        if not isinstance(manifest_value, str):
            raise RuntimeError('workspace package has no manifest')
        manifest = Path(manifest_value).resolve()
        if not manifest.is_relative_to(workspace) or manifest.name != 'Cargo.toml' or not manifest.is_file() or package.get('source') is not None:
            raise RuntimeError('workspace member is not a local old-checkout package')
        location, separator, fragment = member.partition('#')
        parsed = urlsplit(location.removeprefix('path+'))
        if not location.startswith('path+file://') or not separator or not fragment or parsed.netloc or Path(unquote(parsed.path)).resolve() != manifest.parent:
            raise RuntimeError('package ID does not identify its old-checkout manifest')
    return sorted(members)


def clean_workspace(workspace, expected_revision, old_binary, expected_sha256, *, run=subprocess.run, environment=None):
    environment = os.environ if environment is None else environment
    workspace = Path(workspace).resolve(); old_binary = Path(old_binary).resolve()
    if not re.fullmatch(r'[0-9a-f]{40}', expected_revision) or not re.fullmatch(r'[0-9a-f]{64}', expected_sha256):
        raise RuntimeError('old source revision and executable digest must be explicit full hashes')
    target_value = environment.get('CARGO_TARGET_DIR', '')
    if not target_value or not Path(target_value).is_absolute():
        raise RuntimeError('the shared Cargo target must be explicit and absolute')
    target = Path(target_value).resolve()
    if old_binary.is_relative_to(target) or old_binary.is_relative_to(workspace):
        raise RuntimeError('the staged old executable must be outside both cleaned trees')
    if not old_binary.is_file() or digest(old_binary) != expected_sha256:
        raise RuntimeError('staged old executable is missing or has the wrong digest')
    manifest = workspace / 'Cargo.toml'
    if not manifest.is_file():
        raise RuntimeError('old checkout manifest is missing')

    def command(args):
        result = run(args, cwd=workspace, env=dict(environment), check=True, capture_output=True, text=True)
        return result.stdout

    def source_matches():
        revision = command(['git', 'rev-parse', 'HEAD']).strip()
        if revision != expected_revision:
            raise RuntimeError('old checkout revision differs from the selected baseline')
        if command(['git', 'status', '--porcelain', '--untracked-files=no']).strip():
            raise RuntimeError('old checkout has modified tracked source')

    source_matches()
    metadata = json.loads(command(['cargo', 'metadata', '--locked', '--no-deps', '--format-version', '1', '--manifest-path', str(manifest)]))
    members = workspace_packages(metadata, workspace)
    source_matches()
    if digest(old_binary) != expected_sha256:
        raise RuntimeError('staged old executable changed while selecting workspace packages')
    args = ['cargo', 'clean', '--locked', '--manifest-path', str(manifest)]
    for member in members:
        args.extend(['--package', member])
    command(args)
    if not old_binary.is_file() or digest(old_binary) != expected_sha256:
        raise RuntimeError('staged old executable changed during workspace artifact cleanup')
    source_matches()
    return {'old_revision': expected_revision, 'old_binary_sha256': expected_sha256,
            'workspace_packages_cleaned': members, 'shared_target': str(target),
            'old_binary_verified_after_cleanup': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--workspace', required=True)
    parser.add_argument('--expected-revision', required=True)
    parser.add_argument('--old-bin', required=True)
    parser.add_argument('--sha256', required=True)
    args = parser.parse_args()
    print(json.dumps(clean_workspace(args.workspace, args.expected_revision, args.old_bin, args.sha256), sort_keys=True))


if __name__ == '__main__':
    main()
