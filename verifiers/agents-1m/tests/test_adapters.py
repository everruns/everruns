"""Every adapter against a harness output, and the drift guard: each key an
adapter reads must still appear in the harness that prints it."""

import json
import os
import unittest
from types import SimpleNamespace
from unittest.mock import patch

from checks import cloud, fleettests, local
from engine.config import REPO
from tests.helpers import CFG

HERE = os.path.dirname(os.path.abspath(__file__))
FIX = os.path.join(HERE, "fixtures", "harness")
SCRIPTS = os.path.join(REPO, "scripts", "agentd")


def fx(name):
    with open(os.path.join(FIX, name)) as f:
        return json.load(f)


def read(path):
    with open(path) as f:
        return f.read()


def vals(out):
    return {e["point"]: e["value"] for e in out.entries}


class Adapters(unittest.TestCase):
    def test_local_memory_limits_follow_the_layout(self):
        ctx = SimpleNamespace(cfg=CFG, size=0.125, evidence="/tmp")
        with patch.object(local.X, "run_logged", return_value=("{}", 0)) as run:
            for script, scale in (("prove_rejoin_under_load.py", 1), ("shard_soak.py", ctx.size)):
                with self.subTest(script=script), patch.dict(os.environ, AGENTD_EXECUTOR_MEMORY_LIMIT_MB="99999"):
                    _, command = local.harness(ctx, script, [], "run")
                    env = run.call_args.kwargs["env"]
                    limit = str(int(CFG.layout["executor_memory_limit_mb"] * scale))
                    self.assertEqual(env["AGENTD_STREAM_PROFILE"], "standard")
                    self.assertEqual(env["AGENTD_EXECUTOR_MEMORY_LIMIT_MB"], limit)
                    self.assertIn(f"AGENTD_EXECUTOR_MEMORY_LIMIT_MB={limit}", command)
                    if scale == 1:
                        self.assertEqual(env["AGENTD_MEMORY_LIMIT_MB"], str(CFG.layout["node_memory_limit_mb"]))

    def test_shard_soak(self):
        samples = [json.loads(l) for l in read(os.path.join(FIX, "shard_soak.samples.jsonl")).splitlines()]
        v = vals(local.shard_soak(fx("shard_soak.summary.json"), samples))
        self.assertIsNone(v["A4"])  # legacy artifact has no crash or completion counters
        self.assertNotIn("E1", v)  # a kill is not a recovery observation

    def test_scale_fits_a_curve(self):
        out = local.scale(fx("scale.json"), goal_shards=40)
        self.assertEqual(len(out.metrics["scale_curve"]), 4)
        self.assertIn("D1", vals(out))

    def test_incomplete_scaling_cannot_fit_a_curve(self):
        rows = fx("scale.json")
        self.assertFalse(local.scale(rows[:-1], 40).metrics)
        rows[-1]["turns"] -= 1
        self.assertFalse(local.scale(rows, 40).metrics)

    def test_rejoin_and_many_sessions(self):
        historic = fx("rejoin.json")
        self.assertFalse(vals(local.rejoin(historic))["E1"])
        result = dict(historic, turns_per_session=10, streaming_sessions=600,
                      stream_delivery=dict(finished_sessions=600, duplicates=0, missing=0, events=6000, p99_ms=740))
        self.assertFalse(vals(local.rejoin(result))["E1"])
        result.update(successful_turns=result["turns_completed"], term_before_load=4, term_at_end=4, shed=0)
        self.assertTrue(vals(local.rejoin(result))["E1"])
        ms = fx("many_sessions.json")
        self.assertTrue(vals(local.many_sessions(ms, 2))["A1"])
        ms["errors"] = 3
        self.assertFalse(vals(local.many_sessions(ms, 2))["A1"])

    def test_last_json_skips_progress_rows(self):
        text = '{"t": 1}\nprogress\n{\n  "a": 1,\n  "b": [1, 2]\n}\n'
        self.assertEqual(local.last_json(text), {"a": 1, "b": [1, 2]})

    def test_cargo_output_parse(self):
        text = ("     Running tests/durability.rs (target/debug/deps/durability-1)\n"
                "test result: ok. 1 passed; 0 failed; 0 ignored\n"
                "     Running tests/recovery.rs (target/debug/deps/recovery-2)\n"
                "test result: FAILED. 3 passed; 1 failed; 0 ignored\n")
        got = fleettests.parse(text, ["durability", "recovery", "stream"])
        self.assertEqual(got, {"durability": (1, 0), "recovery": (3, 1)})

    def test_cargo_reads_one_stream(self):
        # cargo prints "Running" on stderr and results on stdout; read
        # separately, every file looked like it never ran (first baseline).
        from unittest import mock
        import subprocess
        seen = {}

        def run(cmd, **kw):
            seen.update(kw)
            return subprocess.CompletedProcess(cmd, 0, stdout=(
                "     Running tests/durability.rs (x)\n"
                "test result: ok. 2 passed; 0 failed\n"))
        with mock.patch.object(fleettests.X.subprocess, "run", run):
            text, code, _ = fleettests.cargo("p", ["durability"], None)
        self.assertEqual(seen.get("stderr"), subprocess.STDOUT)
        self.assertEqual(fleettests.parse(text, ["durability"]), {"durability": (2, 0)})


class Drift(unittest.TestCase):
    """The keys adapters read, by harness. A harness that renames one fails here."""

    KEYS = {
        "shard_soak.py": ["config", "oom_kills", "crashes", "restarts", "--snapshot-every", "peak_rss_share_of_limit", "chaos", "killed", "errors", "samples.jsonl", "summary.json"],
        "scale.py": ["shards", "turns_per_sec"],
        "prove_rejoin_under_load.py": ["\"ok\"", "caught_up_secs", "errors"],
        "many_sessions.py": ["check", "errors", "sessions"],
    }

    def test_harnesses_still_print_what_adapters_read(self):
        for script, keys in self.KEYS.items():
            src = read(os.path.join(SCRIPTS, script))
            for k in keys:
                self.assertIn(k, src, f"{script} no longer mentions {k}: update checks/local.py")

    def test_fleet_test_files_exist(self):
        for f in fleettests.TESTKIT:
            self.assertTrue(os.path.exists(os.path.join(REPO, "crates", "agentd-testkit", "tests", f + ".rs")), f)
        for f in fleettests.AGENTD:
            self.assertTrue(os.path.exists(os.path.join(REPO, "crates", "agentd", "tests", f + ".rs")), f)


class CloudImport(unittest.TestCase):
    def test_newest_pass(self):
        run = cloud.read_run(os.path.join(HERE, "fixtures", "runs", "45197793040"))
        run["summary"]["turns_per_session"] = 10
        out = cloud.import_run(run, "45197793040", "L3", 1_000_000)
        v = vals(out)
        self.assertFalse(v["A1"])  # old wait counters include failed outcomes
        self.assertEqual(v["A4"], 0)
        self.assertFalse(v["E1"])  # one of three groups faulted
        self.assertEqual(set(v), {"A1", "A4", "E1"})
        # Per-agent costs stay as metrics: the model's inputs, scored in agents-75k.
        m = out.metrics
        self.assertAlmostEqual(m["node_mb_per_1k_sessions"], 11484 / (79905 / 3) * 1000, places=0)
        self.assertAlmostEqual(m["store_puts_per_turn"], (24087 + 947238 + 55) / 725370, places=3)
        self.assertAlmostEqual(m["shard_core_ms_per_turn"], 11.22 * 1000 / 218.7, places=0)
        self.assertEqual(out.agents, 72537)
        self.assertGreater(out.density, 25_000)
        for k in ("turn_seconds_in_flight", "executor_core_ms_per_turn", "executor_mb_per_running_turn"):
            self.assertIn(k, out.metrics)

    def test_dispatch_refuses_without_a_reason_or_approval(self):
        with self.assertRaises(SystemExit):
            cloud.dispatch(CFG, "L3", None, dry_run=True)
        with self.assertRaises(SystemExit):
            cloud.dispatch(CFG, "L4", "confirm 1M", dry_run=True)
        cmd = cloud.dispatch(CFG, "L3", "slice after C1 fix", dry_run=True)
        self.assertIn("inputs[sessions]=125000", cmd)
        self.assertIn("inputs[cells]=5", cmd)


if __name__ == "__main__":
    unittest.main()
