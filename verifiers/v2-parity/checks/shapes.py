"""S1 and S2: every production shape compiles for v2, and agentd runs it.

`shapes/fixtures.json` names the shapes production holds (names only, no
counts: this repository is public). Two files, each kept current by a test
that fails when its plane changes, record what happens to them:
`shapes/v2.json` (server `data_plane/tests/shapes.rs`: the create path
compiles each shape) and `shapes/agentd.json` (agentd-testkit
`tests/shapes.rs`: agentd's session check, then one simulated turn, on each
compiled declaration).

Decisions:
- The share counts every fixture shape the point covers; a shape missing
  from a results file counts as failing, so a fixture added without
  regenerating the results lowers the score instead of hiding.
- A shape with stage "turn" is resolved when a turn runs, not at compile:
  S1 and S2 leave it to the differential (D1) and say so in the note.
- An accepted.toml entry (point, shape, approved) makes a failing shape
  pass, as for W1; an entry with an empty `approved` is a proposal.
"""

import json
import os
import tomllib

from . import Check, Output

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SHAPES = os.path.join(HERE, "shapes")
ACCEPTED = os.path.join(HERE, "accepted.toml")
PASSING = {"S1": "compiles", "S2": "runs"}
RESULTS = {"S1": "v2", "S2": "agentd"}


def fixtures():
    with open(os.path.join(SHAPES, "fixtures.json")) as f:
        return json.load(f)["shapes"]


def results(name):
    path = os.path.join(SHAPES, f"{name}.json")
    if not os.path.exists(path):
        return None
    with open(path) as f:
        return json.load(f)["shapes"]


def load_accepted(point, path=ACCEPTED):
    with open(path, "rb") as f:
        return {a.get("shape") for a in tomllib.load(f).get("accepted", [])
                if a.get("point") == point and a.get("approved")}


def judge(point, shapes, recorded, accepted):
    """(covered, failing, turn_stage): the shapes the point counts, the
    failing ones with their outcome, and the ones left to D1."""
    covered = [s["id"] for s in shapes if s.get("stage") != "turn"]
    turn = [s["id"] for s in shapes if s.get("stage") == "turn"]
    failing = []
    for shape in covered:
        outcome = (recorded.get(shape) or {}).get("outcome", "not recorded")
        if outcome != PASSING[point] and shape not in accepted:
            failing.append((shape, outcome))
    return covered, failing, turn


def run_point(point, level):
    out = Output()
    recorded = results(RESULTS[point])
    if recorded is None:
        return out
    covered, failing, turn = judge(point, fixtures(), recorded, load_accepted(point))
    share = (len(covered) - len(failing)) / len(covered) if covered else 0.0
    shown = "; ".join(f"{s}: {o}" for s, o in failing[:8])
    more = f" (+{len(failing) - 8} more)" if len(failing) > 8 else ""
    verb = "compile for v2" if point == "S1" else "run on agentd"
    out.add(point, level, round(share, 4),
            note=f"{len(covered) - len(failing)} of {len(covered)} production shapes {verb}"
                 + (f"; failing: {shown}{more}" if failing else "")
                 + (f"; {len(turn)} turn-time shapes left to D1" if turn else ""),
            evidence=f"verifiers/v2-parity/shapes/{RESULTS[point]}.json")
    out.metrics[f"shapes_{point.lower()}_failing"] = [list(f) for f in failing]
    return out


def run_s1(ctx):
    return run_point("S1", "L1")


def run_s2(ctx):
    return run_point("S2", "L2")


CHECKS = [
    Check("shapes compile", "L1", ["S1"], minutes=0,
          command="verify --level code --points S1 (reads shapes/v2.json; its server test keeps it current)",
          run=run_s1),
    Check("shapes run on agentd", "L2", ["S2"], minutes=0,
          command="verify --level local --points S2 (reads shapes/agentd.json; agentd-testkit tests/shapes.rs keeps it current)",
          run=run_s2),
]
