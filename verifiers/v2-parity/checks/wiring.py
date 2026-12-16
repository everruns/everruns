"""W1: per capability, what each plane gives a turn's tools.

Two files record it, each kept current by a test that fails when its plane
changes: `wiring/v1.json` (frozen when data plane v1 retired, 2026-12-10) and
`wiring/agentd.json` (agentd-testkit `tests/wiring.rs`). Each row names a
capability (or `(none)`, a session with none) with its outcome, the tools
it brings (`tools`) and what a tool's context carries (`installed`:
`service:<name>`, `extension:<type>`).

Decisions:
- A difference is (capability, item, side): `item` is `tool:<name>`, a
  service, an extension or `outcome`; `side` is the plane that has it.
- A difference the baseline row `(none)` already shows is reported there
  only, not again under every capability.
- Only what v1 has and the shard lacks counts against W1 (side "v1"): lost
  functionality. The two halves are measured at different depths: the
  worker row is what its host installs and the tools the capability
  declares, a subset of what a v1 tool finally sees (a turn adds MCP tools,
  `query_history`, per-call identities); the shard row is what a tool call
  actually saw. So a shard-only item may be one v1 adds later in a turn,
  and is reported as information (`shard_only`), not as a difference.
- Only `dry_run` suppresses the probe tool by design and compares tools
  alone. Every other successful turn must report its context.
- Only accepted.toml, with the owner's reason and approval, makes a
  difference pass; an entry with an empty `approved` is a proposal.
"""

import json
import os
import tomllib

from . import Check, Output

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WIRING = os.path.join(HERE, "wiring")
ACCEPTED = os.path.join(HERE, "accepted.toml")
NONE = "(none)"


def load(name):
    with open(os.path.join(WIRING, f"{name}.json")) as f:
        return json.load(f)["capabilities"]


def load_accepted(path=ACCEPTED):
    with open(path, "rb") as f:
        return [a for a in tomllib.load(f).get("accepted", []) if a.get("point") == "W1"]


def items(row, installed=True):
    out = {f"tool:{t}" for t in row.get("tools") or []}
    if installed:
        out |= set(row.get("installed") or [])
    return out


def names(value):
    return isinstance(value, list) and all(isinstance(item, str) and item.strip() for item in value)


def observed(row):
    return names(row.get("installed"))


def differences(v1, agentd):
    """[(capability, item, side)], baseline differences reported once."""
    if not v1:
        return [(NONE, "missing baseline", "v1")]

    def one(cap):
        a, b = v1.get(cap), agentd.get(cap)
        if a is None or b is None:
            return {(cap, "missing row", "v1" if b is None else "agentd")}
        for row in (a, b):
            if (not isinstance(row, dict) or not isinstance(row.get("outcome"), str)
                    or not row["outcome"].strip()
                    or (row["outcome"] == "runs" and not names(row.get("tools")))):
                return {(cap, "invalid wiring row", "v1")}
        if a.get("outcome") != "runs" or b.get("outcome") != "runs":
            if a.get("outcome") == b.get("outcome"):
                return set()
            return {(cap, "outcome", "v1" if a.get("outcome") == "runs" else "agentd")}
        both = observed(a) and observed(b)
        ia, ib = items(a, both), items(b, both)
        diffs = {(cap, i, "v1") for i in ia - ib} | {(cap, i, "agentd") for i in ib - ia}
        if not both and cap != "dry_run":
            diffs.add((cap, "unobserved context", "v1"))
        return diffs

    base = one(NONE) if NONE in v1 or NONE in agentd else set()
    # A baseline can explain a shared service loss, never an absent probe.
    seen = {(item, side) for _, item, side in base
            if item.startswith(("tool:", "service:", "extension:"))}
    out = sorted(base)
    for cap in sorted((set(v1) | set(agentd)) - {NONE}):
        out += sorted(d for d in one(cap) if (d[1], d[2]) not in seen)
    return out


def is_accepted(diff, accepted):
    cap, item, side = diff
    return any(a.get("capability") in (cap, "*") and a.get("item") == item and a.get("side") == side
               and all(isinstance(a.get(k), str) and a[k].strip() for k in ("approved", "reason"))
               for a in accepted)


def judge(v1, agentd, accepted):
    """(lost, open, shard_only): what v1 has and the shard lacks, the part of
    it accepted.toml does not cover, and the shard-only information."""
    diffs = differences(v1, agentd)
    lost = [d for d in diffs if d[2] == "v1"]
    open_ = [d for d in lost if not is_accepted(d, accepted)]
    return lost, open_, [d for d in diffs if d[2] == "agentd"]


def run(ctx):
    v1, agentd = load("v1"), load("agentd")
    lost, open_, shard_only = judge(v1, agentd, load_accepted())
    out = Output()
    caps = sorted({c for c, _, _ in open_})
    shown = "; ".join(f"{c}: {i}" for c, i, _ in open_[:12])
    more = f" (+{len(open_) - 12} more)" if len(open_) > 12 else ""
    out.add("W1", "L1", len(open_),
            note=f"{len(open_)} things v1 gives a turn's tools that agentd does not, in {len(caps)} rows, "
                 f"not accepted ({len(lost) - len(open_)} accepted)" + (f": {shown}{more}" if open_ else ""),
            evidence="verifiers/v2-parity/wiring/{v1,agentd}.json")
    out.metrics["wiring_rows"] = len(set(v1) | set(agentd))
    out.metrics["wiring_open_differences"] = len(open_)
    out.metrics["wiring_open"] = [list(d[:2]) for d in open_]
    out.metrics["wiring_shard_only"] = [list(d[:2]) for d in shard_only]
    return out


CHECKS = [
    Check("wiring diff", "L1", ["W1"], minutes=0,
          command="verify --level code --points W1 (reads the two manifests; their tests keep them current)",
          run=run),
]
