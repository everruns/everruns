"""End to end through the real entry point: the free levels at quick size,
an imported 75k run, the plan, checkpoints and the attempt journal, all
against a temporary results store."""

import contextlib
import datetime as dt
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

from engine import cli
from engine import store as T

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
RUN = os.path.join(HERE, "fixtures", "runs", "45197793040")


class EndToEnd(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.saved = (T.RESULTS, T.ATTEMPTS, T.CHECKPOINTS, T.watch_hash, T.changed_since)
        T.RESULTS = os.path.join(self.tmp, "results.jsonl")
        T.ATTEMPTS = os.path.join(self.tmp, "attempts.jsonl")
        T.CHECKPOINTS = os.path.join(self.tmp, "checkpoints")
        # Decision: the fixture run's code counts as the code under test. With
        # real git digests, any change to the code a point watches (agentd)
        # halves the imported run's credit, so this test failed on every PR
        # that touched agentd. Freshness has its own tests in test_scoring.
        T.watch_hash = lambda paths, commit=None: "fixture"
        T.changed_since = lambda commit, paths: False

    def tearDown(self):
        T.RESULTS, T.ATTEMPTS, T.CHECKPOINTS, T.watch_hash, T.changed_since = self.saved
        shutil.rmtree(self.tmp)

    def main(self, *args):
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf), contextlib.redirect_stderr(io.StringIO()):
            code = cli.main(list(args) + ["--out", os.path.join(self.tmp, "ev")])
        return code, buf.getvalue()

    def report(self):
        with open(os.path.join(self.tmp, "ev", "report.json")) as f:
            return json.load(f)

    # The fixture run is from 2026-11-23; evidence older than 30 days scores
    # half, so pin the clock instead of letting the test expire with time.
    @mock.patch("engine.score.now_utc",
                lambda: dt.datetime(2026, 11, 24, tzinfo=dt.timezone.utc))
    def test_climb_loop(self):
        _, partial = self.main("--import-run", RUN, "--commit", "4e2953d0")
        self.assertIn("Proven agents 0", partial)
        # A declaration does not verify success. Build separate synthetic driver reports for the positive path.
        path = shutil.copytree(RUN, os.path.join(self.tmp, "45197793040"))
        summary = os.path.join(path, "summary.json")
        with open(summary) as f:
            data = json.load(f)
        # Historical 9,940 refusals exceed the goal, even if retries succeeded.
        data["shed"] = 50
        with open(summary, "w") as f:
            json.dump(dict(data, turns_per_session=10), f)
        _, historic = self.main("--import-run", path, "--commit", "4e2953d0")
        self.assertIn("Proven agents 0", historic)
        for i, hist in enumerate(data["turn"]):
            count = hist["count"]
            driver = dict(sessions=count // 10, turns_per_session=10, turns_completed=count,
                          successful_turns=count, errors=0)
            for key in ("shed", "stream_errors", "streamed_events", "streaming_sessions"):
                q, r = divmod(data[key], len(data["turn"]))
                driver[key] = q + int(i < r)
            with open(os.path.join(path, f"drive-{i}-synthetic.log"), "w") as f:
                json.dump(driver, f, indent=2)
        code, md = self.main("--import-run", path, "--commit", "4e2953d0", "--record")
        self.assertEqual(code, 0)
        self.assertIn("Proven agents 72,537", md)
        rows = T.read_jsonl(T.RESULTS)
        self.assertEqual(len(rows), 1)
        self.assertLess(len(json.dumps(rows[0])), 12_000)  # the committed record stays small
        self.assertEqual(rows[0]["at"], "2026-11-23T15:50:51Z")

        code, md = self.main("--quick", "--record")
        rep = self.report()
        self.assertGreater(rep["score"], 10)
        self.assertIsNotNone(rep["resources"])
        self.assertTrue(rep["climb"])
        self.assertIn("## Climb list", md)
        d8 = next(p for p in rep["points"] if p["id"] == "D8")
        self.assertEqual(d8["best_level"], "L1")

        code, out = self.main("--plan")
        self.assertIn("build the check", out)

        self.main("--checkpoint", "base")
        code, out = self.main("--against", "base")
        self.assertEqual(code, 0, out)

        self.main("--attempt", "smaller snapshots", "--points", "X3", "--kept", "no", "--why", "no change")
        self.assertEqual(T.read_jsonl(T.ATTEMPTS)[0]["points"], ["X3"])
        code, out = self.main("--history")
        self.assertIn("smaller snapshots", out)

    def test_regression_against_a_checkpoint_fails(self):
        self.main("--import-run", RUN, "--commit", "4e2953d0", "--record")
        self.main("--checkpoint", "base")
        rows = T.read_jsonl(T.RESULTS)
        worse = dict(rows[0])
        worse["run"] += "-later"
        worse["at"] = "2026-11-23T19:00:00Z"
        worse["entries"] = [dict(e, value=3) if e["point"] == "A4" else e for e in rows[0]["entries"]]
        T.append_jsonl(T.RESULTS, worse)
        code, out = self.main("--against", "base")
        self.assertEqual(code, 1)
        self.assertIn("A4", out)

    def test_entry_point_runs(self):
        r = subprocess.run([sys.executable, os.path.join(ROOT, "verify"), "--help"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0)
        self.assertIn("--plan", r.stdout)


if __name__ == "__main__":
    unittest.main()
