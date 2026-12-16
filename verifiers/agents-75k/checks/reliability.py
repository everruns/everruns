"""L2 reliability: the agentd proofs that break a running local fleet on
purpose (scripts/agentd/prove_*.py, chaos.py, soak.py) and check that every
session still finished exactly as it should.

Each harness prints one JSON result last and exits non-zero on a failed
check, so a point passes when the result's verdict and the load's errors
agree. A harness that crashed before printing fails its point with a note,
never silently.

Build first: cargo build --release -p everruns-agentd-testkit --bins
"""

from load_evidence import positive, zero
from . import Check, Output
from .local import density_sessions, harness, last_json


def verdict(res):
    """Check every provided verdict, including nested load and ledger results."""
    def passed(check):
        return (isinstance(check, dict) and check.get("ok") is True
                and zero(check.get("failed_sessions", 0)))

    checks = []
    if "ok" in res:
        checks.append(res)
    if "check" in res:
        c = res["check"]
        if isinstance(c, dict) and c and "ok" not in c:
            checks.extend(c.values())
        else:
            checks.append(c)
    counters = [res[k] for k in ("errors", "load_errors", "accepted_not_completed") if k in res]
    if "load" in res:
        counters.append(res["load"].get("errors"))
    if any(k in res for k in ("load_a", "check_a", "load_b", "check_b")):
        for phase in ("a", "b"):
            checks.append(res.get("check_" + phase))
            counters.append(res.get("load_" + phase, {}).get("errors"))
    errors = sum(counters) if counters and all(type(n) is int and n >= 0 for n in counters) else None
    return bool(checks) and all(passed(c) for c in checks) and zero(errors), errors


def failed_sessions(res):
    check = res.get("check")
    if isinstance(check, dict):
        if "failed_sessions" in check:
            return check.get("failed_sessions") or 0
        return sum((c or {}).get("failed_sessions") or 0 for c in check.values() if isinstance(c, dict))
    return 0


def adapt(point, res, what):
    out = Output()
    if point == "R2":
        # The snapshot proof times one turn instead of reporting load counters.
        end = res.get("deadline_secs")
        elapsed = [res.get(k) for k in ("caught_up_secs", "turn_completed_secs")]
        ok = (res.get("ok") is True and positive(end)
              and all(type(t) in (int, float) and 0 <= t <= end for t in elapsed))
        out.add(point, "L2", ok, note=f"{what}. Catch-up and turn times {elapsed}, deadline {end}s")
        return out
    ok, errors = verdict(res)
    out.add(point, "L2", ok, note=f"{what}: {errors} errors, {failed_sessions(res)} failed sessions")
    return out


def leader_failover(res):
    out = Output()
    ok = (res.get("ok") is True and res.get("restarted_leader_caught_up") is True
          and positive(res.get("expected_model_calls"))
          and res.get("model_calls_started") == res["expected_model_calls"])
    out.add("R1", "L2", ok,
            note=f"new leader in {res.get('election_secs')} s, {res.get('model_calls_started')} of "
                 f"{res.get('expected_model_calls')} model calls, old leader caught up: {res.get('restarted_leader_caught_up')}")
    return out


def density(res):
    """Sessions per shard the proof ran at: its fullest shard's seeding
    (`fleet.seed`), so a proof counts for per-shard points only at goal
    density; none reported reads as 0."""
    held = res.get("sessions_per_shard") or {}
    return min(held.values()) if held else 0


def proof(point, script, args, what, minutes, seed=True, also=()):
    def run(ctx):
        full = [*args, "--seed-per-shard", density_sessions(ctx)] if seed else list(args)
        text, cmd = harness(ctx, script, full, point.lower() + "-" + script.removesuffix(".py"))
        try:
            res = last_json(text)
        except ValueError:
            out = Output()
            out.add(point, "L2", False, note=f"{script} printed no result (crashed? see its log)", evidence=cmd)
            return out
        if res.get("skipped"):
            # The proof could not run here (prove_disk_full.py needs mount
            # rights): no evidence either way, not a failure.
            out = Output()
            out.notes.append(f"{point} skipped: {res['skipped']}")
            return out
        out = leader_failover(res) if point == "R1" else adapt(point, res, what)
        if point == "U11" and "accepted_not_completed" in res:
            # An input the shard accepted during the outage that never ran is
            # an accepted message not handled: A1, not only U11.
            missing = res["accepted_not_completed"]
            out.add("A1", "L2", zero(missing) and verdict(res)[0],
                    note=f"store outage: {missing} accepted inputs never completed a turn")
        out.density = density(res)
        for e in out.entries:
            e["evidence"] = cmd
            e["density"] = out.density
        return out
    command = "scripts/agentd/" + " ".join([script, *map(str, args)])
    return Check(script.removesuffix(".py").replace("_", "-") + ("-executors" if "--executor-kills" in args else ""),
                 "L2", [point, *also], minutes=minutes, needs=("cargo",), run=run, command=command)


CHECKS = [
    proof("R1", "prove_leader_failover.py", [], "leader killed mid model call", 5),
    proof("R2", "prove_follower_catchup.py", [], "lagging follower healed from a snapshot", 10, seed=False),
    proof("R4", "chaos.py", ["--shards", 2, "--sessions", 300, "--turns", 3, "--kills", 15, "--moves", 100],
          "15 random node kills with 100 live moves", 15),
    proof("R5", "chaos.py", ["--shards", 2, "--executors", 3, "--executor-kills", 10],
          "10 executor kills mid-turn", 15),
    proof("R6", "prove_rebalance.py", [], "sessions moved mid-turn by the rebalancer", 10, seed=False),
    proof("R7", "prove_scale_in.py", [], "a shard drained and retired under long turns", 10, seed=False),
    proof("R8", "prove_topology.py", [], "nodes and shards added and removed under load", 10, seed=False),
    proof("R9", "soak.py", ["--minutes", 60, "--rate", 20, "--think", 20, "--turns", 5, "--kill-every", 300],
          "an hour of production-shaped load with a node killed every 5 minutes", 70),
    proof("U11", "prove_store_outage.py", ["--sessions", 1000, "--outage", 600],
          "object store down for 10 minutes, then the shard lost and rebuilt from the store", 20,
          also=("A1",)),
    proof("U12", "prove_disk_full.py", ["--node", "leader"],
          "the leader's disk filled under load: it fenced itself, the shard carried on", 15),
    # Decision: a separate proof, not only the shard soak's restarts. Real
    # load does not reach 98% on cue (the scaled soak peaks near 73%: the
    # shard sheds work first), so the soak alone left U13 without evidence.
    proof("U13", "prove_memory_restart.py", [],
          "leader and a follower driven to 98% of their limit under load: each restarted itself, one at a time", 20),
]
