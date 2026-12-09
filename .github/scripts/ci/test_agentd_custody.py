#!/usr/bin/env python3
"""The one ignored process fixture cannot become an unexecuted green check."""
import importlib.util
import json
import argparse
import contextlib
import io
import os
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[3]
spec = importlib.util.spec_from_file_location("custody_artifact", Path(__file__).with_name("agentd_custody_artifact.py"))
artifact = importlib.util.module_from_spec(spec)
spec.loader.exec_module(artifact)

spec_runner = importlib.util.spec_from_file_location("custody_runner", ROOT / "scripts/agentd/prove_cp_history_custody.py")
runner = importlib.util.module_from_spec(spec_runner)
spec_runner.loader.exec_module(runner)


class CustodyPolicy(unittest.TestCase):
    def fixture(self, root):
        for name in (".github/workflows/ci.yml", "crates/agentd-testkit/tests/qualification/history_custody.rs", "scripts/agentd/prove_cp_history_custody.py"):
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, path)

    def test_current_required_invocation(self):
        artifact.check_policy(ROOT)

    def test_missing_invocation_gate_and_positive_count_are_rejected(self):
        for name, before, after in (
            (".github/workflows/ci.yml", "      - agentd-history-custody\n", ""),
            (".github/workflows/ci.yml", "python3 scripts/agentd/prove_cp_history_custody.py", "true"),
            ("scripts/agentd/prove_cp_history_custody.py", 'report.get("executed_cases") != 1', "False"),
            ("scripts/agentd/prove_cp_history_custody.py", '"--ignored", "--exact", CASE', '"--list"'),
        ):
            with self.subTest(before=before), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                self.fixture(root)
                path = root / name
                path.write_text(path.read_text().replace(before, after))
                with self.assertRaises(RuntimeError):
                    artifact.check_policy(root)

    def test_second_ignore_in_same_file_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.fixture(root)
            path = root / "crates/agentd-testkit/tests/qualification/history_custody.rs"
            path.write_text(path.read_text() + '\n#[ignore]\nfn silently_disabled() {}\n')
            with self.assertRaises(RuntimeError):
                artifact.check_policy(root)

    def test_packaging_rejects_wrong_inventory_and_ambiguous_artifacts(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binary = root / "qualification"
            binary.write_text("fixture")
            build = root / "build.jsonl"
            row = {"reason": "compiler-artifact", "profile": {"test": True}, "target": {
                "name": "qualification", "src_path": "/repo/crates/agentd-testkit/tests/qualification.rs"}, "executable": str(binary)}
            build.write_text(json.dumps(row) + "\n")
            with patch.object(artifact.subprocess, "check_output", return_value="0 tests, 0 benchmarks\n"):
                with self.assertRaisesRegex(RuntimeError, "required ignored"):
                    artifact.pack(build, root / "out")
            build.write_text(json.dumps(row) + "\n" + json.dumps({**row, "executable": str(root / "other")}) + "\n")
            with self.assertRaisesRegex(RuntimeError, "found 2"):
                artifact.pack(build, root / "out")

    def test_packaging_retains_one_current_invocation_artifact(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binary = root / "qualification"
            binary.write_bytes(b"test executable")
            row = {"reason": "compiler-artifact", "profile": {"test": True}, "target": {
                "name": "qualification", "src_path": "/repo/crates/agentd-testkit/tests/qualification.rs"}, "executable": str(binary)}
            build = root / "build.jsonl"
            build.write_text(json.dumps(row) + "\nlibtest output\n" + json.dumps(row) + "\n")
            with patch.object(artifact.subprocess, "check_output", side_effect=[artifact.CASE + ": test\n", "revision\n"]):
                artifact.pack(build, root / "out")
            manifest = json.loads((root / "out/manifest.json").read_text())
            self.assertEqual(manifest["listed_cases"], 1)
            self.assertEqual(manifest["revision"], "revision")
            self.assertEqual((root / "out/qualification").read_bytes(), binary.read_bytes())

    def test_runner_rejects_zero_tests_and_always_drops_only_owned_database(self):
        for transcript, success in (("test result: ok. 0 passed; 0 failed; 0 ignored;", False),
                                    ("test result: ok. 1 passed; 0 failed; 0 ignored;", True)):
            with self.subTest(success=success), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                binary = root / "binary"
                binary.write_text("fixture")
                binary.chmod(0o700)
                output = root / "evidence"
                options = argparse.Namespace(out=str(output), server_bin=str(binary), artifact_dir=None,
                                             qualification_bin=str(binary), keep_database=False)
                class Process:
                    pid = 987654321
                    returncode = 0
                    def communicate(self, timeout):
                        (output / "report.json").write_text(json.dumps({"ok": True, "executed_cases": 1}))
                        return transcript, None
                    def wait(self, timeout):
                        return 0
                with patch.dict(os.environ, {"DATABASE_URL": "postgres://role@localhost/admin"}), \
                     patch.object(runner.shutil, "which", return_value="psql"), \
                     patch.object(runner.subprocess, "check_output", return_value=runner.CASE + ": test\n"), \
                     patch.object(runner.subprocess, "Popen", return_value=Process()), \
                     patch.object(runner.os, "killpg"), patch.object(runner, "psql") as sql, \
                     contextlib.redirect_stdout(io.StringIO()):
                    if success:
                        runner.run(options)
                    else:
                        with self.assertRaisesRegex(RuntimeError, "positive case count"):
                            runner.run(options)
                statements = [call.args[1] for call in sql.call_args_list]
                self.assertRegex(statements[0], r'^CREATE DATABASE "agentd_custody_[0-9a-f]{32}";$')
                self.assertEqual(statements[-1], statements[0].replace("CREATE", "DROP"))
                self.assertTrue((output / "qualification.log").is_file())


if __name__ == "__main__":
    unittest.main()
