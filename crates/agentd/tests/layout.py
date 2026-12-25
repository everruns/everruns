#!/usr/bin/env python3
"""Check agentd's module layout and direct Rust dependencies, without building."""
from pathlib import Path
import re
import sys


def check(src):
    if not (src / 'lib.rs').is_file() or not (src / 'main.rs').is_file():
        yield f'{src}: expected the agentd library and binary'
        return
    for file in sorted(src.rglob('*.rs')):
        relative = file.relative_to(src)
        domain = relative.parts[0]
        if file.parent == src and file.name not in ('lib.rs', 'main.rs'):
            yield f'{relative}: place this module under its owning subsystem'
        if file.parent != src and not (src / domain / 'mod.rs').exists():
            yield f'{relative}: missing subsystem entry point {domain}/mod.rs'
        code = file.read_text()
        if re.search(r'#\s*!?\[\s*(?:path\s*=|cfg_attr\([^]]*\bpath\s*=)', code):
            yield f'{relative}: use native Rust module discovery'
        # Direct crate paths, including the compatibility exports in lib.rs.
        if file.parent == src:
            continue
        blocked = []
        if domain not in ('cli', 'install'):
            blocked.extend(['cli', 'k8s', 'push'])
        if domain in ('raft', 'observability'):
            blocked.extend(['gateway\\w*', 'api', 'api_files', 'api_session', 'exec_api',
                            'install\\w*', 'serve', 'inspect'])
        if blocked:
            pattern = r'\bcrate\s*::\s*(?:' + '|'.join(blocked) + r')\b'
            for number, line in enumerate(code.splitlines(), 1):
                if match := re.search(pattern, line.split('//', 1)[0]):
                    yield f'{relative}:{number}: {domain} must not depend on {match[0]}'


if __name__ == '__main__':
    root = Path(__file__).resolve().parents[1] / 'src'
    failures = list(check(root))
    if failures:
        sys.exit('\n'.join(failures))
    print('agentd module layout and direct dependency checks passed')
