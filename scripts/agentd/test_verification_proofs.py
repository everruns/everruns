#!/usr/bin/env python3
"""Policy/control regressions for the executable compatibility/fault proofs."""
import importlib.util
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


if __name__ == "__main__":
    unittest.main()
