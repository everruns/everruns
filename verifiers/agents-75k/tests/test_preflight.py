"""Regressions from the December fleet runs. No subprocess may launch paid work."""
import copy
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from checks import Output, cloud, fleettests, formal, local, model, reliability
from .test_agents75k import CFG, points, soak, timed_soak


class Preflight(unittest.TestCase):
    def test_local_memory_limits_follow_the_layout(self):
        ctx = SimpleNamespace(cfg=CFG, size=0.125, evidence="/tmp")
        with patch.object(local.X, "run_logged", return_value=("{}", 0)) as run:
            for script, scale in (("prove_rejoin_under_load.py", 1), ("shard_soak.py", ctx.size)):
                with self.subTest(script=script), patch.dict(os.environ, AGENTD_EXECUTOR_MEMORY_LIMIT_MB="99999"):
                    _, command = local.harness(ctx, script, [], "run")
                    env = run.call_args.kwargs["env"]
                    limit = str(int(CFG.layout["executor_memory_limit_mb"] * scale))
                    self.assertEqual(env["AGENTD_STREAM_PROFILE"], "dense")
                    self.assertEqual(env["AGENTD_EXECUTOR_MEMORY_LIMIT_MB"], limit)
                    self.assertIn(f"AGENTD_EXECUTOR_MEMORY_LIMIT_MB={limit}", command)
                    if scale == 1:
                        self.assertEqual(env["AGENTD_MEMORY_LIMIT_MB"], str(CFG.layout["node_memory_limit_mb"]))

    def test_functional_tests_do_not_time_an_outage_or_stream_latency(self):
        out = Output()
        mapping = {"stream": "B5", "control_plane": "E5"}
        fleettests.entries({name: (2, 0) for name in mapping}, mapping, out, "cargo")
        self.assertEqual([e["value"] for e in out.entries], [None, None])

    def test_no_implicit_zero_from_empty_proof(self):
        self.assertFalse(reliability.verdict({"ok": True})[0])
        evidence = {"ok": True, "caught_up_secs": 1, "turn_completed_secs": 2, "deadline_secs": 100}
        self.assertTrue(reliability.adapt("R2", evidence, "catch up").entries[0]["value"])
        evidence["turn_completed_secs"] = 101
        self.assertFalse(reliability.adapt("R2", evidence, "catch up").entries[0]["value"])

    def test_capacity_needs_executor_and_scaling_measurements(self):
        metrics = {"shard_core_ms_per_turn": 2, "executor_core_ms_per_turn": 1}
        run = {"levels": ["L2"], "fingerprint": CFG.fingerprint, "at": "2026-12-01",
               "run": "bench", "metrics": metrics}
        ctx = SimpleNamespace(cfg=CFG, runs=[run], profile=model.load_profile())
        self.assertIsNone(points(model.run(ctx))["B1"])
        metrics.update(turn_seconds_in_flight=100, executor_mb_per_running_turn=1,
                       scale_efficiency=1.0)
        out = model.run(ctx)
        self.assertEqual(out.metrics["limiting_resource"], "executor slots")
        self.assertLess(points(out)["B1"], CFG.derived()["turns_per_sec"])
        metrics.update(executor_mb_per_running_turn=30)
        self.assertEqual(model.run(ctx).metrics["limiting_resource"], "executor memory")
        metrics.update(scale_efficiency=0.001)
        self.assertEqual(model.run(ctx).metrics["limiting_resource"], "shard CPU")

    def test_broken_tlc_is_not_an_expected_counterexample(self):
        with tempfile.TemporaryDirectory() as tmp:
            java = Path(tmp, "java")
            # Simulate safe configurations passing and a JVM crash on each bug.
            java.write_text("""#!/bin/sh
case "$*" in
    *Unfenced*|*ExpiryReleases*|*ByIndexOnly*|*FencedByName*|*CountEveryLease*|*AnswerOnQuorum*|*BucketOnly*)
        echo 'Error: JVM failure'
        exit 1 ;;
    *) echo 'Model checking completed. No error has been found.' ;;
esac
""")
            java.chmod(0o700)
            env = dict(os.environ, PATH=tmp + os.pathsep + os.environ["PATH"], TLA2TOOLS_JAR=str(java))
            run = subprocess.run(["bash", formal.SCRIPT], env=env, text=True, capture_output=True)
            self.assertNotEqual(run.returncode, 0)
            self.assertIn("FAIL MovesUnfenced", run.stdout)

    def test_one_node_full_dispatch(self):
        # A changed runtime limit must trigger a layout review in both models.
        src = Path(__file__).resolve().parents[3] / "crates/agentd/src/stream/mod.rs"
        limit = CFG.layout["load_workflow"]["streams_per_node"]
        self.assertIn(f"const MAX_STREAMS: usize = {limit};", src.read_text())
        plan = cloud.preflight(CFG)
        self.assertEqual(plan["requested_mib"], 184448)
        self.assertEqual(plan["missing_fault_groups"], [])
        self.assertEqual(plan["minimum_steady_turns"], 750000)
        self.assertEqual(plan["planned_turns"], 1200000)
        self.assertEqual(plan["required_streams"], 15000)
        self.assertEqual(plan["stream_profile"], "dense")
        dense = CFG.layout["load_workflow"]["dense_streams_per_node"]
        self.assertIn(f"const DENSE_STREAMS: usize = {dense};", src.read_text())
        self.assertEqual(plan["surviving_stream_slots"], 24576)
        self.assertTrue(plan["ok"], plan["problems"])
        self.assertTrue(cloud.preflight(CFG, 25000)["ok"])
        image = "ghcr.io/everruns/agentd@sha256:" + "a" * 64
        for level in ("L3", "L4"):
            self.assertIn("inputs[stream_profile]=dense", cloud.dispatch(CFG, level, "test", image, dry_run=True))

    @patch("checks.cloud.subprocess.run")
    def test_wrong_stream_profile_cannot_provision(self, start):
        cfg = copy.deepcopy(CFG)
        for profile in ("standard", "bogus"):
            cfg.layout["load_workflow"]["stream_profile"] = profile
            plan = cloud.preflight(cfg)
            self.assertFalse(plan["ok"])
            if profile == "standard":
                self.assertEqual(plan["surviving_stream_slots"], 6144)
            with self.assertRaisesRegex(SystemExit, "stream"):
                cloud.dispatch(cfg, "L3", "test", "ghcr.io/everruns/agentd@sha256:" + "a" * 64)
        start.assert_not_called()

    def test_rejoin_requires_completed_streams_and_stable_term(self):
        good = dict(ok=True, sessions=10, turns_completed=100, successful_turns=100, turns_per_session=10, errors=0, stream_errors=0,
                    streaming_sessions=2, stream_delivery=dict(finished_sessions=2, duplicates=0, missing=0, p99_ms=1000, events=20),
                    caught_up_secs=3, follower_gap_at_end=2, term_before_load=3, term_at_restart=3,
                    leader_terms_after_restart=[3], term_at_end=3, shed=0)
        self.assertTrue(local.evidence.rejoined(good))
        for patch in (dict(successful_turns=None), dict(turns_completed=99), dict(leader_terms_after_restart=[]), dict(term_at_restart=1),
                      dict(term_before_load=2), dict(term_at_end=4), dict(shed=1),
                      dict(stream_delivery={}), dict(streaming_sessions=5),
                      dict(stream_delivery=dict(good["stream_delivery"], p99_ms=1001))):
            self.assertFalse(local.evidence.rejoined(dict(good, **patch)))

    @patch("checks.cloud.subprocess.run")
    def test_no_spend_even_with_approval_if_the_fleet_cannot_fit(self, start):
        cfg = copy.deepcopy(CFG)
        cfg.layout["node_memory_limit_mb"] = 14336
        self.assertEqual(cloud.preflight(cfg)["requested_mib"], 193664)
        with self.assertRaisesRegex(SystemExit, "preflight"):
            cloud.dispatch(cfg, "L4", "test", "ghcr.io/everruns/agentd@sha256:" + "a" * 64)
        start.assert_not_called()

    def test_preflight_rechecks_limits_and_faults_independently(self):
        for field, value in (("fault_groups", [1]), ("allocatable_millicpu", 38050),
                             ("allocatable_mib", 185000)):
            cfg = copy.deepcopy(CFG)
            self.assertTrue(cloud.preflight(cfg)["ok"])
            cfg.layout["load_workflow"][field] = value
            self.assertFalse(cloud.preflight(cfg)["ok"])
        cfg = copy.deepcopy(CFG)
        cfg.goal["pace"]["steady_minutes"] = 120
        self.assertFalse(cloud.preflight(cfg)["ok"])

    def test_timed_delivery_evidence_must_match_every_driver(self):
        report = dict(sessions=100, agent="mix", ramp_secs=1800, wall_secs=6001, turns_per_session=16, steady_interval=360, steady_offered=1000,
                      peak_offered=500, streaming_sessions=20, streamed_events=10000,
                      stream_delivery=dict(events=9500, p99_ms=900, duplicates=0, missing=0, finished_sessions=20))
        self.assertEqual(local.evidence.timed_delivery(report), 900)
        for key, value in (("p99_ms", None), ("duplicates", 1), ("missing", 1), ("finished_sessions", 19)):
            bad = dict(report, stream_delivery=dict(report["stream_delivery"], **{key: value}))
            self.assertIsNone(local.evidence.timed_delivery(bad))
        for patch in (dict(peak_offered=499), dict(ramp_secs=0), dict(agent="sim"), dict(wall_secs=1200)):
            self.assertIsNone(local.evidence.timed_delivery(dict(report, **patch)))

    def test_nonzero_exit_with_valid_json_cannot_pass(self):
        with patch.object(local.X, "run_logged", return_value=('{"ok":true}', 1)):
            with self.assertRaises(RuntimeError):
                local.harness(type("Ctx", (), {"evidence": "/tmp"}), "scale.py", [], "test")

    def test_large_timed_sample_must_cover_the_scenarios_it_ran(self):
        d = dict(sessions=5000, turns_per_session=16, streaming_sessions=1000,
                 scenarios={"chat": {"count": 64000}, "flaky-429": {"count": 16000}},
                 stream_scenarios={"chat": 800, "flaky-429": 200})
        self.assertTrue(local.evidence.sampled_mix(d))
        for sample in (None, {"chat": 1000}, {"chat": 800, "flaky-429": 199}, {"chat": 800, "other": 200}):
            self.assertFalse(local.evidence.sampled_mix(dict(d, stream_scenarios=sample)))
        self.assertFalse(local.evidence.sampled_mix(dict(d, scenarios={})))

    def test_do_not_extrapolate_a_short_run_to_an_hour(self):
        s = soak("tip_be9521d3")
        samples = [{"t": t, "nodes": {"3": {"rss_mb": 120}}} for t in range(0, 1801, 60)]
        self.assertNotIn("F1", points(local.shard_soak(s, samples)))

    def test_kill_log_without_catchup_does_not_prove_recovery(self):
        s = soak("tip_be9521d3")
        self.assertFalse(points(local.shard_soak(s, [])).get("E1"))
        s["turns_missing"] = 42
        self.assertFalse(points(local.shard_soak(s, [])).get("E1"))
        self.assertNotEqual(points(local.shard_soak(s, []))["A4"], 0)

    def test_rate_and_scale_require_complete_evidence(self):
        for errors in (None, False, -1, "0"):
            with self.subTest(errors=errors):
                self.assertEqual(points(local.ramp({"created_per_sec": 100, "errors": errors}))["B3"], 0)
        self.assertEqual(points(local.peak({"turns_per_sec": 700, "errors": 0}))["B2"], 0)
        self.assertEqual(points(local.scale([{"shards": n, "turns_per_sec": 100*n, "errors": 0}
                                             for n in (1, 2)])).get("B6", 0), 0)

    def test_drill_needs_both_ledgers(self):
        r = {"sessions": 5, "shards": 2, "rebuilt": {"ok": True}, "rebuild_s": 2,
             "kill_to_leader_s": 3, "second_messages_lost": 0, "check": {}}
        self.assertFalse(points(local.drill(r))["E2"])
        r.update(load={"turns_completed": 5, "errors": 0}, check={"first": {"ok": True}, "second": {"ok": True}})
        self.assertFalse(points(local.drill(r))["E2"])

    def test_contradictory_proofs(self):
        for result in ({"ok": "false"}, {"ok": True, "check": {"ok": False}},
                       {"ok": True, "accepted_not_completed": 1}, {"ok": True, "check": {"ok": True, "failed_sessions": 1}}):
            with self.subTest(result=result):
                self.assertFalse(reliability.verdict(result)[0])
        self.assertFalse(points(reliability.leader_failover({"ok": True, "expected_model_calls": 2,
                         "model_calls_started": 3, "restarted_leader_caught_up": True}))["R1"])

    def test_successful_outcomes_cannot_be_replaced_by_completion_counters(self):
        d = dict(sessions=10, turns_completed=160, successful_turns=160, turns_per_session=16,
                 errors=0, shed=0, stream_errors=0, streamed_events=1000, streaming_sessions=2)
        with tempfile.TemporaryDirectory() as tmp:
            log = Path(tmp) / "drive-0-test.log"
            run = dict(summary=dict(d, drivers=1, reports=1, turn=[dict(count=160)]), finished=1)
            for successes in (None, False, 159, 160):
                log.write_text(json.dumps(dict(d, successful_turns=successes), indent=2))
                run["driver_totals"] = local.evidence.driver_totals(tmp)
                self.assertEqual(local.evidence.complete(run), successes == 160)

    def test_missed_offers_invalidate_timed_soak(self):
        s = timed_soak()
        self.assertEqual(local.evidence.soak_kills(s), 0)
        self.assertEqual(local.evidence.soak_kills(soak("tip_be9521d3"), require_timed=False), 0)
        for patch in (dict(steady_interval=None), dict(steady_interval=24), dict(ramp=90), dict(agent="sim")):
            self.assertIsNone(local.evidence.soak_kills(dict(s, config=dict(s["config"], **patch))))
        self.assertIsNone(local.evidence.soak_kills(dict(s, load_wall_secs=330)))
        for field in ("steady_offered", "peak_offered", "successful_turns"):
            self.assertIsNone(local.evidence.soak_kills(dict(s, **{field: s[field] - 1})))

    def test_incomplete_or_inconsistent_soak_cannot_prove_zero_kills(self):
        s = soak("tip_be9521d3")
        s["config"]["turns"] = 1
        self.assertIsNone(points(local.shard_soak(s, []))["A4"])
        s["config"].pop("turns")
        s["peak_rss_mb"]["1"] = 0
        self.assertIsNone(points(local.shard_soak(s, []))["A4"])

    def test_partial_driver_report_cannot_train_the_model(self):
        run = {"levels": ["L4"], "imported": "46756930668", "run": "partial",
               "at": "2026-12-01", "fingerprint": CFG.fingerprint,
               "entries": [{"point": "A1", "reconciled": True, "value": False}],
               "metrics": {"store_puts_per_turn": 1}}
        self.assertFalse(model.measured(CFG, [run]))
        run["entries"][0]["value"] = True
        self.assertFalse(model.measured(CFG, [run]))
        run["entries"][0]["simultaneous"] = True
        self.assertTrue(model.measured(CFG, [run]))

    def test_pilot_is_scored_against_its_rendered_job_without_fleet_credit(self):
        args = "load --agent sim --sessions 10 --turns 16 --duration 120 --stream 0.2 --steady-interval 72".split()
        job = {"spec": {"completions": 1, "template": {"spec": {"containers": [{"args": args}]}}}}
        delivery = dict(events=800, p99_ms=999, duplicates=0, missing=0, finished_sessions=2)
        d = dict(sessions=10, agent="sim", ramp_secs=120, wall_secs=960, turns_per_session=16,
                 steady_interval=72, steady_offered=100, peak_offered=50, stream_delivery=delivery,
                 turns_completed=160, successful_turns=160, errors=0, shed=0, stream_errors=0,
                 streamed_events=1000, streaming_sessions=2)
        with tempfile.TemporaryDirectory() as tmp:
            def score(report):
                Path(tmp, "drive-0-test.log").write_text(json.dumps(report, indent=2))
                run = dict(summary=dict(report, drivers=1, reports=1, turn=[dict(count=160)], restarts={}),
                           finished=1, driver_totals=local.evidence.driver_totals(tmp))
                self.assertIsNone(run["driver_totals"].get("p99_ms"))
                return cloud.workload_failures(run, job, 0, CFG.goal["limits"])
            self.assertEqual(score(d), [])
            for change in (dict(steady_offered=99), dict(peak_offered=49), dict(errors=1),
                           dict(steady_interval=None), dict(successful_turns=159), dict(agent="mix"),
                           dict(stream_delivery=dict(delivery, p99_ms=1001)), dict(stream_delivery=None),
                           dict(streaming_sessions=1), dict(wall_secs=400), dict(stream_errors=1)):
                with self.subTest(change=change):
                    self.assertTrue(score(dict(d, **change)))
            job["spec"]["completions"] = 2
            self.assertTrue(score(d))

    def test_failed_driver_keeps_only_safe_stream_diagnostics(self):
        with tempfile.TemporaryDirectory() as tmp:
            report = dict(sessions=5000, turns_per_session=16, turns_completed=74320, successful_turns=77203,
                          errors=355, shed=0, stream_errors=4357, streamed_events=1160114, streaming_sessions=1000,
                          stream_error_kinds={"404": 4334, "drain": 22, "private response": 1})
            Path(tmp, "drive-0-test.log").write_text(json.dumps(report, indent=2))
            totals = local.evidence.driver_totals(tmp)
            self.assertEqual(totals["kinds"], {"404": 4334, "drain": 22})
            self.assertFalse(totals["verified_outcomes"])

    def test_fast_replacement_can_prove_pilot_recovery_only(self):
        pod = dict(metadata=dict(name="cell0-2", uid="new", creationTimestamp="1970-01-01T00:00:12Z"),
                   status=dict(conditions=[dict(type="Ready", status="True", lastTransitionTime="1970-01-01T00:00:15Z")]))
        run = dict(started=1, finished=100, pods=dict(items=[pod]), victims="cell0-2\told\n",
                   chaos="t=10: killing cell0-2 and a quarter of the executors")
        rows = [{"t": t, "nodes": [dict(id=f"0/{n}", leader=n == 1, applied=100 * t)
                                   for n in (1, 2, 3)]} for t in (9, 12, 16)]
        self.assertFalse(local.evidence.fault_covered(run, rows))
        self.assertTrue(local.evidence.fault_covered(run, rows, pilot=True))
        self.assertFalse(local.evidence.fault_covered(run, rows[:2], pilot=True))
        for changed in (dict(victims="cell0-2\tnew"), dict(victims=""), dict(started=8)):
            self.assertFalse(local.evidence.fault_covered(dict(run, **changed), rows, pilot=True))
        rows[-1]["nodes"][-1]["applied"] = 100
        self.assertFalse(local.evidence.fault_covered(run, rows, pilot=True))

    def test_executor_loss_needs_every_requested_replacement(self):
        def pod(n):
            return dict(metadata=dict(name=f"executor-{n}", uid=f"new-{n}", creationTimestamp="1970-01-01T00:00:12Z"),
                        status=dict(conditions=[dict(type="Ready", status="True", lastTransitionTime="1970-01-01T00:00:15Z")]))
        run = dict(started=1, finished=100, pods=dict(items=[pod(0), pod(1)]),
                   victims="executor-0\told-0\nexecutor-1\told-1\n",
                   chaos="t=10: killing cell0-2 and a quarter of the executors")
        self.assertTrue(local.evidence.executors_replaced(run, 2))
        self.assertFalse(local.evidence.executors_replaced(run, 3))
        self.assertFalse(local.evidence.executors_replaced(dict(run, victims=""), 2))
        self.assertFalse(local.evidence.executors_replaced(dict(run, finished=14), 2))
        self.assertFalse(local.evidence.executors_replaced(dict(run, chaos=""), 2))
        run["pods"]["items"][1]["metadata"]["uid"] = "old-1"
        self.assertFalse(local.evidence.executors_replaced(run, 2))
