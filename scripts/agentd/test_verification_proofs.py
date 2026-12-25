#!/usr/bin/env python3
"""Policy/control regressions for the executable compatibility/fault proofs."""
import importlib.util
import argparse
import ast
import io
import json
import urllib.error
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import Mock, patch

HERE = Path(__file__).resolve().parent


def load(name):
    spec = importlib.util.spec_from_file_location(name, HERE / (name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


baseline = load("mixed_protocol_baseline")
mixed = load("prove_mixed_protocol")
fleet = load("fleet")
stall_guard = load("memory_restart_stall")
rejoin = load("prove_rejoin_under_load")


class ProofControls(unittest.TestCase):
    def test_rejoin_waits_for_consensus_before_choosing_a_victim(self):
        # Run 49726818654 reported a leader while all replicas were still
        # catching up at index zero. Term 2 was the first stable term.
        boot = (2, 1, 0, 1)
        ready = (2, 2, 4, 0)
        samples = [boot] * 3 + [ready] * 3 + [ready, ready, (1, 2, 4, 0)] + [ready] * 6
        with (patch.object(rejoin, "replica_status", side_effect=samples) as sample,
              patch.object(rejoin.time, "sleep")):
            self.assertEqual(rejoin.wait_for_ready_shard(), (2, 2))
            self.assertEqual(sample.call_count, 15)

    def test_rejoin_never_drives_an_unready_or_split_shard(self):
        ready = (2, 2, 8, 0)
        for bad in [(2, 2, 0, 0), (2, 2, 8, 1), (2, 3, 8, 0), (None, 2, 8, 0),
                    (2, None, 8, 0), (2, 2, None, 0), (2, 2, 8, None)]:
            with (self.subTest(bad=bad), patch.object(rejoin, "replica_status", side_effect=[ready, bad, ready] * 2),
                  patch.object(rejoin.time, "monotonic", side_effect=[0, 0, 1, 31]),
                  patch.object(rejoin.time, "sleep"), self.assertRaises(RuntimeError)):
                rejoin.wait_for_ready_shard()

    def test_runtime5_requires_the_actual_controller_and_delivery_assertions(self):
        validate = load("prove_cp_history_custody").validate_report
        delivery = dict(cp_fleet="real", provider="owned_local_tls_capture", earlier_reply_thread=True,
                        first_durable_trigger=True, forged_reference_refused=True, persisted_schedule=True,
                        task_wake_latest_thread=True)
        report = dict(ok=True, executed_cases=1, runtime5=True, platform_cli=True, saved_scripts=True,
                      personal_management=True, helper_model=True, external_dreaming=True,
                      conversation_delivery=delivery)
        validate("runtime5", report)
        legacy = dict(delivery, requester_wake_top_level=True)
        del legacy["task_wake_latest_thread"]
        with self.assertRaisesRegex(RuntimeError, "task_wake_latest_thread"):
            validate("runtime5", dict(report, conversation_delivery=legacy))
        for key in report:
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                validate("runtime5", {k: v for k, v in report.items() if key != k})
        for key in delivery:
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                validate("runtime5", dict(report, conversation_delivery=dict(delivery, **{key: 1})))

    def test_restarted_replica_keeps_executor_routing(self):
        with (tempfile.TemporaryDirectory() as tmp, patch.object(fleet, "STATE", tmp),
              patch.object(fleet, "TOPO", str(Path(tmp) / "topology.json")),
              patch.object(fleet, "EXTRA", str(Path(tmp) / "extra.json")),
              patch.object(fleet, "wait_ready"), patch.object(fleet, "start_executor"),
              patch.object(fleet, "supervise"), patch.object(fleet.subprocess, "Popen") as spawn):
            spawn.return_value.pid = 123
            with patch.dict(fleet.os.environ, AGENTD_EXECUTOR_CAP="789"):
                fleet.up(1, 1, 7100, 2)
            with patch.dict(fleet.os.environ, clear=True):
                fleet.start(0, 1)
            self.assertEqual([c.kwargs["env"].get("AGENTD_EXECUTOR_CAP")
                              for c in spawn.call_args_list], ["789", "789"])

    def test_seed_requires_every_first_turn(self):
        with patch.object(fleet, "nodes_of", return_value=[1]), patch.object(fleet, "addr", return_value="test"), \
             patch.object(fleet.subprocess, "run") as run, patch.object(fleet.urllib.request, "urlopen") as read:
            for patch_report in (dict(errors=1), dict(turns_completed=0), dict(errors=None),
                                 dict(successful_turns=0), dict(successful_turns=True), {}):
                report = dict(sessions=1, turns_completed=1, errors=0)
                report.update(patch_report)
                run.return_value = Mock(returncode=0, stdout=json.dumps(report))
                with self.assertRaisesRegex(RuntimeError, "seed incomplete"):
                    fleet.seed(1, which=[0])
                read.assert_not_called()
            read.return_value.__enter__.return_value = io.StringIO('{"sessions":1}')
            run.return_value = Mock(returncode=0, stdout=json.dumps(dict(report, successful_turns=1)))
            self.assertEqual(fleet.seed(1, which=[0]), {"0": 1})

    def test_new_protocol_requires_an_exact_previous_writer(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "crates/agentd/src/cluster/protocol.rs"
            source.parent.mkdir(parents=True)
            legacy = source.parent.parent / "protocol.rs"
            legacy.write_text("pub const MAX_PROTOCOL_VERSION: u32 = 3;")
            self.assertEqual(baseline.version(root), 3)
            source.write_text("pub const MAX_PROTOCOL_VERSION: u32 = 4;")
            revision, old, new = baseline.resolve("previous", "", root)
            self.assertRegex(revision, r'^[0-9a-f]{40}$')
            self.assertEqual((old, new), (3, 4))
            source.write_text("pub const MAX_PROTOCOL_VERSION: u32 = 5;")
            revision, old, new = baseline.resolve("previous", "", root)
            self.assertRegex(revision, r'^[0-9a-f]{40}$')
            self.assertEqual((old, new), (4, 5))
            # A merged protocol-four pin qualifies five's baseline. The next
            # unpinned writer must still refuse a floating or absent revision.
            unpinned = max(baseline.BASELINES) + 1
            source.write_text(f"pub const MAX_PROTOCOL_VERSION: u32 = {unpinned + 1};")
            with self.assertRaisesRegex(RuntimeError, "full pinned"):
                baseline.resolve("previous", "", root)
            self.assertEqual(baseline.resolve("previous", "a"*40, root),
                             ("a"*40, unpinned, unpinned + 1))
            with self.assertRaises(RuntimeError):
                baseline.resolve("previous", "main", root)

    def test_current_binary_re_election_does_not_count_as_reverse_success(self):
        with patch.object(mixed, "until", side_effect=[2, 3, 3, 1, True]), \
             patch.object(mixed, "caught_up"), patch.object(mixed, "request_old_election") as requested, \
             patch.object(mixed.fleet, "kill") as killed, \
             patch.object(mixed.fleet, "start") as started:
            attempts = mixed.old_leads_again(1, [2, 3], "new-binary")
            self.assertEqual([x["elected"] for x in attempts], [3, 1])
            self.assertEqual(killed.call_count, 2)
            self.assertEqual(started.call_count, 2)
            self.assertEqual(requested.call_args_list, [unittest.mock.call(1)] * 2)

    def test_a_schedule_that_never_elects_old_fails(self):
        with patch.object(mixed, "until", side_effect=[2, 3] * 12), \
             patch.object(mixed, "caught_up"), patch.object(mixed, "request_old_election") as requested, \
             patch.object(mixed.fleet, "kill") as killed, patch.object(mixed.fleet, "start") as started:
            with self.assertRaisesRegex(AssertionError, "12 real elections"):
                mixed.old_leads_again(1, [2, 3], "new-binary")
            self.assertEqual(requested.call_count, 12)
            self.assertEqual(killed.call_count, 12)
            self.assertEqual(started.call_count, 12)

    def test_reverse_election_checks_old_catchup_before_kill_and_real_trigger(self):
        order = []
        with patch.object(mixed, "until", side_effect=[2, 1, True]), \
             patch.object(mixed, "caught_up", side_effect=lambda n, peers: order.append(("caught", n))), \
             patch.object(mixed.fleet, "kill", side_effect=lambda shard, n, sig: order.append(("kill", n))), \
             patch.object(mixed, "request_old_election", side_effect=lambda n: order.append(("elect", n)), create=True), \
             patch.object(mixed.fleet, "start", side_effect=lambda shard, n: order.append(("start", n))):
            attempts = mixed.old_leads_again(1, [2, 3], "new-binary")
        self.assertEqual(order, [("caught", 1), ("kill", 2), ("elect", 1), ("start", 2), ("caught", 2)])
        self.assertEqual(attempts, [{"killed_current": 2, "requested_old_election": 1, "elected": 1}])

    def test_old_election_accepts_empty_success_and_sends_real_post(self):
        response = io.BytesIO(b"")
        response.status = 200
        with patch.object(mixed.fleet, "addr", return_value="127.0.0.1:17201"), \
             patch.object(mixed.urllib.request, "urlopen", return_value=response) as opened:
            mixed.request_old_election(1)
        request = opened.call_args.args[0]
        self.assertEqual(request.full_url, "http://127.0.0.1:17201/shard/pressure")
        self.assertEqual(request.get_method(), "POST")
        self.assertEqual(opened.call_args.kwargs, {"timeout": 10})

    def test_old_election_refusal_fails_without_accepting_current_leadership(self):
        response = io.BytesIO(b"")
        response.status = 503
        with patch.object(mixed.fleet, "addr", return_value="127.0.0.1:17201"), \
             patch.object(mixed.urllib.request, "urlopen", return_value=response):
            with self.assertRaisesRegex(RuntimeError, "HTTP 503"):
                mixed.request_old_election(1)


class ProofProtocolControls(unittest.TestCase):
    @staticmethod
    def reports(active, maximum=4):
        return [{"shard": 0, "node": node, "min_protocol_version": 1,
                 "max_protocol_version": maximum, "active_protocol_version": active}
                for node in (1, 2, 3)]

    def test_default_ratchets_every_next_version_and_reports_actual_replicas(self):
        for target in (4, 5):
            with self.subTest(target=target):
                initial = self.reports(1, target)
                observations = [initial, initial] + [self.reports(v, target) for v in range(2, target + 1)]
                observations.append(self.reports(target, target))
                with patch.object(fleet, "protocol_reports", side_effect=observations), \
                     patch.object(fleet, "leader", return_value=1), \
                     patch.object(fleet, "addr", return_value="127.0.0.1:7101"), \
                     patch.object(fleet.time, "sleep"), \
                     patch.object(fleet.urllib.request, "urlopen", side_effect=lambda *args, **kwargs: io.BytesIO(b"{}")) as opened:
                    result = fleet.finalize_protocol()
                self.assertEqual(result, {"protocol_version": target, "replicas": self.reports(target, target)})
                self.assertEqual([json.loads(call.args[0].data)["version"] for call in opened.call_args_list],
                                 list(range(2, target + 1)))

    def test_explicit_legacy_control_does_not_ratchet(self):
        initial = self.reports(1)
        with patch.object(fleet, "protocol_reports", return_value=initial), \
             patch.object(fleet.urllib.request, "urlopen") as opened:
            self.assertEqual(fleet.finalize_protocol(1)["protocol_version"], 1)
        opened.assert_not_called()

    def test_unsupported_voter_and_downgrade_fail_before_any_post(self):
        unsupported = self.reports(1)
        unsupported[-1]["max_protocol_version"] = 3
        for reports, target in [(unsupported, 4), (self.reports(4), 3)]:
            with self.subTest(target=target), \
                 patch.object(fleet, "protocol_reports", return_value=reports), \
                 patch.object(fleet.urllib.request, "urlopen") as opened:
                with self.assertRaisesRegex(RuntimeError, "cannot finalize"):
                    fleet.finalize_protocol(target)
                opened.assert_not_called()

    def test_refused_ratchet_never_falls_back_to_active_one(self):
        clock = [0]
        with patch.object(fleet, "protocol_reports", return_value=self.reports(1)), \
             patch.object(fleet, "leader", return_value=1), \
             patch.object(fleet, "addr", return_value="127.0.0.1:7101"), \
             patch.object(fleet.time, "monotonic", side_effect=lambda: clock[0]), \
             patch.object(fleet.time, "sleep", side_effect=lambda _: clock.__setitem__(0, 46)), \
             patch.object(fleet.urllib.request, "urlopen", side_effect=urllib.error.HTTPError("owned", 409, "refused", {}, None)):
            with self.assertRaisesRegex(RuntimeError, "refused protocol 4"):
                fleet.finalize_protocol()

    def test_recovery_observation_waits_for_all_replicas_without_finalizing(self):
        views = self.reports(3) + self.reports(4)
        with patch.object(fleet, "shards", return_value=["0"]), \
             patch.object(fleet, "nodes_of", return_value={"1": "", "2": "", "3": ""}), \
             patch.object(fleet, "addr", side_effect=lambda shard, node: f"127.0.0.1:{7100 + node}"), \
             patch.object(fleet.time, "sleep"), \
             patch.object(fleet.urllib.request, "urlopen", side_effect=[io.BytesIO(json.dumps(view).encode()) for view in views]) as opened:
            self.assertEqual(fleet.protocol_reports(4), self.reports(4))
        self.assertEqual(opened.call_count, 6)
        self.assertTrue(all(call.args[0].endswith("/shard/inspect") for call in opened.call_args_list))

    def test_invalid_advertisement_cannot_authorize_a_ratchet(self):
        for field, value in [("min_protocol_version", 0), ("max_protocol_version", "4"), ("node", 99)]:
            view = self.reports(1)[0]
            view[field] = value
            with self.subTest(field=field), \
                 patch.object(fleet, "shards", return_value=["0"]), \
                 patch.object(fleet, "nodes_of", return_value={"1": ""}), \
                 patch.object(fleet, "addr", return_value="127.0.0.1:7101"), \
                 patch.object(fleet.urllib.request, "urlopen", return_value=io.BytesIO(json.dumps(view).encode())):
                with self.assertRaises(RuntimeError):
                    fleet.protocol_reports()

    def test_lost_recovery_floor_is_not_repaired(self):
        clock = [0]
        with patch.object(fleet, "shards", return_value=["0"]), \
             patch.object(fleet, "nodes_of", return_value={"1": "", "2": "", "3": ""}), \
             patch.object(fleet, "addr", side_effect=lambda shard, node: f"127.0.0.1:{7100 + node}"), \
             patch.object(fleet.time, "monotonic", side_effect=lambda: clock[0]), \
             patch.object(fleet.time, "sleep", side_effect=lambda _: clock.__setitem__(0, 46)), \
             patch.object(fleet.urllib.request, "urlopen", side_effect=[io.BytesIO(json.dumps(view).encode()) for view in self.reports(3)]) as opened:
            with self.assertRaisesRegex(RuntimeError, "did not attest protocol 4"):
                fleet.protocol_reports(4)
        self.assertEqual(opened.call_count, 3)
        self.assertTrue(all(call.args[0].endswith("/shard/inspect") for call in opened.call_args_list))


class MemoryRestartStallControls(unittest.TestCase):
    @staticmethod
    def reading(**changes):
        reading = {"rss": 504 << 20, "limit": 512 << 20,
                   "pending": True, "restarting": False, "behind": False}
        return dict(reading, **changes)

    def test_crossed_announced_node_is_not_replaced_by_lowest_driven_id(self):
        # Actual failed CI: node1=497MiB, node3=504MiB at the trigger.
        shares = {1: 497 / 512, 3: 504 / 512}
        readings = {1: self.reading(rss=497 << 20, pending=False), 3: self.reading()}
        candidates = [n for n in (1, 3)
                      if stall_guard.announced_candidate(n, (3, 1), shares[n], 0.983, readings[n])]
        self.assertEqual(candidates, [3])
        with patch.object(stall_guard, "identity", return_value="owned-start"), \
             patch.object(stall_guard.atexit, "register"):
            guard = stall_guard.StallGuard(65, {1: 101, 2: 102, 3: 103}, 3, (3, 1), 0.983,
                                          readings[3], shares[3])
        self.assertEqual(guard.target, 3)
        self.assertEqual(guard.report()["announced_reading"], readings[3])

    def test_rss_alone_and_ineligible_or_missing_intent_cannot_select_a_target(self):
        for reading in [None, {}, self.reading(pending=False), self.reading(behind=True),
                        self.reading(restarting=True), self.reading(limit=0),
                        self.reading(rss="504"), self.reading(rss=497 << 20)]:
            with self.subTest(reading=reading):
                self.assertFalse(stall_guard.announced_candidate(3, (3, 1), 504 / 512, 0.983, reading))
        self.assertFalse(stall_guard.announced_candidate(2, (3, 1), 504 / 512, 0.983, self.reading()))
        self.assertFalse(stall_guard.announced_candidate(3, (3, 1), 497 / 512, 0.983, self.reading()))

    def test_reused_pid_is_never_stopped_and_pressure_interval_still_requires65_seconds(self):
        with patch.object(stall_guard, "identity", side_effect=["original", "replacement"]), \
             patch.object(stall_guard.atexit, "register"), patch.object(stall_guard.os, "kill") as killed:
            guard = stall_guard.StallGuard(65, {1: 101, 2: 102, 3: 103}, 3, (3, 1), 0.983,
                                          self.reading(), 504 / 512)
            with self.assertRaisesRegex(RuntimeError, "identity changed"):
                guard.pause()
            killed.assert_not_called()
        with self.assertRaises(ValueError):
            stall_guard.StallGuard(64, {1: 101, 2: 102, 3: 103}, 3, (3, 1), 0.983,
                                  self.reading(), 504 / 512)


class EmergencyStallPhaseControls(unittest.TestCase):
    def test_memory_runner_real_parser_constructs_and_renders_help_without_starting_a_fleet(self):
        source = ast.parse((HERE / "prove_memory_restart.py").read_text())
        # Execute only the actual parser construction/argument declarations.
        # Python 3.14 validates help at add_argument; format_help also catches
        # invalid %-format strings on earlier Python versions, without a fleet.
        declarations = []
        for statement in source.body:
            if (isinstance(statement, ast.Assign)
                    and any(isinstance(target, ast.Name) and target.id == "p"
                            for target in statement.targets)):
                declarations.append(statement)
            elif (isinstance(statement, ast.Expr) and isinstance(statement.value, ast.Call)
                  and isinstance(statement.value.func, ast.Attribute)
                  and isinstance(statement.value.func.value, ast.Name)
                  and statement.value.func.value.id == "p"
                  and statement.value.func.attr == "add_argument"):
                declarations.append(statement)
        namespace = {"argparse": argparse, "__doc__": ast.get_docstring(source)}
        exec(compile(ast.Module(body=declarations, type_ignores=[]),
                     "<memory-runner-parser>", "exec"), namespace)
        parser = namespace["p"]
        rendered = parser.format_help()
        self.assertIn("98.3%", rendered)
        self.assertNotIn("98.3%%", rendered)
        self.assertEqual(parser.parse_args(["--stall-s", "65"]).stall_s, 65)

    def test_recovery_before_new_exits_is_independent_of_replica_id_order(self):
        for previous, exiting in ((3, 1), (1, 3)):
            with self.subTest(previous=previous, exiting=exiting):
                down = {previous: 166.8}
                views = {previous: {"leader": 2, "applied": 1000},
                         2: {"leader": 2, "applied": 1050}}
                ready = {"rss": 100, "limit": 1000, "pending": False,
                         "behind": False, "restarting": False}
                recovered = stall_guard.recover_before_new_exits(down, 2, views.get, lambda _: ready)
                self.assertFalse(any(node != exiting for node in down))
                self.assertEqual(recovered[previous]["down_since"], 166.8)
                self.assertEqual(recovered[previous]["applied"], 1000)
                self.assertEqual(recovered[previous]["observed_leader_applied"], 1050)
                self.assertEqual(recovered[previous]["pressure"], ready)

    def test_unready_previous_replica_still_counts_as_an_overlap(self):
        for state in (None, {"leader": None, "applied": 1000},
                      {"leader": 2, "applied": 899}):
            with self.subTest(state=state):
                down = {3: 166.8}
                views = {3: state, 2: {"leader": 2, "applied": 1000}}
                self.assertEqual(stall_guard.recover_before_new_exits(down, 2, views.get, lambda _: None), {})
                self.assertTrue(any(node != 1 for node in down))
                self.assertEqual(down, {3: 166.8})

    def test_early_startup_pressure_cannot_clear_a_restarting_replica(self):
        for pressure in (None, {"rss": 0, "behind": False, "restarting": False},
                         {"rss": 100, "behind": True, "restarting": False},
                         {"rss": 100, "behind": False, "restarting": True}):
            with self.subTest(pressure=pressure):
                down = {3: 166.8}
                views = {3: {"leader": 2, "applied": 1000}, 2: {"leader": 2, "applied": 1050}}
                self.assertEqual(stall_guard.recover_before_new_exits(
                    down, 2, views.get, lambda _: pressure), {})
                self.assertEqual(down, {3: 166.8})

    def test_peer_ballast_waits_until_lowest_candidate_is_actually_paused(self):
        driven = (3, 1)
        self.assertEqual(stall_guard.ballast_threshold(1, driven, False), 0.95)
        self.assertEqual(stall_guard.ballast_threshold(3, driven, False), 0.0)
        self.assertEqual(stall_guard.ballast_threshold(1, driven, True), 0.0)
        self.assertEqual(stall_guard.ballast_threshold(3, driven, True), 0.983)

    def test_actual_ramp_decision_does_not_stop_at_the_recorded_raw_rss_plateau(self):
        # Actual failed trace: t200.8, rounded VmRSS487MiB, ballast390MiB;
        # product never logged Emergency or exposed a pending announcement.
        # Its final exact reading was not retained. Model the source's concrete
        # whole-MiB boundary:486MiB is949permille even when raw VmRSS rounds487.
        reading = MemoryRestartStallControls.reading(rss=486 << 20, pending=False)
        source = ast.parse((HERE / "prove_memory_restart.py").read_text())
        body = next(node.body for node in ast.walk(source) if isinstance(node, ast.For)
                    and isinstance(node.target, ast.Name) and node.target.id == "n"
                    and any(isinstance(item, ast.If) and "n in pressing" in ast.unparse(item.test)
                            for item in node.body))
        declarations = []
        for item in body:
            if isinstance(item, ast.Assign) and any(isinstance(t, ast.Name) and t.id in ("threshold", "ramp") for t in item.targets):
                declarations.append(item)
            elif isinstance(item, ast.If) and any(isinstance(child, ast.Assign)
                    and any(isinstance(t, ast.Name) and t.id == "ramp" for t in child.targets)
                    for child in item.body):
                declarations.append(item)
        decision = next(item.test for item in body if isinstance(item, ast.If) and "n in pressing" in ast.unparse(item.test))
        namespace = {"a": Mock(stall_s=65, limit_mb=512), "n": 1, "driven": (3, 1),
                     "stall": None, "share": 487 / 512, "step": 1, "pressing": {1, 3},
                     "announcement": reading, "emergency_reserve": stall_guard.EmergencyReserve(),
                     "ballast_threshold": stall_guard.ballast_threshold,
                     "emergency_ballast_needed": getattr(stall_guard, "emergency_ballast_needed", None)}
        exec(compile(ast.Module(body=declarations, type_ignores=[]), "<actual-ramp-decision>", "exec"), namespace)
        self.assertTrue(eval(compile(ast.Expression(body=decision), "<actual-ramp-condition>", "eval"), namespace))

    def test_emergency_feedback_holds_at_real_threshold_or_pending_and_preserves_bounds(self):
        reading = MemoryRestartStallControls.reading(rss=486 << 20, pending=False)
        self.assertTrue(stall_guard.emergency_ballast_needed(487 / 512, 1 / 512, reading))
        for changes in ({"rss": 487 << 20}, {"pending": True}, {"behind": True}, {"restarting": True}):
            with self.subTest(changes=changes):
                self.assertFalse(stall_guard.emergency_ballast_needed(487 / 512, 1 / 512, dict(reading, **changes)))
        self.assertFalse(stall_guard.emergency_ballast_needed(0.98 - 1 / 512, 1 / 512, reading))
        self.assertFalse(stall_guard.emergency_ballast_needed(487 / 512, 1 / 512, None))
        self.assertTrue(stall_guard.emergency_ballast_needed(0.90, 1 / 512, None))

    def test_emergency_path_requires_real_pending_below_direct98_and_lowest_node(self):
        reading = MemoryRestartStallControls.reading(rss=487 << 20)
        self.assertTrue(stall_guard.announced_candidate(1, (3, 1), 487 / 512, 0.92,
                                                       reading, "emergency_30s"))
        for node, changes in [(1, {"pending": False}), (1, {"rss": 504 << 20}),
                              (1, {"rss": 470 << 20}), (3, {})]:
            with self.subTest(node=node, changes=changes):
                self.assertFalse(stall_guard.announced_candidate(node, (3, 1), 487 / 512, 0.92,
                                                                dict(reading, **changes), "emergency_30s"))
        # Merely lowering the threshold must not reinterpret a normal 98% case.
        self.assertFalse(stall_guard.announced_candidate(1, (3, 1), 487 / 512, 0.95, reading))

    def test_pending_emergency_survives_the_actual949_permille_reading(self):
        # Actual process failure: the product announced and restarted at949
        # after its 30-second timer, while the proof insisted on current950.
        limit = 512 << 20
        rss = limit * 949 // 1000
        reading = MemoryRestartStallControls.reading(rss=rss)
        self.assertTrue(stall_guard.announced_candidate(1, (3, 1), rss / limit, 0.92,
                                                       reading, "emergency_30s"))
        for changes in ({"pending": False}, {"behind": True}, {"restarting": True},
                        {"rss": limit * 919 // 1000}, {"rss": limit * 980 // 1000 + 1}):
            with self.subTest(changes=changes):
                self.assertFalse(stall_guard.announced_candidate(
                    1, (3, 1), rss / limit, 0.92, dict(reading, **changes), "emergency_30s"))

    def test_actual_controlled_exit_must_confirm_emergency_instead_of_stale_pending(self):
        marker = "ERROR pressure: out of memory: restarting before the kernel kills this node "
        self.assertEqual(stall_guard.emergency_exit_permille(marker + "node=1 permille=949"), 949)
        for line in ("", "permille=949", marker, marker + "permille=919", marker + "permille=980"):
            with self.subTest(line=line):
                self.assertIsNone(stall_guard.emergency_exit_permille(line))

    def test_actual_ansi_styled_restart_retains_the_strict_emergency_reading(self):
        # Exact target-node line from the failed CI proof, including SGR styling.
        styled = (
            '\x1b[2m2026-12-09T07:57:43.378919Z\x1b[0m \x1b[31mERROR\x1b[0m \x1b[2meverruns_agentd::pressure\x1b[0m\x1b[2m:\x1b[0m out of '
            'memory: restarting before the kernel kills this node \x1b[3mshard\x1b[0m\x1b[2m=\x1b[0m0 \x1b[3mnode\x1b[0m\x1b[2m=\x1b[0m1 '
            '\x1b[3mpermille\x1b[0m\x1b[2m=\x1b[0m951'
        )
        self.assertEqual(stall_guard.emergency_exit_permille(styled), 951)
        for value in (919, 980):
            with self.subTest(value=value):
                self.assertIsNone(stall_guard.emergency_exit_permille(styled.replace("951", str(value))))

    def test_recovery_headroom_requires_both_readings_and_retains_real_pending(self):
        reading = MemoryRestartStallControls.reading(rss=487 << 20)
        self.assertTrue(stall_guard.recovery_headroom_ready(487 / 512, reading))
        for share, changes in [(0.983, {}), (0.95, {"rss": 504 << 20}),
                               (0.91, {}), (0.95, {"rss": 470 << 20}),
                               (0.95, {"pending": False}), (0.95, {"restarting": True}),
                               (0.95, {"behind": True}), (0.95, {"limit": 0})]:
            with self.subTest(share=share, changes=changes):
                self.assertFalse(stall_guard.recovery_headroom_ready(share, dict(reading, **changes)))

    def test_synthetic_ballast_cannot_drop_before_the_complete_pressure_interval(self):
        callback = Mock(return_value=[{"headroom": "confirmed"}])
        clock = [64.9]
        with patch.object(stall_guard, "identity", return_value="owned"), \
             patch.object(stall_guard.atexit, "register"), \
             patch.object(stall_guard, "stopped", return_value=True), \
             patch.object(stall_guard.time, "monotonic", side_effect=lambda: clock[0]):
            guard = stall_guard.StallGuard(65, {1: 101, 2: 102, 3: 103}, 1, (2, 1), 0.983,
                                          MemoryRestartStallControls.reading(rss=487 << 20), 487 / 512,
                                          candidate_threshold=0.92, due_path="emergency_30s",
                                          before_resume=callback)
            guard.active, guard.started, guard.pressured = True, 0, 0
            observations = {1: (101, None), 2: (102, None), 3: (103, None)}
            with patch.object(guard, "resume") as resume:
                guard.poll(observations, {1: 0.95, 2: 0.983, 3: 0.3})
                callback.assert_not_called()
                resume.assert_not_called()
                clock[0] = 65.1
                guard.poll(observations, {1: 0.95, 2: 0.983, 3: 0.3})
                callback.assert_called_once_with()
                resume.assert_called_once_with()
                self.assertEqual(guard.recovery_headroom, [{"headroom": "confirmed"}])

    def test_live_leader_omits_stopped_lowest_pid_to_preserve_peer_ramp_budget(self):
        calls = []
        def read(node):
            calls.append(node)
            return {"leader": 3}
        self.assertEqual(stall_guard.live_leader((1, 2, 3), 1, read), 3)
        self.assertEqual(calls, [2])

    def test_both_scenarios_register_term_and_int_unconditionally_for_owned_cleanup(self):
        source = ast.parse((HERE / "prove_memory_restart.py").read_text())
        registrations = []
        for statement in source.body:
            if not isinstance(statement, ast.Expr) or not isinstance(statement.value, ast.Call):
                continue
            call = statement.value
            if (isinstance(call.func, ast.Attribute) and isinstance(call.func.value, ast.Name)
                    and call.func.value.id == "signal" and call.func.attr == "signal"):
                registrations.append(call)
        # Top-level registration is shared by the normal and stalled paths.
        self.assertEqual({call.args[0].attr for call in registrations}, {"SIGTERM", "SIGINT"})
        self.assertTrue(all(isinstance(call.args[1], ast.Name)
                            and call.args[1].id == "interrupted" for call in registrations))
        handler = next(statement for statement in source.body
                       if isinstance(statement, ast.FunctionDef) and statement.name == "interrupted")
        namespace = {}
        exec(compile(ast.Module(body=[handler], type_ignores=[]), "<owned-cleanup-handler>", "exec"), namespace)
        for signal_name in ("SIGTERM", "SIGINT"):
            with self.subTest(signal=signal_name), self.assertRaisesRegex(SystemExit, "interrupted by signal"):
                namespace["interrupted"](signal_name, None)

    def test_ci_keeps_separate_normal98_and_emergency_stall_commands_and_artifacts(self):
        workflow = (HERE.parents[1] / ".github/workflows/agentd-drill.yml").read_text()
        normal = workflow.split("- name: Prove both restarts at 98% pressure", 1)[1].split("- name:", 1)[0]
        stalled = workflow.split("- name: Prove a stalled memory candidate cannot restart its peers", 1)[1].split("- name:", 1)[0]
        for command in (normal, stalled):
            self.assertIn("--sessions 100 --turns 3 --think 0.2 --limit-mb 512", command)
            self.assertIn("--warm-s 5 --max-s 600", command)
        self.assertNotIn("--stall-s", normal)
        self.assertIn("--stall-s 65", stalled)
        self.assertIn('"$RUNNER_TEMP/agentd-memory-restart-98"', normal)
        self.assertIn('"$RUNNER_TEMP/agentd-stalled-memory-restart"', stalled)
        self.assertLess(workflow.index(normal), workflow.index(stalled))
        self.assertIn("name: agentd-memory-restart-98", workflow)
        self.assertIn("name: agentd-stalled-memory-restart", workflow)
        self.assertIn("timeout-minutes: 75", workflow)

    def test_emergency_evidence_preserves_real_reading_and_65_second_peer_barrier(self):
        reading = MemoryRestartStallControls.reading(rss=487 << 20)
        with patch.object(stall_guard, "identity", return_value="owned"), \
             patch.object(stall_guard.atexit, "register"), patch.object(stall_guard.os, "kill"), \
             patch.object(stall_guard, "stopped", return_value=True), \
             patch.object(stall_guard, "resident_bytes", return_value=500 << 20), \
             patch.object(stall_guard.time, "monotonic", side_effect=[0, 64.9, 65, 65]):
            guard = stall_guard.StallGuard(65, {1: 101, 2: 102, 3: 103}, 1, (3, 1), 0.983,
                                          reading, 487 / 512, candidate_threshold=0.95,
                                          due_path="emergency_30s", phase={"timer_authority": "node pending below 98%"})
            guard.active = True
            guard.started = 0
            guard.poll({1: (101, None), 2: (102, None), 3: (103, None)}, {1: 487 / 512, 3: 504 / 512})
            guard.poll({1: (101, None), 2: (102, None), 3: (103, None)}, {1: 487 / 512, 3: 504 / 512})
            self.assertTrue(guard.active)
            guard.poll({1: (101, None), 2: (102, None), 3: (103, None)}, {1: 487 / 512, 3: 504 / 512})
            self.assertFalse(guard.active)
            report = guard.report()
            self.assertTrue(report["ok"])
            self.assertEqual(report["other_candidate_pressured_seconds"], 65)
            self.assertEqual(report["due_path"], "emergency_30s")
            self.assertEqual(report["resume_observation"], {"pid": 101, "process_identity": "owned", "rss_bytes": 500 << 20})


class MemoryRestartOwnershipControls(unittest.TestCase):
    @staticmethod
    def proof_function(name, namespace):
        source = ast.parse((HERE / "prove_memory_restart.py").read_text())
        function = next(x for x in source.body if isinstance(x, ast.FunctionDef) and x.name == name)
        exec(compile(ast.Module(body=[function], type_ignores=[]), "<memory-proof>", "exec"), namespace)
        return namespace[name]

    def test_owned_handle_retains_actual_exit_status_instead_of_unknown_reap(self):
        process = Mock(pid=303)
        process.poll.side_effect = [None, 75]
        owned = stall_guard.OwnedNodeProcesses()
        owned.children[303] = process
        exited = self.proof_function("exited", {"node_processes": owned})
        self.assertIsNone(exited(303))
        self.assertEqual(exited(303), 75)
        self.assertEqual(process.poll.call_count, 2)

    def test_unknown_process_cannot_infer75_from_a_restart_announcement(self):
        exited = self.proof_function("exited", {"node_processes": stall_guard.OwnedNodeProcesses()})
        with self.assertRaisesRegex(RuntimeError, "missing owned"):
            exited(303)

    def test_scoped_node_handles_survive_another_spawn_and_factory_is_restored(self):
        first, second, driver = Mock(pid=301), Mock(pid=303), Mock(pid=999)
        factory = Mock(side_effect=[first, second, driver])
        with patch.object(stall_guard.subprocess, "Popen", factory):
            with stall_guard.OwnedNodeProcesses() as owned:
                self.assertIs(stall_guard.subprocess.Popen(["testnode", "node"]), first)
                self.assertIs(stall_guard.subprocess.Popen(["testnode", "node"]), second)
                self.assertIs(stall_guard.subprocess.Popen(["drive", "load"]), driver)
                self.assertIs(owned.children[301], first)
                self.assertIs(owned.children[303], second)
                self.assertNotIn(999, owned.children)
            self.assertIs(stall_guard.subprocess.Popen, factory)
            with self.assertRaisesRegex(RuntimeError, "cancelled"):
                with stall_guard.OwnedNodeProcesses():
                    raise RuntimeError("cancelled")
            self.assertIs(stall_guard.subprocess.Popen, factory)

    def test_actual503mib_peer_sample_keeps_handoff_headroom_until_first_recovers(self):
        # F063: t210.6 raw527167488B then537346048B during leadership change.
        share = 527167488 / (512 << 20)
        self.assertLess(share, 0.983)  # Old feedback requested another MiB here.
        self.assertGreater(share, stall_guard.normal_ballast_threshold(1, (3, 1), set()))
        self.assertEqual(stall_guard.normal_ballast_threshold(3, (3, 1), set()), 0.983)
        self.assertEqual(stall_guard.normal_ballast_threshold(1, (3, 1), {1}), 0.90)
        self.assertEqual(stall_guard.normal_ballast_threshold(1, (3, 1), {3}), 0.983)
        self.assertEqual(stall_guard.normal_ballast_threshold(2, (1, 2), set()), 0.90)
        self.assertEqual(stall_guard.normal_ballast_threshold(2, (1, 2), {1}), 0.983)

    def test_normal_pass_requires_both_actual_direct_threshold_exit_readings(self):
        from types import SimpleNamespace
        source = ast.parse((HERE / "prove_memory_restart.py").read_text())
        assignment = next(x for x in ast.walk(source) if isinstance(x, ast.Assign)
                          and ast.unparse(x.targets[0]) == "res['ok']")
        namespace = dict(driven=(3, 1), restarted={3, 1}, overlap=0, leader_restarted=True,
                         handed_over=True, crashes=[], ooms=[], check={"ok": True},
                         report={"errors": 0}, a=SimpleNamespace(stall_s=0))
        for reading, expected in [(980, True), (984, True), (979, False), (949, False), (None, False)]:
            with self.subTest(reading=reading):
                namespace.update(res={}, restarts=[{"restart_permille": 984}, {"restart_permille": reading}])
                exec(compile(ast.Module(body=[assignment], type_ignores=[]), "<normal-outcome>", "exec"), namespace)
                self.assertIs(namespace["res"]["ok"], expected)
        namespace.update(a=SimpleNamespace(stall_s=65), res={"stall": {"ok": True}},
                         restarts=[{"restart_permille": 949}, {"restart_permille": 951}])
        exec(compile(ast.Module(body=[assignment], type_ignores=[]), "<stall-outcome>", "exec"), namespace)
        self.assertTrue(namespace["res"]["ok"])


class MemoryRestartHandoffControls(unittest.TestCase):
    def test_captured_e591_second_leader_exit_has_post_exit_witness(self):
        # e591: node3 led through501.1; node1 led from504 through513.
        restarts = [{"node": 1, "t": 504.0, "code": 75, "was_leader": True},
                    {"node": 3, "t": 510.0, "code": 75, "was_leader": True}]
        timeline = [{"t": 501.1, "leader": 3}, {"t": 504.0, "leader": 1},
                    {"t": 510.0, "leader": 1}, {"t": 511.0, "leader": 1}]
        self.assertEqual(stall_guard.leader_handoff_witness(restarts, timeline),
                         {"node": 3, "exit_t": 510.0, "alternate_leader": 1, "observed_t": 511.0})

    def test_normal_leader_exit_still_requires_an_actual_later_alternate(self):
        restart = {"node": 3, "t": 212.4, "code": 75, "was_leader": True}
        self.assertEqual(stall_guard.leader_handoff_witness([restart], [{"t": 213, "leader": 1}]),
                         {"node": 3, "exit_t": 212.4, "alternate_leader": 1, "observed_t": 213})

    def test_pre_exit_same_frame_unknown_or_same_leader_cannot_witness(self):
        restart = {"node": 3, "t": 510, "code": 75, "was_leader": True}
        for timeline in ([], [{"t": 509, "leader": 1}], [{"t": 510, "leader": 1}],
                         [{"t": 511, "leader": None}], [{"t": 511, "leader": 3}]):
            with self.subTest(timeline=timeline):
                self.assertIsNone(stall_guard.leader_handoff_witness([restart], timeline))

    def test_uncontrolled_exit_or_nonleader_cannot_witness(self):
        for code, was_leader in ((-1, True), (74, True), (None, True), (75, False)):
            with self.subTest(code=code, was_leader=was_leader):
                self.assertIsNone(stall_guard.leader_handoff_witness(
                    [{"node": 3, "t": 510, "code": code, "was_leader": was_leader}],
                    [{"t": 511, "leader": 1}]))

    def test_proof_reports_and_requires_the_actual_handoff_witness(self):
        source = ast.parse((HERE / "prove_memory_restart.py").read_text())
        calls = [x for x in ast.walk(source) if isinstance(x, ast.Call)
                 and isinstance(x.func, ast.Name) and x.func.id == "leader_handoff_witness"]
        self.assertEqual([ast.unparse(x) for x in calls], ["leader_handoff_witness(restarts, timeline)"])
        assignment = next(x for x in ast.walk(source) if isinstance(x, ast.Assign)
                          and ast.unparse(x.targets[0]) == "handed_over")
        for witness in (None, {"node": 3, "exit_t": 510, "alternate_leader": 1, "observed_t": 511}):
            namespace = {"handoff_witness": witness}
            exec(compile(ast.Module(body=[assignment], type_ignores=[]), "<handoff-outcome>", "exec"), namespace)
            self.assertIs(namespace["handed_over"], witness is not None)
        self.assertIn('"leader_handoff_witness": handoff_witness', (HERE / "prove_memory_restart.py").read_text())


class EmergencyReserveControls(unittest.TestCase):
    @staticmethod
    def reading(permille, **changes):
        return dict({"rss": permille, "limit": 1000, "pending": False,
                     "behind": False, "restarting": False}, **changes)

    def start(self):
        reserve = stall_guard.EmergencyReserve()
        self.assertEqual(reserve.observe(101, "owned", 0.954460144, self.reading(953), 392, 512, 10), 378)
        return reserve

    def test_actual_d3ff_initial_sample_releases_once_then_waits_for_real_pending(self):
        reserve = self.start()
        self.assertEqual(reserve.initial["reading"]["rss"], 953)
        self.assertIsNone(reserve.observe(101, "owned", 0.954, self.reading(953), 378, 512, 10.5))
        self.assertFalse(reserve.ready)  # Stale RSS must not trigger another release.
        self.assertIsNone(reserve.observe(101, "owned", 0.927, self.reading(926), 378, 512, 40))
        self.assertFalse(reserve.ready)  # Elapsed proof time never substitutes for pending.
        reserve.observe(101, "owned", 0.927, self.reading(926, pending=True), 378, 512, 41)
        self.assertTrue(reserve.ready)
        self.assertEqual(reserve.report()["request"]["target_share"], 0.925)

    def test_no_reserve_before_real95_product_reading(self):
        reserve = stall_guard.EmergencyReserve()
        self.assertIsNone(reserve.observe(101, "owned", 0.954, self.reading(949), 392, 512, 10))
        self.assertIsNone(reserve.initial)
        for permille in (949, 953):
            with self.subTest(permille=permille), self.assertRaisesRegex(RuntimeError, "before pending"):
                reserve.observe(101, "owned", 0.954, self.reading(permille, pending=True), 392, 512, 40)

    def test_lost_hysteresis_floor_or_direct_threshold_crossing_fails(self):
        for share, permille in ((0.919, 925), (0.925, 919), (0.98, 925), (0.925, 980)):
            with self.subTest(share=share, permille=permille):
                reserve = self.start()
                with self.assertRaisesRegex(RuntimeError, "hysteresis bounds"):
                    reserve.observe(101, "owned", share, self.reading(permille), 378, 512, 11)

    def test_changed_process_or_invalid_feedback_fails(self):
        for pid, token in ((102, "owned"), (101, "reused"), (101, None)):
            with self.subTest(pid=pid, token=token):
                reserve = self.start()
                with self.assertRaisesRegex(RuntimeError, "identity changed"):
                    reserve.observe(pid, token, 0.927, self.reading(926), 378, 512, 11)
        for reading in (None, self.reading(926, behind=True), self.reading(926, restarting=True)):
            with self.subTest(reading=reading):
                reserve = self.start()
                with self.assertRaisesRegex(RuntimeError, "actual pressure feedback"):
                    reserve.observe(101, "owned", 0.927, reading, 378, 512, 11)

    def test_pending_without_applied_headroom_cannot_pause(self):
        reserve = self.start()
        with self.assertRaisesRegex(RuntimeError, "before actual reserve"):
            reserve.observe(101, "owned", 0.954, self.reading(953, pending=True), 378, 512, 40)
        self.assertFalse(reserve.ready)
        # Actual failed d3ff reading remains rejected by the final assertion.
        self.assertIsNone(stall_guard.emergency_exit_permille(
            "out of memory: restarting before the kernel kills this node permille=1005"))

    def test_runner_requires_reserve_before_pause_and_prevents_reramp(self):
        source = (HERE / "prove_memory_restart.py").read_text()
        self.assertIn("if (emergency_reserve.ready and peak_share[n] < 0.98", source)
        self.assertIn("ramp = (emergency_reserve.initial is None", source)
        self.assertIn('"candidate_reserve": emergency_reserve.report()', source)


if __name__ == "__main__":
    unittest.main()
