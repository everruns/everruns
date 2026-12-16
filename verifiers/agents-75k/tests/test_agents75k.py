"""The 75k verifier: its goal and points, the reliability and durability
adapters it adds, and the backtest on the recorded 75k runs at full (L4)
certainty with the repeat-pass streak (R10)."""

import copy
import json
import os
import unittest

from checks import cloud, fleettests, formal, local, registry, reliability
from engine import config as C
from engine import score as S

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
CFG = C.load(ROOT)
CFG_1M = C.load(os.path.join(os.path.dirname(ROOT), "agents-1m"))
RUNS = os.path.join(os.path.dirname(ROOT), "agents-1m", "tests", "fixtures", "runs")
ORDER = ["43774871232", "43803384547", "43827766384", "44355318472", "44396952768", "45179434646", "45197793040"]
NOW = S.parse_time("2026-11-23T20:00:00Z")


def fresh():
    return S.Freshness(changed=lambda commit, paths: False, now=NOW)


def soak(name):
    with open(os.path.join(HERE, "fixtures", f"shard_soak.{name}.summary.json")) as f:
        return json.load(f)


def timed_soak():
    s = soak("tip_be9521d3")
    n = s["sessions_started"]
    s["config"].update(turns=16, sessions=n, steady_interval=360, ramp=1800, agent="mix")
    s.update(load_wall_secs=6000, turns=n * 16, successful_turns=n * 16, steady_offered=n * 10, peak_offered=n * 5)
    return s


def points(out):
    return {e["point"]: e["value"] for e in out.entries}


class SoakMemorySignals(unittest.TestCase):
    """The shard soak's memory signals, on two 1/8-density soaks at snapshot
    60,000 (Mac mini, 2026-11-23): ae876092 before the snapshot fix (six
    out-of-memory kills) and be9521d3 with the memory ledger (none)."""

    def test_the_pre_fix_soak_fails_the_gate(self):
        v = points(local.shard_soak(soak("prefix_ae876092"), []))
        self.assertEqual(v["A4"], 6)
        self.assertEqual(v["C3"], round(1751 / 1864, 3))  # no ledger yet: resident set less events and log

    def test_the_ledger_remainder_is_c3(self):
        out = local.shard_soak(soak("tip_be9521d3"), [])
        v = points(out)
        self.assertIsNone(v["A4"])  # No timed offers recorded.
        self.assertEqual(v["C3"], round(633 / 1273, 3))
        self.assertNotIn("U13", v)  # U13 is its own proof's (prove_memory_restart.py)

    def test_a_crash_fails_the_gate_and_a_controlled_restart_does_not(self):
        s = timed_soak()
        s["restarts"] = [{"t": 900.0, "node": 2}]
        v = points(local.shard_soak(s, []))
        self.assertEqual(v["A4"], 0)
        self.assertNotIn("U13", v)
        s["crashes"] = [{"t": 950.0, "node": 3, "code": 101}]
        v = points(local.shard_soak(s, []))
        self.assertEqual(v["A4"], 1)

    def test_below_full_density_the_soak_uses_the_calibrated_spacing(self):
        self.assertEqual(local.snapshot_every(1.0), 20_000)
        self.assertEqual(local.snapshot_every(0.125), 60_000)

    def test_gate_restarts_by_cause(self):
        k = cloud.restart_kinds({"a": "2 (OOMKilled)", "b": "1 (exit 75)", "c": "1 (exit 101)", "d": "3 (Error)"})
        self.assertEqual(k, {"oom": 2, "controlled": 1, "crash": 1, "unknown": 3})


def soak_run(name, at):
    out = local.shard_soak(timed_soak() if name == "tip_be9521d3" else soak(name), [])
    for e in out.entries:
        e["density"] = out.density
    return {"run": f"soak-{name}", "at": at, "commit": "x", "fingerprint": CFG.fingerprint,
            "levels": ["L2"], "density": out.density, "entries": out.entries, "invalid": []}


class ScaledSoakLevel(unittest.TestCase):
    """A 1/8-density soak counts for per-shard points when its log reached
    about the gate's share of the limit (levels.toml [L2.scaled])."""

    def reference(self):
        return {"run": "full", "at": "2026-11-23T20:00:00Z", "commit": "x",
                "fingerprint": CFG.fingerprint, "levels": ["L4"], "agents": 75000,
                "density": 25000, "entries": [{"point": "A4", "level": "L4",
                    "resident_wal_share": 0.001, "value": 0, "calibration_ready": True}]}

    def test_historical_encoded_log_sizes_cannot_calibrate_resident_memory(self):
        run = soak_run("prefix_ae876092", "2026-11-23T19:10:00Z")
        for runs in ([run], [run, self.reference()]):
            self.assertNotIn("L2", S.states(CFG, runs, fresh())["A4"].cells)
        for e in run["entries"]:
            e["resident_wal_share"] = 0.001
        for patch in ({"agents": 25000}, {"invalid": ["bad"]}, {"density": 2000}):
            self.assertNotIn("L2", S.states(CFG, [run, dict(self.reference(), **patch)], fresh())["A4"].cells)
        self.assertNotIn("L2", S.states(CFG, [run], fresh())["A4"].cells)

    def test_only_measured_resident_share_in_range_counts(self):
        run = soak_run("tip_be9521d3", "2026-11-23T19:10:00Z")
        for share in (0, 0.0001, 0.003, None, True, 0.0012):
            for e in run["entries"]:
                e["resident_wal_share"] = share
            sts = S.states(CFG, [run, self.reference()], fresh())
            self.assertEqual("L2" in sts["A4"].cells, share == 0.0012)
        self.assertEqual(sts["A4"].cells["L2"].c, 0.35)

    def test_a_soak_the_next_gate_contradicted_loses_certainty(self):
        early = soak_run("prefix_ae876092", "2026-11-23T19:10:00Z")
        later = soak_run("tip_be9521d3", "2026-11-23T23:10:00Z")
        for e in early["entries"] + later["entries"]:
            e["resident_wal_share"] = 0.001
        sts = S.states(CFG, [early, self.reference(), later], fresh())
        self.assertEqual(sts["C3"].cells["L2"].c, round(0.35 * 1 / 2, 3))


class Goal(unittest.TestCase):
    def test_points_and_weights(self):
        self.assertEqual(len(CFG.points), 53)
        self.assertEqual(CFG.total_weight, 157)
        ids = {p.id for p in CFG.points}
        self.assertTrue({f"R{i}" for i in range(1, 11)} <= ids)
        self.assertTrue({f"U{i}" for i in range(1, 14)} <= ids)
        # What only shows across many cells is the 1M verifier's (owner, 2026-11-24).
        self.assertFalse({"D1", "D2", "D3", "D4", "D5", "D6", "D8", "E3", "E6"} & ids)
        self.assertFalse(ids & {p.id for p in CFG_1M.points if p.id.startswith("X")})
        # Per-agent cost carries the most weight here.
        self.assertEqual(sum(p.weight for p in CFG.points if p.id.startswith("C")), 30)
        self.assertEqual(CFG.target(CFG.point("B6")), 0.9)

    def test_no_cloud_slice_and_a_near_full_run_counts(self):
        self.assertNotIn("L3", CFG.levels)
        self.assertEqual(CFG.hooks.full_size(CFG), 75_000 * 0.95)
        self.assertEqual(CFG.derived()["shards"], 3)
        self.assertEqual(CFG.title, "75k agents verifier")

    def test_targets_evaluate(self):
        self.assertEqual(CFG.target(CFG.point("U7")), 60)
        self.assertEqual(CFG.target(CFG.point("R10")), 3)


class Registry(unittest.TestCase):
    def names(self, cfg):
        return {c.name: c for c in registry(cfg)}

    def test_each_verifier_gets_only_its_checks(self):
        mine, big = self.names(CFG), self.names(CFG_1M)
        for name in ("tla-models", "prove-leader-failover", "chaos", "soak"):
            self.assertIn(name, mine)
            self.assertNotIn(name, big)
        self.assertNotIn("cloud-slice", mine)
        self.assertIn("cloud-slice", big)
        self.assertEqual(mine["scale"].points, ["B6"])  # 1 to 3 shards; 1 to 8 and the curve are 1M's D1
        for name in ("memory-bench", "bench", "drill", "realism"):  # per-agent cost: 75k only
            self.assertIn(name, mine)
            self.assertNotIn(name, big)
        self.assertNotIn("cluster", mine)  # fleet fit on real machines: 1M only
        self.assertEqual(mine["full"].cost_usd, 40)
        self.assertIn("R10", mine["full"].points)
        self.assertNotIn("R10", big["full"].points)

    def test_fleet_tests_run_only_what_points_need(self):
        plan = fleettests.wanted(CFG)
        self.assertIn("snapshot_memory", plan["everruns-agentd"][0])
        plan_1m = fleettests.wanted(CFG_1M)
        self.assertEqual(set(plan_1m["everruns-agentd"][0]), {"raft_simulation"})
        self.assertFalse(plan_1m["everruns-agentd-testkit"][1])  # no U4-U6 for 1M


class Adapters(unittest.TestCase):
    def test_per_test_points(self):
        text = ("     Running tests/recovery.rs (x)\n"
                "test a_shard_that_loses_two_zones_comes_back_from_the_store_and_the_survivor ... ok\n"
                "test two_zones_lost_while_the_survivor_lagged_still_keeps_every_started_call ... FAILED\n"
                "test a_point_in_time_restore_drops_what_came_after ... ok\n"
                "test result: FAILED. 2 passed; 1 failed\n")
        got = fleettests.parse_tests(text, ["recovery"])
        out = cloud.Output()
        fleettests.test_entries(got, fleettests.BY_TEST, out, "cmd")
        v = {e["point"]: e["value"] for e in out.entries}
        self.assertEqual(v, {"U4": False, "U5": True, "U6": False})  # U6 did not run: fails, never skipped

    def test_drill_durability_numbers(self):
        res = {"sessions": 75000, "shards": 2, "inflight": 3000, "load": {"turns_completed": 75000, "errors": 0}, "rebuilt": {"ok": True}, "rebuild_s": 3.7,
               "kill_to_leader_s": 7.4, "second_messages_lost": 18, "ship_lag_s": {"p99": 1.5},
               "ship_first_s": {"p50": 0.01, "p99": 0.1}, "check": {"first": {"ok": True, "failed_sessions": 0}, "second": {"ok": True, "failed_sessions": 0}}}
        v = {e["point"]: e["value"] for e in local.drill(res).entries}
        self.assertEqual((v["U7"], v["U8"], v["U9"], v["U10"]), (3.7, 7.4, 0.1, 0.006))

    def test_drill_resends_pass_e2_only_when_every_session_finishes(self):
        res = {"sessions": 75000, "shards": 2, "inflight": 3000, "load": {"turns_completed": 75000, "errors": 0}, "rebuilt": {"ok": True}, "rebuild_s": 3.7,
               "kill_to_leader_s": 7.4, "second_messages_lost": 177,
               "check": {"first": {"ok": True, "failed_sessions": 0}, "second": {"ok": True, "failed_sessions": 0}}}
        v = {e["point"]: e["value"] for e in local.drill(res).entries}
        self.assertTrue(v["E2"])  # resends allowed: losses are U10's to judge
        self.assertEqual(v["U10"], 0.059)
        res["check"]["second"] = {"ok": False, "failed_sessions": 1}
        self.assertFalse({e["point"]: e["value"] for e in local.drill(res).entries}["E2"])
        res["check"]["second"], res["rebuilt"] = {"ok": True}, None
        self.assertFalse({e["point"]: e["value"] for e in local.drill(res).entries}["E2"])

    def test_scale_efficiency(self):
        rows = [{"shards": 1, "turns_per_sec": 400.0, "errors": 0},
                {"shards": 2, "turns_per_sec": 790.0, "errors": 0},
                {"shards": 3, "turns_per_sec": 1140.0, "errors": 0}]
        for row in rows:
            row.update(sessions=20000, turns=40000)
        out = local.scale(rows)
        self.assertEqual([e["value"] for e in out.entries], [0.95])
        self.assertEqual(out.metrics["scale_curve"][-1], [3, 1140.0])
        rows[2]["errors"] = 4
        self.assertEqual(local.scale(rows).entries[0]["value"], 0.0)  # dropped turns are not scaling
        self.assertEqual(local.scale(rows[:1]).entries, [])

    def test_ramp_and_peak(self):
        out = local.ramp({"created_per_sec": 41.2, "offered_per_sec": 41.67, "errors": 0, "shed": 3})
        self.assertEqual([(e["point"], e["value"]) for e in out.entries], [("B3", 41.2)])
        self.assertEqual(local.ramp({"created_per_sec": 41.2, "errors": 2}).entries[0]["value"], 0)
        served = {"turns_per_sec": 180.0, "offered_turns_per_sec": 625.0, "shed_share": 0.0005, "errors": 0}
        self.assertEqual(local.peak(served).entries[0]["value"], 180.0)
        # A peak served by shedding more than 0.1% of requests is not served.
        self.assertEqual(local.peak({**served, "shed_share": 0.02}).entries[0]["value"], 0)

    def test_coding_memory(self):
        result = {"sessions": 25000, "turns_per_session": 4, "turns": 100000, "errors": 0,
                  "limit_mb": 8192, "unloaded_sessions": 24000,
                  "gated": {"node_rss_mb_per_1k_sessions": 210.5}}
        out = local.coding_memory(result)
        self.assertEqual([(e["point"], e["value"]) for e in out.entries], [("G1", 210.5)])
        self.assertIn("node limit 8192 MB, 24000 sessions unloaded", out.entries[0]["note"])
        self.assertEqual(out.density, 25000)
        # Turns missing or errors: no pass, whatever the memory.
        out = local.coding_memory({**result, "turns": 99000})
        self.assertEqual(out.entries[0]["value"], 1e9)  # far over the target: no credit

    def test_proof_verdicts(self):
        self.assertEqual(reliability.verdict({"ok": True, "errors": 0}), (True, 0))
        self.assertEqual(reliability.verdict({"load_errors": 2, "check": {"ok": True}}), (False, 2))
        self.assertEqual(reliability.verdict({"load_errors": 0, "check": {"a": {"ok": True}, "b": {"ok": False}}}), (False, 0))
        out = reliability.leader_failover({"ok": True, "election_secs": 1.2, "model_calls_started": 2,
                                           "expected_model_calls": 2, "restarted_leader_caught_up": True})
        self.assertTrue(out.entries[0]["value"])

    def test_a_phased_proof_passes_when_every_phase_does(self):
        res = {"load_a": {"errors": 0}, "load_b": {"errors": 0},
               "check_a": {"ok": True, "failed_sessions": 0}, "check_b": {"ok": True, "failed_sessions": 0}}
        self.assertEqual(reliability.verdict(res), (True, 0))
        res["check_b"]["ok"] = False
        self.assertEqual(reliability.verdict(res), (False, 0))
        res["check_b"]["ok"], res["load_a"]["errors"] = True, 3
        self.assertEqual(reliability.verdict(res), (False, 3))

    def test_a_fault_proof_counts_only_at_goal_density(self):
        def run(density):
            entry = {"point": "R1", "level": "L2", "value": True, "density": density}
            return {"run": "proofs", "at": "2026-11-24T08:58:13Z", "commit": "x", "fingerprint": CFG.fingerprint,
                    "levels": ["L2"], "entries": [entry], "invalid": []}
        self.assertNotIn("L2", S.states(CFG, [run(0)], fresh())["R1"].cells)
        self.assertIn("L2", S.states(CFG, [run(25_000)], fresh())["R1"].cells)
        self.assertEqual(reliability.density({"sessions_per_shard": {"0": 25_010, "1": 24_990}}), 24_990)

    def test_a_store_outage_that_drops_accepted_input_fails_a1(self):
        from unittest import mock
        ch = next(c for c in reliability.CHECKS if "U11" in c.points)
        self.assertIn("A1", ch.points)
        ctx = mock.Mock(cfg=CFG, size=1.0, evidence="/tmp")
        res = {"ok": False, "errors": 0, "accepted_not_completed": 210, "sessions_per_shard": {"0": 25_000},
               "check": {"ok": False, "failed_sessions": 210}}
        with mock.patch.object(reliability, "harness", return_value=(json.dumps(res), "cmd")):
            out = ch.run(ctx)
        self.assertEqual({e["point"]: e["value"] for e in out.entries}, {"U11": False, "A1": False})
        res.update(ok=True, accepted_not_completed=0, check={"ok": True, "failed_sessions": 0})
        with mock.patch.object(reliability, "harness", return_value=(json.dumps(res), "cmd")):
            out = ch.run(ctx)
        self.assertEqual({e["point"]: e["value"] for e in out.entries}, {"U11": True, "A1": True})

    def test_a_proof_that_cannot_run_here_records_nothing(self):
        from unittest import mock
        ch = next(c for c in reliability.CHECKS if "U12" in c.points)
        ctx = mock.Mock(cfg=CFG, size=0.01, evidence="/tmp")
        with mock.patch.object(reliability, "harness", return_value=('{"skipped": "needs mount rights"}', "cmd")):
            out = ch.run(ctx)
        self.assertEqual(out.entries, [])

    def test_every_proof_reads_a_script_that_exists(self):
        for ch in reliability.CHECKS:
            script = ch.command.split()[0]
            self.assertTrue(os.path.exists(os.path.join(C.REPO, script)), script)
        self.assertTrue(os.path.exists(formal.SCRIPT))

    def test_tla_output(self):
        good = "ok   Moves (pass)\nok   MovesUnfenced (fail)\n"
        self.assertFalse(formal.parse(good, 0).entries[0]["value"])  # truncated before the final count
        self.assertFalse(formal.parse(good + "verified 3 configurations\n", 0).entries[0]["value"])
        self.assertTrue(formal.parse(good + "verified 2 configurations\n", 0).entries[0]["value"])
        bad = good + "FAIL GrantsExpiryReleases: expected fail, got pass\n"
        e = formal.parse(bad, 1).entries[0]
        self.assertFalse(e["value"])
        self.assertIn("GrantsExpiryReleases", e["note"])
        self.assertFalse(formal.parse("curl: (22) 403\n", 1).entries[0]["value"])


class CloudEvidence(unittest.TestCase):
    def setUp(self):
        self.data = cloud.read_run(os.path.join(RUNS, ORDER[-1]))
        self.data["summary"]["turns_per_session"] = 10

    def test_incomplete_reports_do_not_pass(self):
        for patch in ({"reports": 1}, {"turns_completed": 0}, {"turns_completed": 725369},
                      {"errors": None}, {"errors": False}, {"drivers": 0}, {"turn": []}):
            with self.subTest(patch=patch):
                data = copy.deepcopy(self.data)
                data["summary"].update(patch)
                values = points(cloud.import_run(data, "broken", "L4", 75000))
                self.assertFalse(values["A1"])
                self.assertFalse(values["E1"])

    def test_streak_requires_complete_distinct_full_runs(self):
        gate_streak = type(CFG.hooks).command.__globals__["gate_streak"]
        self.data["summary"]["stream_errors"] = 0
        self.data["summary"]["shed"] = 0
        self.data["chaos"] = "\n".join(f"t=620: killing cell{i}-0 and a quarter of the executors" for i in range(3))

        def sample(t, nodes):
            count = self.data["summary"]["streaming_sessions"]
            per_node, extra = divmod(count, len(nodes) * 3)
            shards = {}
            for i in range(3):
                shards[str(i)] = []
                for n in nodes:
                    active = per_node + int(extra > 0)
                    extra -= 1
                    shards[str(i)].append([n, dict(leader=2, applied=t, stream_limit=4096,
                                                   active_streams=active, wal_resident_bytes=123456,
                                                   memory_limit_bytes=13312 << 20)])
            return {"t": t, "shards": shards}

        self.data["samples"] = [sample(600, [1, 2, 3]), sample(630, [1, 2, 3]), sample(640, [1, 2, 3])]
        self.assertFalse(points(cloud.import_run(self.data, "no loss", "L4", 75000))["E1"])
        self.data["samples"][1] = sample(630, [2, 3])
        self.data["started"] = 1
        self.data["pods"] = {"items": [
            {"metadata": {"labels": {"batch.kubernetes.io/job-completion-index": str(i)}},
             "status": {"containerStatuses": [{"name": "drive", "state": {
                 "running": {"startedAt": "1970-01-01T00:00:02Z"}}}]}} for i in range(3)]}
        self.data["summary"]["turns_per_session"] = 16
        self.data["summary"]["turns_completed"] = self.data["summary"]["sessions"] * 16
        for histogram in self.data["summary"]["turn"]:
            histogram["count"] = histogram["count"] * 16 // 10
        self.data["driver_totals"] = dict(self.data["summary"], p99_ms=500, verified_outcomes=True)
        out = cloud.import_run(self.data, "full", "L4", 75000)
        self.assertTrue(points(out)["B5"])
        calibration = next(e for e in out.entries if e["point"] == "A4")
        self.assertTrue(calibration["calibration_ready"])
        self.assertEqual(calibration["resident_wal_share"], 123456 / (13312 << 20))
        for shed in (None, False, -1, 2000):
            bad = copy.deepcopy(self.data)
            bad["summary"]["shed"] = bad["driver_totals"]["shed"] = shed
            self.assertFalse(points(cloud.import_run(bad, "shed", "L4", 75000))["A1"])
        for active in (None, False, 0, 4097):
            for idx in (0, 1, 2):
                bad = copy.deepcopy(self.data)
                bad["samples"][idx]["shards"]["0"][0][1]["active_streams"] = active
                self.assertFalse(points(cloud.import_run(bad, "short", "L4", 75000))["B5"])
        current = {"at": "2026-12-02", "agents": out.agents, "imported": "2",
                   "fingerprint": CFG.fingerprint, "entries": out.entries}
        prior = dict(current, at="2026-12-01", imported="1")
        self.assertEqual(gate_streak(CFG, [prior, current], current), 2)
        self.assertEqual(gate_streak(CFG, [dict(prior, agents=24890)], current), 1)
        self.assertEqual(gate_streak(CFG, [prior], dict(current, entries=out.entries[:1])), 0)
        old = copy.deepcopy(current)
        next(e for e in old["entries"] if e["point"] == "B5").pop("concurrent", None)
        self.assertEqual(gate_streak(CFG, [prior], old), 0)
        for lag in (None, 1001):
            bad = copy.deepcopy(current)
            next(e for e in bad["entries"] if e["point"] == "A1")["delivery_p99_ms"] = lag
            self.assertEqual(gate_streak(CFG, [prior], bad), 0)
        short = copy.deepcopy(current)
        next(e for e in short["entries"] if e["point"] == "A1")["completed_turns"] = 600000
        self.assertEqual(gate_streak(CFG, [prior], short), 0)
        for scenario in ("late driver", "missing pods", "single stream", "missing shard group", "only one driver"):
            data = copy.deepcopy(self.data)
            if scenario == "late driver":
                data["pods"]["items"][1]["status"]["containerStatuses"][0]["state"]["running"]["startedAt"] = "1970-01-01T00:10:30Z"
            elif scenario == "missing pods":
                del data["pods"]
            elif scenario == "single stream":
                data["summary"]["streaming_sessions"] = 1
            elif scenario == "missing shard group":
                for row in data["samples"]:
                    row["shards"].pop("2")
            else:
                data["summary"].update(drivers=1, reports=1, turn=[{"count": 725370}])
            entries = cloud.import_run(data, "thin", "L4", 75000).entries
            with self.subTest(scenario=scenario):
                self.assertEqual(gate_streak(CFG, [prior], dict(current, entries=entries)), 0)
        self.data["summary"]["stream_errors"] = 1
        current["entries"] = cloud.import_run(self.data, "full", "L4", 75000).entries
        self.assertEqual(gate_streak(CFG, [prior], current), 0)

    def test_no_finish_and_no_fault(self):
        self.data["finished"] = None
        self.assertFalse(points(cloud.import_run(self.data, "broken", "L4", 75000))["A1"])
        self.data["finished"] = 10000
        self.data["chaos"] = "nothing was killed"
        self.assertFalse(points(cloud.import_run(self.data, "broken", "L4", 75000))["E1"])

    def test_unknown_restart_never_proves_a_clean_run(self):
        for restarts in (None, {"pod": "1 (Error)"}, {"pod": "malformed"}):
            self.data["summary"]["restarts"] = restarts
            self.assertNotEqual(points(cloud.import_run(self.data, "broken", "L4", 75000))["A4"], 0)


class Backtest(unittest.TestCase):
    def test_full_certainty_and_the_streak(self):
        runs, streaks = [], []
        for i, rid in enumerate(ORDER):
            data = cloud.read_run(os.path.join(RUNS, rid))
            data["summary"]["turns_per_session"] = 10  # the archived workload, before driver logs were kept
            out = cloud.import_run(data, rid, "L4", 75_000)
            runs.append({"run": rid, "at": f"2026-11-{10 + i}T00:00:00Z", "commit": "x", "imported": rid,
                         "fingerprint": CFG.fingerprint, "levels": ["L4"], "agents": out.agents,
                         "density": out.density, "entries": out.entries, "invalid": []})
            streaks.append(type(CFG.hooks).command.__globals__["gate_streak"](CFG, runs[:-1], runs[-1]))
        # The historical fault log names only one of three groups.
        self.assertEqual(streaks, [0] * len(ORDER))
        sts = S.states(CFG, runs, fresh())
        self.assertTrue(sts["A1"].gate_failed)  # old waits also counted failed turns
        self.assertEqual(sts["A1"].cells["L4"].c, 1.0)  # 72.5k of 75k counts as full
        self.assertEqual(CFG.hooks.proven_agents(CFG, runs), 0)


if __name__ == "__main__":
    unittest.main()


class Dispatch(unittest.TestCase):
    IMAGE = "ghcr.io/everruns/agentd@sha256:" + "d" * 64

    def test_full_dispatch_pins_the_image_and_fits(self):
        cfg = copy.deepcopy(CFG)
        cfg.goal.setdefault("approval", {})["full_run"] = "test"
        cmd = cloud.dispatch(cfg, "L4", "test", self.IMAGE, dry_run=True)
        self.assertIn(f"inputs[image]={self.IMAGE}", cmd)
        self.assertIn("inputs[sessions]=75000", cmd)
        self.assertIn("inputs[turns]=16", cmd)
        self.assertIn("inputs[steady_interval]=360", cmd)

    def test_a_slice_is_one_cell(self):
        cmd = cloud.dispatch(CFG, "L3", "test", self.IMAGE, dry_run=True)
        self.assertIn("inputs[sessions]=25000", cmd)
        self.assertIn("inputs[cells]=1", cmd)

    def test_no_dispatch_without_a_pinned_image(self):
        with self.assertRaises(SystemExit):
            cloud.dispatch(CFG, "L3", "test", "ghcr.io/everruns/agentd:latest", dry_run=True)


class GateImport(unittest.TestCase):
    """Gate runs go into the journal in order, each with the commit its
    agentd image was built from."""

    DIGEST = "sha256:" + "a" * 64

    def test_image_commit_reads_the_revision_label_through_an_index(self):
        amd, arm = "sha256:" + "1" * 64, "sha256:" + "2" * 64
        answers = {
            "token": {"token": "t"},
            f"manifests/{self.DIGEST}": {"manifests": [
                {"digest": arm, "platform": {"architecture": "arm64"}},
                {"digest": amd, "platform": {"architecture": "amd64"}}]},
            f"manifests/{amd}": {"config": {"digest": "sha256:cfg"}},
            "blobs/sha256:cfg": {"config": {"Labels": {"org.opencontainers.image.revision": "c78b62d7"}}},
        }
        seen = []

        def get(url, token=None, accept=None):
            seen.append(url)
            return next(v for k, v in answers.items() if url.endswith(k) or (k == "token" and "/token?" in url))

        self.assertEqual(cloud.image_commit(self.DIGEST, get), "c78b62d7")
        self.assertFalse(any(arm in u for u in seen))

    def test_run_image_finds_the_agentd_digest(self):
        import json
        import tempfile
        with tempfile.TemporaryDirectory() as d:
            self.assertIsNone(cloud.run_image(d))
            with open(os.path.join(d, "pods.json"), "w") as f:
                json.dump({"items": [{"spec": {"containers": [
                    {"image": "timberio/vector:0.50"}, {"image": f"ghcr.io/everruns/agentd@{self.DIGEST}"}]}}]}, f)
            self.assertEqual(cloud.run_image(d), self.DIGEST)

    def test_only_gate_sized_runs_are_gate_attempts(self):
        self.assertTrue(cloud.is_gate({"summary": {"peak_sessions": 79_197, "sessions": 72_027}}, 75_000))
        self.assertFalse(cloud.is_gate({"summary": {"sessions": 12_000}}, 75_000))
        self.assertFalse(cloud.is_gate({"summary": None}, 75_000))

    def test_next_gate_run_takes_the_oldest_new_gate_run(self):
        import tempfile
        from unittest import mock
        V = type(CFG.hooks).command.__globals__  # this verifier's verifier.py, as config loaded it
        runs = [{"imported": "45197793040"}, {"imported": "run-45313187555"}, {"source": "verify"}]
        self.assertEqual(V["imported_ids"](runs), {45197793040, 45313187555})
        sizes = {1: 10_000, 2: 75_000, 3: 75_000}
        with tempfile.TemporaryDirectory() as d, \
                mock.patch.object(cloud, "gate_runs", return_value=[1, 2, 3]) as listed, \
                mock.patch.object(cloud, "fetch", side_effect=lambda rid, dest: str(rid)), \
                mock.patch.object(cloud, "read_run", side_effect=lambda p: {"summary": {"sessions": sizes[int(p)]}}):
            rid, path, data = V["next_gate_run"](CFG, {"runs": runs, "evidence": d})
        listed.assert_called_once_with(45313187555)
        self.assertEqual(rid, "2")
