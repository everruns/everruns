#!/usr/bin/env python3
"""Fail before building if the mixed-version job caches another target."""

from pathlib import Path, PurePosixPath
import re


workflow = Path(__file__).resolve().parents[1] / ".github/workflows/agentd-mixed-protocol.yml"
source = workflow.read_text()


def value(name: str) -> str:
    matches = re.findall(rf"^\s+{name}:\s*(.+)$", source, re.MULTILINE)
    if len(matches) != 1:
        raise SystemExit(f"expected one {name} in {workflow.name}")
    return matches[0].strip().strip("\"'")


workspace, separator, relative = value("workspaces").partition(" -> ")
if workspace != "." or not separator or PurePosixPath(relative).is_absolute():
    raise SystemExit("rust-cache target must be relative to the checkout")
if ".." in PurePosixPath(relative).parts:
    raise SystemExit("rust-cache target must stay inside the checkout")
if value("CARGO_TARGET_DIR") != "${{ github.workspace }}/" + relative:
    raise SystemExit("Cargo and rust-cache must select the same target directory")
if re.search(r"^\s*export CARGO_TARGET_DIR=", source, re.MULTILINE):
    raise SystemExit("a build-step override bypasses the shared cached target")
# The previous revision must build in a directory of its own (mtime freshness
# would otherwise mix the two revisions), nested so the cache still covers it.
if 'CARGO_TARGET_DIR="$CARGO_TARGET_DIR/previous" cargo build' not in source:
    raise SystemExit("the previous revision must build in the nested previous target")
if '"$CARGO_TARGET_DIR/previous/debug/agentd-testnode"' not in source:
    raise SystemExit("the old binary must come from the nested previous target")
for binary in ("agentd-testnode", "agentd-drive"):
    if f'$CARGO_TARGET_DIR/debug/{binary}' not in source:
        raise SystemExit(f"the upgrade proof must use {binary} from the cached target")
print("Mixed-version builds, cache, and proof select the same Cargo target")
