#!/usr/bin/env python3
"""Select local Clippy packages conservatively; CI retains its full lint gate."""

import json
from pathlib import Path
import subprocess
import sys


def packages_for(metadata, paths, root):
    packages = metadata["packages"]
    members = set(metadata["workspace_members"])
    packages = [p for p in packages if p["id"] in members]
    names = {p["name"] for p in packages}
    owners = {
        p["name"]: Path(p["manifest_path"]).parent.relative_to(root).as_posix() + "/"
        for p in packages
    }
    changed = set()
    for path in paths:
        if (Path(path).name in {"Cargo.toml", "Cargo.lock", "rust-toolchain", "rust-toolchain.toml"}
                or path.startswith((".cargo/", ".github/scripts/ci/"))
                or path in {"justfile", ".github/workflows/ci.yml"}
                or path.startswith("scripts/lib/pre-push")):
            return names
        if path.startswith("skills/"):
            changed.update({"everruns-capabilities", "everruns-server"} & names)
        if not path.endswith(".rs"):
            continue
        matches = [(len(folder), name) for name, folder in owners.items() if path.startswith(folder)]
        if not matches:
            return names
        changed.add(max(matches)[1])
    if not changed:
        # The caller only invokes us for Rust-related changes. An unknown
        # trigger must never turn the lint gate into a successful empty run.
        return names
    while True:
        previous = set(changed)
        changed.update(
            p["name"] for p in packages
            if any(d["name"] in changed for d in p["dependencies"])
        )
        if previous == changed:
            return changed


def main():
    root = Path.cwd().resolve()
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--no-deps", "--locked", "--format-version", "1"], text=True,
    ))
    selected = packages_for(metadata, sys.stdin.read().splitlines(), root)
    if not selected:
        raise ValueError("workspace metadata has no selected members")
    print("\n".join(sorted(selected)))


if __name__ == "__main__":
    main()
