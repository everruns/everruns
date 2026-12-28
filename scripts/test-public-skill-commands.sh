#!/usr/bin/env bash
# The public skills only teach commands the CLI has. `crates/cli/contract.golden`
# pins every command, so removing one without editing skills/ fails here, on the
# pull request, instead of in everruns/plugins after the copy is published.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

python3 - <<'PY'
import pathlib
import re
import sys

commands = [
    line.split("\t")[0].split()
    for line in pathlib.Path("crates/cli/contract.golden").read_text().splitlines()
    if line and not line.startswith("#")
]
prefixes = {tuple(c[:n]) for c in commands for n in range(1, len(c) + 1)}
leaves = {tuple(c) for c in commands}


def unknown(text):
    """Commands in code spans and fenced blocks that the CLI does not have."""
    code = re.findall(r"^```(?:bash|sh|shell)\n(.*?)^```", text, re.S | re.M)
    code += re.findall(r"`(everruns [^`]+)`", re.sub(r"^```.*?^```", "", text, flags=re.S | re.M))
    found = []
    for block in code:
        for match in re.finditer(r"(?:^|[|&(]\s*)everruns((?: +[a-z][a-z0-9-]*)+)", block, re.M):
            words = tuple(match[1].split())
            known = 0
            while known < len(words) and words[: known + 1] in prefixes:
                known += 1
            # Words after a complete command are its arguments.
            if known < len(words) and words[:known] not in leaves:
                found.append("everruns " + " ".join(words[: known + 1]))
    return found


assert unknown("```bash\neverruns reports catalog get\n```") == ["everruns reports"]
assert unknown("Run `everruns agents nope`.") == ["everruns agents nope"]
assert unknown("Run `everruns agents list`.") == []

errors = [
    f"{path}: {command!r} is not in crates/cli/contract.golden"
    for path in sorted(pathlib.Path("skills").rglob("*.md"))
    for command in unknown(path.read_text())
]
print("\n".join(errors) or "ok: public skills only name existing commands")
sys.exit(bool(errors))
PY
