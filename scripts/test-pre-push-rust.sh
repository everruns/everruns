#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
python3 - "$SCRIPT_DIR/lib/pre-push-rust.py" <<'PYTHON'
#!/usr/bin/env python3
"""Regression coverage for conservative local lint selection."""

import importlib.util
from pathlib import Path
import unittest
import sys
import os
import shutil
import subprocess
import tempfile


spec = importlib.util.spec_from_file_location("selector", Path(sys.argv[1]))
selector = importlib.util.module_from_spec(spec)
spec.loader.exec_module(selector)


class Selection(unittest.TestCase):
    root = Path("/repo")

    def setUp(self):
        def package(name, folder, dependencies=()):
            return {"id": name, "name": name, "manifest_path": f"/repo/{folder}/Cargo.toml",
                    "dependencies": [{"name": name} for name in dependencies]}
        packages = [
            package("contracts", "crates/contracts"),
            package("agentd", "crates/agentd", ["contracts"]),
            package("testkit", "crates/agentd-testkit", ["agentd"]),
            package("consumer", "examples/consumer", ["testkit"]),
            package("server", "crates/server", ["contracts"]),
            package("external", "vendor/external", ["agentd"]),
        ]
        self.metadata = {"packages": packages, "workspace_members": [p["id"] for p in packages[:-1]]}
        self.all = {p["name"] for p in packages[:-1]}

    def select(self, *paths):
        return selector.packages_for(self.metadata, paths, self.root)

    def test_downstream_closure_includes_tests_but_not_unrelated_server(self):
        self.assertEqual(self.select("crates/agentd/src/lib.rs", "docs/guide.md"), {"agentd", "testkit", "consumer"})

    def test_core_change_reaches_every_consumer(self):
        self.assertEqual(self.select("crates/contracts/src/lib.rs"), self.all)

    def test_multiple_owners_and_build_scripts(self):
        self.assertEqual(self.select("crates/agentd/build.rs", "crates/server/src/api.rs"), self.all - {"contracts"})

    def test_empty_selection_falls_back_to_the_workspace(self):
        self.assertEqual(self.select(), self.all)

    def test_nested_package_uses_the_closest_owner(self):
        nested = {"id": "nested", "name": "nested", "manifest_path": "/repo/crates/agentd/nested/Cargo.toml", "dependencies": []}
        self.metadata["packages"].append(nested)
        self.metadata["workspace_members"].append("nested")
        self.assertEqual(self.select("crates/agentd/nested/src/lib.rs"), {"nested"})

    def test_full_fallbacks(self):
        for path in ["Cargo.toml", "crates/agentd/Cargo.toml", "Cargo.lock", "rust-toolchain.toml",
                     ".cargo/config.toml", "justfile", "scripts/lib/pre-push.sh",
                     ".github/workflows/ci.yml", ".github/scripts/ci/focused.py", "unknown/code.rs", "unknown/trigger"]:
            with self.subTest(path=path):
                self.assertEqual(self.select(path), self.all)

    def test_renamed_optional_and_dev_edges_are_conservative(self):
        self.metadata["packages"][4]["dependencies"] = [{"name": "agentd", "rename": "runtime", "optional": True, "kind": "dev"}]
        self.assertEqual(self.select("crates/agentd/src/lib.rs"), self.all - {"contracts"})

    def test_embedded_skills_select_their_owners_and_consumers(self):
        packages = [
            {"id": name, "name": name, "manifest_path": f"/repo/crates/{name}/Cargo.toml", "dependencies": deps}
            for name, deps in [("everruns-capabilities", []), ("everruns-server", []),
                               ("consumer", [{"name": "everruns-capabilities"}]), ("unrelated", [])]
        ]
        self.metadata = {"packages": packages, "workspace_members": [p["id"] for p in packages]}
        self.assertEqual(self.select("skills/everruns/SKILL.md"), {"everruns-capabilities", "everruns-server", "consumer"})

    def test_cli_selection_runs_clippy_and_full_fallback_checks_every_package(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            env = dict(os.environ, CARGO_TARGET_DIR=str(root / "target"), CARGO_BUILD_JOBS="1")
            if shutil.which("rustup"):
                active = subprocess.check_output(["rustup", "show", "active-toolchain"], text=True)
                env["RUSTUP_TOOLCHAIN"] = active.split()[0]
            (root / "Cargo.toml").write_text(
                '[workspace]\nresolver = "2"\nmembers = ["base", "consumer", "unrelated"]\n'
            )
            for name in ["base", "consumer", "unrelated"]:
                (root / name / "src").mkdir(parents=True)
                (root / name / "Cargo.toml").write_text(
                    f'[package]\nname = "scope_{name}"\nversion = "0.1.0"\nedition = "2021"\n'
                )
            with (root / "consumer/Cargo.toml").open("a") as manifest:
                manifest.write(
                    '[dependencies]\nscope_base = { path = "../base", optional = true }\n'
                    '[features]\nuse_base = ["dep:scope_base"]\n'
                )
            (root / "base/src/lib.rs").write_text("pub fn value() -> u8 { 7 }\n")
            (root / "consumer/src/lib.rs").write_text(
                '#[cfg(feature = "use_base")]\npub fn value() -> u8 { scope_base::value() }\n'
            )
            failure = "unrelated crate must only compile for full selection"
            (root / "unrelated/src/lib.rs").write_text(f'compile_error!("{failure}");\n')
            subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=root, env=env, check=True)

            def select(path):
                return subprocess.check_output(
                    [sys.executable, sys.argv[1]], input=path + "\n", text=True, cwd=root, env=env,
                ).splitlines()

            def lint(packages):
                arguments = [argument for package in packages for argument in ["-p", package]]
                return subprocess.run(
                    ["cargo", "clippy", *arguments, "--all-targets", "--all-features", "--", "-D", "warnings"],
                    cwd=root, env=env, text=True, capture_output=True,
                )

            packages = select("base/src/lib.rs")
            self.assertEqual(packages, ["scope_base", "scope_consumer"])
            scoped = lint(packages)
            self.assertEqual(scoped.returncode, 0, scoped.stdout + scoped.stderr)
            packages = select("Cargo.lock")
            self.assertEqual(packages, ["scope_base", "scope_consumer", "scope_unrelated"])
            full = lint(packages)
            self.assertNotEqual(full.returncode, 0)
            self.assertIn(failure, full.stderr)
            (root / "Cargo.toml").write_text("invalid manifest")
            refused = subprocess.run(
                [sys.executable, sys.argv[1]], input="base/src/lib.rs\n", text=True,
                cwd=root, env=env, capture_output=True,
            )
            self.assertNotEqual(refused.returncode, 0)
            self.assertEqual(refused.stdout, "")


if __name__ == "__main__":
    unittest.main(argv=[sys.argv[0]])
PYTHON
