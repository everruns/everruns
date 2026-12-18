"""Shared evidence and load settings for the agentd verifiers."""

import datetime as dt
import json
import math
import re
from collections import Counter
from pathlib import Path


def positive(n):
    return type(n) is int and n > 0


def local_limits(script, ctx):
    """One host runs the entire fleet. Each executor must count its own RSS."""
    if script not in ("prove_rejoin_under_load.py", "shard_soak.py"):
        return {}
    layout = ctx.cfg.layout
    # The soak scales its node limit internally. Rejoin varies seed count
    # only. An unset executor limit otherwise inherits the node limit or
    # charges the whole host cgroup against each executor's turn credits.
    soak = script == "shard_soak.py"
    executor = int(layout["executor_memory_limit_mb"] * (ctx.size if soak else 1))
    if executor <= 0 or not positive(layout["node_memory_limit_mb"]):
        raise ValueError("local memory limits must be positive")
    profile = layout.get("load_workflow", {}).get("stream_profile", "standard")
    if profile not in ("dense", "standard"):
        raise ValueError("unknown local stream profile")
    limits = {"AGENTD_EXECUTOR_MEMORY_LIMIT_MB": str(executor), "AGENTD_STREAM_PROFILE": profile}
    if not soak:
        limits["AGENTD_MEMORY_LIMIT_MB"] = str(layout["node_memory_limit_mb"])
    return limits


def delivery_lag(d):
    """Return a lag only when every stream saw every turn with no gaps or duplicates."""
    delivery = d.get("stream_delivery")
    streams, turns = d.get("streaming_sessions"), d.get("turns_per_session")
    if (not positive(streams) or not positive(turns) or not isinstance(delivery, dict)
            or not positive(delivery.get("finished_sessions")) or delivery["finished_sessions"] != streams
            or not zero(delivery.get("duplicates")) or not zero(delivery.get("missing"))
            or not positive(delivery.get("events")) or not positive(d.get("streamed_events"))
            or not streams * turns <= delivery["events"] <= d["streamed_events"]):
        return None
    lag = delivery.get("p99_ms")
    return lag if type(lag) is int and lag >= 0 else None


def sampled_mix(d):
    """Reconcile successful turns and sampled sessions without exporting scenario labels."""
    samples, scenarios = d.get("stream_scenarios"), d.get("scenarios")
    turns = d.get("turns_per_session")
    if (not positive(turns) or not positive(d.get("sessions")) or not isinstance(samples, dict)
            or not isinstance(scenarios, dict) or not scenarios or samples.keys() != scenarios.keys()):
        return False
    total = 0
    for name, histogram in scenarios.items():
        count = histogram.get("count") if isinstance(histogram, dict) else None
        if not positive(count) or count % turns or not positive(samples[name]) or samples[name] * turns > count:
            return False
        total += count
    return total == turns * d["sessions"] and sum(samples.values()) == d.get("streaming_sessions")


def timed_delivery(d):
    """Worst-driver p99 only counts with every timed offer and durable completion."""
    sessions = d.get("sessions")
    if (not positive(sessions) or d.get("agent") != "mix" or d.get("ramp_secs") != 1800
            or type(d.get("wall_secs")) not in (float, int) or not 5999 <= d["wall_secs"] <= 9000
            or d.get("steady_interval") != 360 or d.get("turns_per_session") != 16
            or d.get("steady_offered") != 10 * sessions or d.get("peak_offered") != 5 * sessions):
        return None
    lag = delivery_lag(d)
    # At pilot density (1,000 streams per driver) the old every-fifth
    # sampler could omit whole scenarios despite a perfect stream total.
    if lag is not None and d["streaming_sessions"] >= 1000 and not sampled_mix(d):
        return None
    return lag


def driver_totals(path):
    """Read only the final JSON report, never the progress lines or error bodies."""
    logs = list(Path(path).glob("drive-*.log"))
    if not logs:
        return None
    reports = {}
    for log in logs:
        match = re.fullmatch(r"drive-(\d+)-.+[.]log", log.name)
        if not match:
            continue
        with log.open(errors="replace") as f:
            for line in f:
                if line.rstrip() == "{":
                    try:
                        report = json.loads(line + f.read())
                    except ValueError:
                        return {}
                    index = int(match[1])
                    if index in reports or not isinstance(report, dict):
                        return {}
                    reports[index] = report
                    break
    if not reports or sorted(reports) != list(range(len(reports))):
        return {}
    totals = Counter()
    kinds = Counter()
    for d in reports.values():
        if not positive(d.get("sessions")) or not positive(d.get("turns_per_session")):
            return {}
        for k in ("sessions", "turns_completed", "errors", "shed", "stream_errors", "streamed_events", "streaming_sessions"):
            if type(d.get(k)) is not int or d[k] < 0:
                return {}
            totals[k] += d[k]
        by_kind = d.get("stream_error_kinds") or {}
        if (not isinstance(by_kind, dict)
                or any(type(n) is not int or n < 0 for n in by_kind.values())
                or (by_kind and sum(by_kind.values()) != d["stream_errors"])):
            return {}
        for k, v in by_kind.items():
            if v > 0 and (k in ("connect", "request", "timeout", "token", "body", "eof",
                                "404_cursor", "404_session", "404_placement", "503_cursor", "clock",
                                "timestamp", "drain", "task", "event_id", "invalid_event")
                          or re.fullmatch(r"(?:http_)?[1-5]\d{2}", k)):
                kinds[k] += v
    lags = [timed_delivery(d) for d in reports.values()]
    # A legacy /wait response counted failed and cancelled turns as ended.
    # Require the per-turn success counter independently of latency samples.
    verified = all(positive(d.get("successful_turns"))
                   and d["successful_turns"] == d["turns_completed"] == d["sessions"] * d["turns_per_session"]
                   for d in reports.values())
    fields = ("sessions", "turns_per_session", "agent", "steady_interval", "ramp_secs", "wall_secs",
              "steady_offered", "peak_offered", "streaming_sessions", "stream_delivery", "streamed_events")
    workloads = [dict({key: d.get(key) for key in fields}, sampled_mix=sampled_mix(d)) for d in reports.values()]
    return {"drivers": len(reports), "workloads": workloads, **totals, "kinds": dict(kinds), "verified_outcomes": verified,
            "p99_ms": max(lags) if None not in lags else None}


def complete(run, max_shed=0.001):
    s = run["summary"]
    if not all(positive(n) for n in (run.get("finished"), s.get("drivers"), s.get("reports"),
                                     s.get("sessions"), s.get("turns_completed"))):
        return False
    if s["drivers"] != s["reports"] or type(s.get("errors")) is not int or s["errors"] != 0:
        return False
    if type(s.get("shed")) is not int or not 0 <= s["shed"] <= max_shed * s["turns_completed"]:
        return False
    hist = s.get("turn")
    if not isinstance(hist, list) or len(hist) != s["drivers"] or not all(
            isinstance(h, dict) and positive(h.get("count")) for h in hist):
        return False
    if sum(h["count"] for h in hist) != s["turns_completed"]:
        return False
    totals = run.get("driver_totals")
    if not isinstance(totals, dict) or totals.get("verified_outcomes") is not True:
        return False
    fields = ("sessions", "turns_completed", "errors", "shed", "stream_errors", "streamed_events", "streaming_sessions", "drivers")
    return all(type(s.get(k)) is int and type(totals.get(k)) is int and totals[k] == s[k] for k in fields)


def drivers_at_fault(run):
    """Count distinct indexed drivers running throughout the recorded faults."""
    offsets = [int(t) for t in re.findall(r"^t=(\d+): killing ", run["chaos"], re.M)]
    started = run.get("started")
    if (not offsets or not positive(started) or not run.get("pods")
            or not positive(run["summary"].get("drivers"))):
        return None
    first, last = started + min(offsets), started + max(offsets)
    active = set()
    for pod in run["pods"]["items"]:
        idx = pod["metadata"].get("labels", {}).get("batch.kubernetes.io/job-completion-index")
        if not isinstance(idx, str) or not idx.isdecimal() or int(idx) >= run["summary"]["drivers"]:
            continue
        for c in pod.get("status", {}).get("containerStatuses", []):
            if c["name"] != "drive":
                continue
            state = c.get("state", {})
            life = state.get("terminated") or state.get("running")
            if not life or dt.datetime.fromisoformat(life["startedAt"]).timestamp() >= first:
                continue
            if "terminated" in state and dt.datetime.fromisoformat(life["finishedAt"]).timestamp() <= last:
                continue
            active.add(int(idx))
    return len(active)


def live_streams(row, expected):
    """One simultaneous sample. Never sum individual nodes' high water marks."""
    nodes = row["nodes"]
    return (positive(expected) and len({n["id"] for n in nodes}) == len(nodes)
            and all(positive(n.get("stream_limit")) and type(n.get("active_streams")) is int
                    and 0 <= n["active_streams"] <= n["stream_limit"] for n in nodes)
            and sum(n["active_streams"] for n in nodes) == expected)


def replacement_ready(run, name, killed):
    """Pilot-only corroboration when the inspector missed a short disappearance."""
    victims = [line.split("\t") for line in run.get("victims", "").splitlines()]
    prior = [row[1] for row in victims if len(row) == 2 and row[0] == name]
    pods = [p for p in (run.get("pods") or {}).get("items", []) if p["metadata"].get("name") == name]
    if (len(prior) != 1 or not prior[0] or len(pods) != 1
            or not positive(run.get("started")) or not positive(run.get("finished"))):
        return None
    pod = pods[0]
    uid = pod["metadata"].get("uid")
    if not uid or uid == prior[0]:
        return None
    try:
        created = dt.datetime.fromisoformat(pod["metadata"]["creationTimestamp"]).timestamp()
        ready = next(c for c in pod["status"]["conditions"] if c["type"] == "Ready" and c["status"] == "True")
        at = dt.datetime.fromisoformat(ready["lastTransitionTime"]).timestamp()
    except (KeyError, TypeError, ValueError, StopIteration):
        return None
    if run["started"] + killed <= created <= at <= run["finished"]:
        return at - run["started"]
    return None


def executors_replaced(run, count):
    """The workflow deletes executor ordinals starting at zero after the last shard loss."""
    offsets = [int(t) for t in re.findall(r"^t=(\d+): killing ", run["chaos"], re.M)]
    return (positive(count) and bool(offsets)
            and all(replacement_ready(run, f"executor-{i}", max(offsets)) is not None for i in range(count)))


def fault_covered(run, rows, streams=None, *, pilot=False):
    """Pod ordinals start at zero, node ids at one. Verify disappearance and catch-up."""
    groups = {n["id"].split("/")[0] for r in rows for n in r["nodes"]}
    covered = set()
    for line in run["chaos"].splitlines():
        m = re.fullmatch(r"t=(\d+): killing (?:cell|shard)(\d+)-(\d+) and a quarter of the executors", line.strip())
        if not m:
            continue
        t, group = int(m[1]), m[2]
        target = f"{group}/{int(m[3]) + 1}"
        ready = replacement_ready(run, f"cell{group}-{m[3]}", t) if pilot else None
        before = gap = None
        for row in rows:
            if streams is not None and (not live_streams(row, streams) or abs(row["t"] - t) > 300):
                continue
            nodes = {n["id"]: n for n in row["nodes"] if n["id"].startswith(group + "/")}
            leader = next((n.get("applied") for n in nodes.values() if n["leader"]), None)
            if not positive(leader):
                continue
            if row["t"] <= t and target in nodes:
                if streams is None or nodes[target]["active_streams"] > 0:
                    before = leader
            elif row["t"] > t and before and target not in nodes and leader > before:
                gap = leader
            elif (ready is not None and before and row["t"] > ready and leader > before
                  and nodes.get(target, {}).get("applied", 0) >= max(before + 1, leader - 256)):
                covered.add(group)
                break
            elif gap and nodes.get(target, {}).get("applied", 0) >= max(gap, leader - 256):
                covered.add(group)
                break
    return bool(groups) and groups == covered


def streams_clean(s):
    return (positive(s.get("streaming_sessions")) and positive(s.get("streamed_events"))
            and type(s.get("stream_errors")) is int and s["stream_errors"] == 0)


def zero(n):
    return type(n) is int and n == 0


def scale_row(row):
    """Both scale runners request two turns on every session."""
    rate = row.get("turns_per_sec")
    return (positive(row.get("sessions")) and positive(row.get("turns"))
            and row["turns"] == row["sessions"] * 2 and zero(row.get("errors"))
            and type(rate) in (int, float) and math.isfinite(rate) and rate > 0)


def soak_kills(summary, *, require_timed=True):
    """Preserve observed failures even when the drive never finished."""
    failures = len(summary["oom_kills"]) + len(summary.get("crashes") or [])
    if failures:
        return failures
    rss = summary.get("peak_rss_mb")
    if not isinstance(rss, dict) or len(rss) != 3 or not all(positive(v) for v in rss.values()):
        return None
    turns = summary["config"].get("turns")
    if turns is not None and (not positive(turns) or not positive(summary.get("sessions_started"))
                              or summary.get("turns") != summary["sessions_started"] * turns):
        return None
    cfg = summary["config"]
    sessions = cfg.get("sessions")
    wall = summary.get("load_wall_secs")
    if require_timed or cfg.get("steady_interval") is not None:
        if (cfg.get("agent") != "mix" or cfg.get("steady_interval") != 360 or cfg.get("ramp") != 1800
                or type(wall) not in (int, float) or not 5999 <= wall <= 9000
                or not positive(sessions) or summary.get("sessions_started") != sessions or turns != 16
                or summary.get("steady_offered") != 10 * sessions or summary.get("peak_offered") != 5 * sessions
                or summary.get("successful_turns") != sessions * turns):
            return None
    if (summary["oom_kills"] == [] and summary.get("crashes") == []
            and isinstance(summary.get("restarts"), list) and positive(summary.get("sessions_started"))
            and positive(summary.get("turns")) and zero(summary.get("turns_missing"))
            and zero(summary.get("errors")) and summary.get("stalled") == []):
        return 0
    return None


def rejoined(r):
    # Same bounds as prove_rejoin_under_load.py. A kill log alone proves no recovery.
    delivery = r.get("stream_delivery")
    return (r.get("ok") is True and positive(r.get("sessions")) and positive(r.get("turns_per_session"))
            and positive(r.get("successful_turns"))
            and r["successful_turns"] == r.get("turns_completed") == r["sessions"] * r["turns_per_session"]
            and positive(r.get("streaming_sessions")) and isinstance(delivery, dict)
            and zero(delivery.get("duplicates")) and zero(delivery.get("missing"))
            and delivery.get("finished_sessions") == r["streaming_sessions"]
            and type(delivery.get("p99_ms")) is int and 0 <= delivery["p99_ms"] <= 1000
            and positive(delivery.get("events"))
            and delivery["events"] >= r["streaming_sessions"] * r["turns_per_session"]
            and type(r.get("shed")) is int and 0 <= r["shed"] <= r["turns_completed"] * 0.001
            and positive(r.get("term_before_load")) and positive(r.get("term_at_end"))
            and r["term_before_load"] == r.get("term_at_restart") == r["term_at_end"]
            and positive(r.get("term_at_restart")) and r.get("leader_terms_after_restart") == [r["term_at_restart"]]
            and zero(r.get("errors")) and zero(r.get("stream_errors"))
            and type(r.get("caught_up_secs")) in (int, float) and r["caught_up_secs"] >= 0
            and type(r.get("follower_gap_at_end")) is int and abs(r["follower_gap_at_end"]) <= 256)
