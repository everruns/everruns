#!/usr/bin/env python3
"""Policy/control regressions for the executable compatibility/fault proofs."""
import importlib.util
import io
import json
import urllib.error
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch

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


class ProofControls(unittest.TestCase):
    def test_new_protocol_requires_an_exact_previous_writer(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "crates/agentd/src/protocol.rs"
            source.parent.mkdir(parents=True)
            source.write_text("pub const MAX_PROTOCOL_VERSION: u32 = 4;")
            revision, old, new = baseline.resolve("previous", "", root)
            self.assertRegex(revision, r'^[0-9a-f]{40}$')
            self.assertEqual((old, new), (3, 4))
            source.write_text("pub const MAX_PROTOCOL_VERSION: u32 = 5;")
            with self.assertRaisesRegex(RuntimeError, "full pinned"):
                baseline.resolve("previous", "", root)
            self.assertEqual(baseline.resolve("previous", "a"*40, root), ("a"*40, 4, 5))
            with self.assertRaises(RuntimeError):
                baseline.resolve("previous", "main", root)

    def test_current_binary_re_election_does_not_count_as_reverse_success(self):
        with patch.object(mixed, "until", side_effect=[2, 3, 3, 1, True]), \
             patch.object(mixed, "caught_up"), patch.object(mixed.fleet, "kill") as killed, \
             patch.object(mixed.fleet, "start") as started:
            attempts = mixed.old_leads_again(1, [2, 3], "new-binary")
            self.assertEqual([x["elected"] for x in attempts], [3, 1])
            self.assertEqual(killed.call_count, 2)
            self.assertEqual(started.call_count, 2)

    def test_a_schedule_that_never_elects_old_fails(self):
        with patch.object(mixed, "until", side_effect=[2, 3] * 12), \
             patch.object(mixed, "caught_up"), patch.object(mixed.fleet, "kill"), \
             patch.object(mixed.fleet, "start"):
            with self.assertRaisesRegex(AssertionError, "12 real elections"):
                mixed.old_leads_again(1, [2, 3], "new-binary")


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


if __name__ == "__main__":
    unittest.main()
