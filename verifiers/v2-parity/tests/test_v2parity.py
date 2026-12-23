"""The v2 parity verifier: its goal and points, the W1 wiring diff on
crafted manifests (and that it fails when a plane drops a service), and the
P1 import of a check-orgs output."""

import os
import unittest

from checks import production, shapes, wiring
from engine import config as C
from engine import score as S

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
CFG = C.load(ROOT)


def row(tools=(), installed=(), outcome="runs"):
    return {"outcome": outcome, "tools": list(tools), "installed": list(installed)}


BASE = ["service:EgressService", "service:SessionFileSystem"]


class Points(unittest.TestCase):
    def test_nine_points_weigh_100_with_two_gates(self):
        self.assertEqual(len(CFG.points), 9)
        self.assertEqual(CFG.total_weight, 100)
        self.assertEqual(sorted(p.id for p in CFG.points if p.gate), ["P1", "W1"])

    def test_the_levels_are_code_local_prod(self):
        self.assertEqual({k: v["certainty"] for k, v in CFG.levels.items()},
                         {"L1": 0.40, "L2": 0.70, "L4": 1.00})


class WiringDiff(unittest.TestCase):
    def test_same_wiring_has_no_difference(self):
        v1 = {"(none)": row(installed=BASE), "github": row(["github_pr"], BASE + ["extension:SandboxWorkspace"])}
        self.assertEqual(wiring.differences(v1, dict(v1)), [])

    def test_a_service_the_shard_forgets_is_a_difference(self):
        # The production gap of 2026-12-02: the sandbox workspace extension
        # was not installed on agentd, so repository tools could not run.
        v1 = {"github": row(["github_pr"], BASE + ["extension:SandboxWorkspace"])}
        agentd = {"github": row(["github_pr"], BASE)}
        self.assertEqual(wiring.differences(v1, agentd), [("github", "extension:SandboxWorkspace", "v1")])

    def test_a_tool_only_the_shard_has_is_information_not_a_loss(self):
        v1 = {"web": row(["web_fetch"], BASE)}
        agentd = {"web": row(["web_fetch", "web_search"], BASE)}
        lost, open_, shard_only = wiring.judge(v1, agentd, [])
        self.assertEqual((lost, open_), ([], []))
        self.assertEqual(shard_only, [("web", "tool:web_search", "agentd")])

    def test_a_tool_v1_declares_and_the_shard_lacks_is_lost(self):
        v1 = {"spawn_agents": row(["wait_task"], BASE)}
        agentd = {"spawn_agents": row([], BASE)}
        _, open_, _ = wiring.judge(v1, agentd, [])
        self.assertEqual(open_, [("spawn_agents", "tool:wait_task", "v1")])

    def test_a_row_where_the_probe_did_not_run_compares_tools_only(self):
        v1 = {"dry_run": row(["x"], BASE)}
        agentd = {"dry_run": {"outcome": "runs", "tools": ["x"], "installed": None}}
        self.assertEqual(wiring.differences(v1, agentd), [])

    def test_controller_placement_is_scoped_to_two_user_mcp_extensions(self):
        accepted = wiring.load_accepted()
        for name in ("UserMcpStoreExt", "McpLoginPrompterExt"):
            item = f"extension:{name}"
            self.assertTrue(wiring.is_accepted(("user_mcp", item, "v1"), accepted))
            self.assertFalse(wiring.is_accepted(("platform", item, "v1"), accepted))
        self.assertFalse(wiring.is_accepted(("user_mcp", "tool:sign_in", "v1"), accepted))
        self.assertFalse(wiring.is_accepted(("user_mcp", "unobserved context", "v1"), accepted))

    def test_missing_context_cannot_erase_a_wiring_loss(self):
        v1 = {"user_mcp": row(installed=BASE + ["extension:UserMcpStoreExt"])}
        for installed in (None, "extension:UserMcpStoreExt", [None]):
            with self.subTest(installed=installed):
                agentd = {"user_mcp": dict(row(), installed=installed)}
                _, open_, _ = wiring.judge(v1, agentd, [])
                self.assertIn(("user_mcp", "unobserved context", "v1"), open_)

    def test_missing_rows_are_not_deduplicated_against_the_baseline(self):
        v1 = {"(none)": row(), "platform": row()}
        _, open_, _ = wiring.judge(v1, {}, [])
        self.assertEqual(len(open_), 2)

    def test_empty_or_unreadable_baseline_cannot_prove_parity(self):
        for baseline in ({}, {"x": {}}, {"x": dict(row(), tools="query")}):
            with self.subTest(baseline=baseline):
                self.assertTrue(wiring.judge(baseline, baseline, [])[1])

    def test_a_baseline_difference_is_reported_once(self):
        v1 = {"(none)": row(installed=BASE + ["service:BudgetChecker"]),
              "a": row(installed=BASE + ["service:BudgetChecker"]),
              "b": row(installed=BASE + ["service:BudgetChecker"])}
        agentd = {k: row(installed=BASE) for k in v1}
        self.assertEqual(wiring.differences(v1, agentd), [("(none)", "service:BudgetChecker", "v1")])

    def test_a_capability_the_shard_refuses_is_one_difference(self):
        v1 = {"cursor": row(["cursor_run"], BASE)}
        agentd = {"cursor": {"outcome": "refused: needs a control plane"}}
        self.assertEqual(wiring.differences(v1, agentd), [("cursor", "outcome", "v1")])

    def test_only_an_exact_accepted_entry_passes_a_difference(self):
        v1 = {"platform": row(installed=BASE + ["extension:CatalogCommandSource"])}
        agentd = {"platform": row(installed=BASE)}
        accepted = [{"point": "W1", "capability": "platform", "item": "extension:CatalogCommandSource",
                     "side": "v1", "reason": "injected over MCP on v2", "approved": "2026-12-03 owner"}]
        _, open_, _ = wiring.judge(v1, agentd, accepted)
        self.assertEqual(open_, [])
        for wrong in (dict(accepted[0], side="agentd"), dict(accepted[0], approved=""),
                      dict(accepted[0], reason=" "), dict(accepted[0], approved=True)):
            _, open_, _ = wiring.judge(v1, agentd, [wrong])
            self.assertEqual(len(open_), 1)

    def test_an_open_difference_fails_the_gate(self):
        p = CFG.point("W1")
        self.assertFalse(S.passes(p, {"value": 1}, CFG.target(p)))
        self.assertTrue(S.passes(p, {"value": 0}, CFG.target(p)))

    def test_the_recorded_manifests_differ_only_by_known_additions_and_retirements(self):
        # The frozen v1 manifest predates Docker sandbox retirement and video generation.
        v1, agentd = set(wiring.load("v1")), set(wiring.load("agentd"))
        self.assertEqual(v1 - agentd, {"container_sandbox"})
        self.assertTrue(wiring.is_accepted(("container_sandbox", "missing row", "v1"), wiring.load_accepted()))
        self.assertLessEqual(agentd - v1, {"video_generation"})


SHAPES = [{"id": "harness_only"}, {"id": "capability:web_fetch"}, {"id": "mcp:record_oauth", "stage": "turn"}]


class Shapes(unittest.TestCase):
    def test_every_compiled_shape_passes(self):
        recorded = {"harness_only": {"outcome": "compiles"}, "capability:web_fetch": {"outcome": "compiles"}}
        covered, failing, turn = shapes.judge("S1", SHAPES, recorded, set())
        self.assertEqual((covered, failing, turn), (["harness_only", "capability:web_fetch"], [], ["mcp:record_oauth"]))

    def test_a_shape_that_lost_its_capability_or_is_not_recorded_fails(self):
        recorded = {"capability:web_fetch": {"outcome": "compiles without what makes the shape"}}
        _, failing, _ = shapes.judge("S1", SHAPES, recorded, set())
        self.assertEqual(failing, [("harness_only", "not recorded"),
                                   ("capability:web_fetch", "compiles without what makes the shape")])

    def test_only_an_approved_entry_passes_a_failing_shape(self):
        recorded = {"harness_only": {"outcome": "compiles"}, "capability:web_fetch": {"outcome": "refused: x"}}
        _, failing, _ = shapes.judge("S1", SHAPES, recorded, {"capability:web_fetch"})
        self.assertEqual(failing, [])

    def test_the_results_cover_every_fixture_shape(self):
        compiled = shapes.results("v2")
        expected = {s["id"] for s in shapes.fixtures() if s.get("stage") != "turn"}
        self.assertEqual(set(compiled), expected)


class CheckOrgs(unittest.TestCase):
    def test_the_import_counts_refusals_and_names_their_reasons(self):
        with open(os.path.join(HERE, "fixtures", "check-orgs.txt")) as f:
            out = production.import_output(f.read(), "check-orgs.txt")
        (entry,) = out.entries
        self.assertEqual((entry["point"], entry["level"], entry["value"]), ("P1", "L4", 1))
        self.assertIn("2 orgs, 53 v1 sessions checked, 1 would be refused", entry["note"])
        self.assertIn("sandbox account was deleted", entry["note"])
        self.assertFalse(S.passes(CFG.point("P1"), entry, CFG.target(CFG.point("P1"))))

    def test_output_without_an_org_line_is_refused(self):
        with self.assertRaises(ValueError):
            production.import_output("Error: connection refused", "x")


if __name__ == "__main__":
    unittest.main()
