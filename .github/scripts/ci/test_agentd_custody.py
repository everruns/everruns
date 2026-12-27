#!/usr/bin/env python3
"""Both ignored process cases must be inventoried and executed, never green by filtering."""
import importlib.util
import json
import argparse
import contextlib
import hashlib
import io
import os
from pathlib import Path
import shutil
import subprocess
import sys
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
        for name in (".github/workflows/ci.yml", ".github/scripts/ci/agentd_custody_artifact.py",
                     "crates/agentd-testkit/tests/qualification/history_custody.rs",
                     "crates/agentd-testkit/tests/qualification/runtime_capabilities.rs",
                     "scripts/lib/check-no-ignored-tests.sh", "scripts/agentd/prove_cp_history_custody.py"):
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, path)

    def inventory(self, root, legacy=False):
        root.mkdir(parents=True, exist_ok=True)
        binary = root / "qualification"
        binary.write_bytes(b"test executable")
        manifest = {"case": runner.CASE, "listed_cases": 1, "revision": "revision",
                    "binary": "qualification", "sha256": hashlib.sha256(binary.read_bytes()).hexdigest()}
        if not legacy:
            manifest.update(inventory_version=2, cases={case: 1 for case in runner.CASES.values()})
        (root / "manifest.json").write_text(json.dumps(manifest))
        return manifest

    def build_log(self, root):
        binary = root / "qualification"
        binary.write_bytes(b"test executable")
        row = {"reason": "compiler-artifact", "profile": {"test": True}, "target": {
            "name": "qualification", "src_path": "/repo/crates/agentd-testkit/tests/qualification.rs"}, "executable": str(binary)}
        build = root / "build.jsonl"
        build.write_text(json.dumps(row) + "\nlibtest output\n" + json.dumps(row) + "\n")
        return build, row

    def test_current_required_invocation(self):
        artifact.check_policy(ROOT)

    def test_missing_invocation_gate_and_positive_count_are_rejected(self):
        mutations = (
            (".github/workflows/ci.yml", "      - agentd-history-custody\n", ""),
            (".github/workflows/ci.yml", "ripgrep python3-yaml", "ripgrep"),
            (".github/workflows/ci.yml", "python3 scripts/agentd/prove_cp_history_custody.py --case runtime5", "true"),
            (".github/workflows/ci.yml", "--case runtime5", "--case history"),
            (".github/workflows/ci.yml", 'agentd-runtime5-evidence/report.json', 'missing/report.json'),
            (".github/workflows/ci.yml", "--server-bin bin/everruns-server", "--server-bin bin/wrong"),
            (".github/workflows/ci.yml", "      - name: Download shared server binary", "      - name: Missing server"),
            (".github/workflows/ci.yml", "name: everruns-server\n          path: bin", "name: wrong-server\n          path: bin"),
            (".github/workflows/ci.yml", "name: everruns-server\n          path: bin", "name: everruns-server\n          path: bin\n          run-id: 123"),
            (".github/workflows/ci.yml", "agentd-runtime5-evidence/server.log", "missing/server.log"),
            ("scripts/agentd/prove_cp_history_custody.py", 'report.get("executed_cases") != 1', "False"),
            ("scripts/agentd/prove_cp_history_custody.py", '"--ignored", "--exact", case', '"--list"'),
            ("crates/agentd-testkit/tests/qualification/runtime_capabilities.rs", 'async fn real_cp_runtime5_injection_and_external_maintenance(', 'async fn absent_runtime_case('),
        )
        for name, before, after in mutations:
            with self.subTest(before=before), tempfile.TemporaryDirectory() as directory:
                root = Path(directory); self.fixture(root); path = root / name
                self.assertIn(before, path.read_text()); path.write_text(path.read_text().replace(before, after))
                with self.assertRaises(RuntimeError): artifact.check_policy(root)

    def test_second_ignore_in_either_inventoried_file_is_rejected(self):
        for filename in ("history_custody.rs", "runtime_capabilities.rs"):
            with self.subTest(filename=filename), tempfile.TemporaryDirectory() as directory:
                root = Path(directory); self.fixture(root)
                path = root / "crates/agentd-testkit/tests/qualification" / filename
                path.write_text(path.read_text() + '\n#[ignore]\nfn silently_disabled() {}\n')
                with self.assertRaises(RuntimeError): artifact.check_policy(root)

    def test_shell_guard_accepts_two_gated_files_but_rejects_unregistered_ignore(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory); self.fixture(root)
            subprocess.run(["git", "init", "--quiet", str(root)], check=True)
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            script = root / "scripts/lib/check-no-ignored-tests.sh"
            result = subprocess.run(["bash", str(script)], cwd=root, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            bad = root / "crates/unregistered.rs"; bad.write_text('#[ignore]\nfn disabled() {}\n')
            subprocess.run(["git", "add", str(bad)], cwd=root, check=True)
            result = subprocess.run(["bash", str(script)], cwd=root, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0); self.assertIn("unregistered.rs", result.stdout)

    def test_packaging_rejects_missing_runtime_case_and_ambiguous_artifacts(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory); build, row = self.build_log(root)
            with patch.object(artifact.subprocess, "check_output", side_effect=[artifact.CASE + ": test\n", "0 tests, 0 benchmarks\n"]):
                with self.assertRaisesRegex(RuntimeError, "required ignored"): artifact.pack(build, root / "out")
            self.assertFalse((root / "out").exists())
            build.write_text(json.dumps(row) + "\n" + json.dumps({**row, "executable": str(root / "other")}) + "\n")
            with self.assertRaisesRegex(RuntimeError, "found 2"): artifact.pack(build, root / "out")

    def test_packaging_retains_both_cases_in_one_current_invocation_artifact(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory); build, _ = self.build_log(root)
            listings = [case + ": test\n" for case in artifact.CASES.values()]
            with patch.object(artifact.subprocess, "check_output", side_effect=[*listings, "revision\n"]) as invoked:
                artifact.pack(build, root / "out")
            manifest = json.loads((root / "out/manifest.json").read_text())
            self.assertEqual(manifest["cases"], {case: 1 for case in artifact.CASES.values()})
            self.assertEqual(manifest["listed_cases"], 1); self.assertEqual(manifest["case"], artifact.CASE)
            self.assertEqual(manifest["revision"], "revision")
            self.assertEqual((root / "out/qualification").read_bytes(), (root / "qualification").read_bytes())
            self.assertEqual([call.args[0][-1] for call in invoked.call_args_list[:2]], list(artifact.CASES.values()))

    def test_producer_import_and_pack_run_without_site_packages(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory); build, _ = self.build_log(root)
            binary = root / "qualification"
            binary.write_text("#!/bin/sh\nprintf '%s: test\\n' \"$4\"\n"); binary.chmod(0o700)
            git = root / "git"; git.write_text("#!/bin/sh\nprintf 'revision\\n'\n"); git.chmod(0o700)
            script = Path(artifact.__file__).resolve()
            # -S excludes site-packages, so a top-level PyYAML import fails here.
            code = "import importlib.util; s=importlib.util.spec_from_file_location('producer', " + repr(str(script)) + "); m=importlib.util.module_from_spec(s); s.loader.exec_module(m)"
            environment = dict(os.environ, PATH=str(root) + os.pathsep + os.environ["PATH"])
            imported = subprocess.run([sys.executable, "-S", "-c", code], env=environment, capture_output=True, text=True)
            self.assertEqual(imported.returncode, 0, imported.stderr)
            packed = subprocess.run([sys.executable, "-S", str(script), "--build-log", str(build), "--output", str(root / "out")],
                                    cwd=root, env=environment, capture_output=True, text=True)
            self.assertEqual(packed.returncode, 0, packed.stderr)
            manifest = json.loads((root / "out/manifest.json").read_text())
            self.assertEqual(manifest["cases"], {case: 1 for case in artifact.CASES.values()})

    def test_selected_artifact_case_digest_revision_and_inventory_are_fail_closed(self):
        mutations = [
            lambda m: m.update(cases={runner.CASE: 1}),
            lambda m: m.update(case="wrong"),
            lambda m: m.update(revision="old-revision"),
            lambda m: m.update(sha256="0" * 64),
            lambda m: m.update(binary="../qualification"),
            lambda m: m["cases"].update({runner.CASES["runtime5"]: 0}),
            lambda m: m["cases"].update({runner.CASES["runtime5"]: True}),
            lambda m: m["cases"].update({"unrelated::case": 1}),
        ]
        for index, mutate in enumerate(mutations):
            with self.subTest(mutation=index), tempfile.TemporaryDirectory() as directory:
                root = Path(directory); manifest = self.inventory(root); mutate(manifest)
                (root / "manifest.json").write_text(json.dumps(manifest))
                with self.assertRaises(RuntimeError): runner.validate_artifact(root, runner.CASES["runtime5"], "revision")

    def test_legacy_inventory_authorizes_history_only(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory); self.inventory(root, legacy=True)
            self.assertEqual(runner.validate_artifact(root, runner.CASE, "revision"), root / "qualification")
            with self.assertRaisesRegex(RuntimeError, "selected-case inventory"):
                runner.validate_artifact(root, runner.CASES["runtime5"], "revision")

    def test_bad_artifact_refuses_before_database_creation(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory); self.inventory(root / "artifact", legacy=True)
            binary = root / "server"; binary.write_text("fixture"); binary.chmod(0o700)
            options = argparse.Namespace(case="runtime5", out=str(root / "evidence"), server_bin=str(binary),
                                         artifact_dir=str(root / "artifact"), qualification_bin=None, keep_database=False)
            with patch.object(runner.subprocess, "check_output", return_value="revision\n"), patch.object(runner, "psql") as sql:
                with self.assertRaisesRegex(RuntimeError, "selected-case inventory"): runner.run(options)
            sql.assert_not_called()

    def test_runtime5_invalid_server_refuses_before_database_or_process(self):
        for kind in ("absent", "nonexecutable", "symlink"):
            with self.subTest(kind=kind), tempfile.TemporaryDirectory() as directory:
                root = Path(directory); binary = root / "server"; binary.write_text("fixture"); binary.chmod(0o700)
                candidate = root / "candidate"
                if kind == "nonexecutable": candidate.write_text("fixture")
                if kind == "symlink": candidate.symlink_to(binary)
                options = argparse.Namespace(case="runtime5", out=str(root / "evidence"), server_bin=str(candidate), artifact_dir=None,
                    qualification_bin=str(binary), keep_database=False)
                with patch.object(runner, "psql") as sql, patch.object(runner.subprocess, "Popen") as process, patch.object(runner.subprocess, "check_output") as command:
                    with self.assertRaisesRegex(RuntimeError, "server-bin"): runner.run(options)
                sql.assert_not_called(); process.assert_not_called(); command.assert_not_called()

    def test_runner_rejects_zero_tests_wrong_reports_and_drops_only_owned_database(self):
        for selected in ("history", "runtime5"):
            for transcript, count, marker, success in (
                ("test result: ok. 0 passed; 0 failed; 0 ignored;", 1, selected == "runtime5", False),
                ("test result: ok. 1 passed; 0 failed; 0 ignored;", 0, selected == "runtime5", False),
                ("test result: ok. 1 passed; 0 failed; 0 ignored;", True, selected == "runtime5", False),
                ("test result: ok. 1 passed; 0 failed; 0 ignored;", 1, selected != "runtime5", False),
                ("test result: ok. 1 passed; 0 failed; 0 ignored;", 1, selected == "runtime5", True),
            ):
                with self.subTest(case=selected, count=count, marker=marker, success=success), tempfile.TemporaryDirectory() as directory:
                    root = Path(directory); binary = root / "binary"; binary.write_text("fixture"); binary.chmod(0o700)
                    output = root / "evidence"; self.inventory(root / "artifact")
                    options = argparse.Namespace(case=selected, out=str(output), server_bin=str(binary), artifact_dir=str(root / "artifact"),
                                                 qualification_bin=None, keep_database=False)
                    class Process:
                        pid = 987654321
                        returncode = 0
                        def communicate(self, timeout):
                            if timeout != (480 if selected == "runtime5" else 240): raise AssertionError("changed per-case bound")
                            report = {"ok": True, "executed_cases": count, "runtime5": marker}
                            if selected == "runtime5":
                                report.update(
                                    platform_cli=True, saved_scripts=True, personal_management=True,
                                    helper_model=True, external_dreaming=True,
                                    conversation_delivery=dict(
                                        cp_fleet="real", provider="owned_local_tls_capture",
                                        earlier_reply_thread=True, first_durable_trigger=True,
                                        forged_reference_refused=True, persisted_schedule=True,
                                        requester_wake_top_level=True, task_wake_latest_thread=True,
                                    ),
                                )
                            (output / "report.json").write_text(json.dumps(report))
                            return transcript, None
                        def wait(self, timeout): return 0
                    with patch.dict(os.environ, {"DATABASE_URL": "postgres://role@localhost/admin"}), \
                         patch.object(runner.shutil, "which", return_value="tool"), \
                         patch.object(runner.subprocess, "check_output", side_effect=["revision\n", runner.CASES[selected] + ": test\n"]), \
                         patch.object(runner.subprocess, "Popen", return_value=Process()) as launched, \
                         patch.object(runner.os, "killpg"), patch.object(runner, "psql") as sql, \
                         contextlib.redirect_stdout(io.StringIO()):
                        if success: runner.run(options)
                        else:
                            with self.assertRaises(RuntimeError): runner.run(options)
                    command = launched.call_args.args[0]
                    self.assertEqual(command[1:4], ["--ignored", "--exact", runner.CASES[selected]])
                    environment = launched.call_args.kwargs["env"]
                    receipt = json.loads((output / "command.json").read_text())
                    self.assertEqual(receipt["revision"], "revision")
                    self.assertEqual(environment["AGENTD_CUSTODY_SERVER_BIN"], str(binary.resolve()))
                    self.assertEqual(receipt["executables"]["server"]["sha256"], hashlib.sha256(binary.read_bytes()).hexdigest())
                    self.assertNotIn("AGENTD_CUSTODY_WORKER_BIN", environment)
                    self.assertNotIn("worker", receipt["executables"])
                    statements = [call.args[1] for call in sql.call_args_list]
                    self.assertRegex(statements[0], r'^CREATE DATABASE "agentd_custody_[0-9a-f]{32}";$')
                    self.assertEqual(statements[-1], statements[0].replace("CREATE", "DROP"))
                    self.assertTrue((output / "qualification.log").is_file())


if __name__ == "__main__":
    unittest.main()
